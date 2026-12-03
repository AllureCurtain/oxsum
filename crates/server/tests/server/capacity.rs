//! Reproducible D09 load on a real listener and scratch PostgreSQL (#685).
//! Explicitly ignored: run via scripts/soak.sh, never on every PR.
#[path = "capacity/checkpoint.rs"]
mod checkpoint;
#[path = "capacity/measurement.rs"]
mod measurement;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use oxsum_core::{Db, KeyConstraints, NewUser, Price, SecretKey, Tenants};
use oxsum_server::{Config, Signup};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

const FUNDING: i64 = 1_000_000;
const CHARGE: i64 = 7;

fn knob(name: &str, default: usize, maximum: usize) -> usize {
    let value = std::env::var(name).map_or(default, |v| v.parse().expect("integer load parameter"));
    assert!(
        (1..=maximum).contains(&value),
        "{name} outside 1..={maximum}"
    );
    value
}

#[derive(Clone)]
struct Upstream {
    delay: Duration,
    active: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
}

async fn stream(
    State(state): State<Upstream>,
    Json(_body): Json<Value>,
) -> impl axum::response::IntoResponse {
    let active = state.active.fetch_add(1, Ordering::SeqCst) + 1;
    state.peak.fetch_max(active, Ordering::SeqCst);
    let body = Body::from_stream(async_stream::stream! {
        yield Ok::<_, std::convert::Infallible>(Bytes::from_static(b"data: {\"choices\":[{\"delta\":{\"content\":\"OK\"}}]}\n\n"));
        tokio::time::sleep(state.delay).await;
        state.active.fetch_sub(1, Ordering::SeqCst);
        yield Ok(Bytes::from_static(b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":6,\"completion_tokens\":1,\"total_tokens\":7}}\n\ndata: [DONE]\n\n"));
    });
    ([("content-type", "text/event-stream")], body)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "explicit sustained capacity measurement; scripts/soak.sh provisions an isolated database"]
async fn gateway_capacity_and_accounting() {
    if let Ok(filter) = std::env::var("RUST_LOG") {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .init();
    }
    let customers = knob("SOAK_CUSTOMERS", 10, 10_000);
    let keys_each = knob("SOAK_KEYS_PER_CUSTOMER", 2, 100);
    let concurrency = knob("SOAK_CONCURRENCY", 5, 1_000);
    let seconds = knob("SOAK_SECONDS", 10, 28_800);
    let checkpoint_seconds = knob("SOAK_CHECKPOINT_SECONDS", 60, 3_600);
    let baseline_seconds = knob("SOAK_BASELINE_SECONDS", 10, 300);
    let evidence = Arc::new(Mutex::new(measurement::Evidence::new()));
    let rate = knob("SOAK_RATE", 10, 10_000);
    let stream_ms = knob("SOAK_STREAM_MS", 100, 30_000);
    let pool_size = knob("SOAK_POOL", 30, 80);
    let url = oxsum_testkit::suite_db_url("capacity")
        .expect("DATABASE_URL is required; never skip a requested measurement");
    let db = Db::connect(&url, pool_size as u32).await.unwrap();
    db.migrate().await.unwrap();
    let tenants = Tenants::new(db.pool().clone());
    let secret = SecretKey::from_bytes([37; 32]);
    let upstream = Upstream {
        delay: Duration::from_millis(stream_ms as u64),
        active: Arc::default(),
        peak: Arc::default(),
    };
    let stub = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stub_url = format!("http://{}/v1", stub.local_addr().unwrap());
    let direct_endpoint = format!("{stub_url}/chat/completions");
    let comparison = crate::comparison::Comparison::new(&stub_url, None);
    let stub_url = comparison.supplier(false);
    let stub_app = Router::new()
        .route("/v1/chat/completions", post(stream))
        .with_state(upstream.clone());
    let stub_task = tokio::spawn(async move { axum::serve(stub, stub_app).await.unwrap() });
    db.set_channel_pool_policy(
        "capacity",
        &stub_url,
        Some(&["isolated-stub-key".into()]),
        "openai",
        &secret,
        Some(&oxsum_core::ProviderDestinationPolicy {
            network: oxsum_core::ProviderNetwork::Internal,
            allowed_ips: vec![std::net::Ipv4Addr::LOCALHOST.into()],
        }),
    )
    .await
    .unwrap();
    let price: Price = serde_json::from_value(json!({"inputPricePerMillion":1_000_000,"outputPricePerMillion":1_000_000,"maxOutputTokens":8})).unwrap();
    db.append_price("capacity", "capacity-chat", price, 100)
        .await
        .unwrap();
    let config = Config::new(Signup::Invite, None).with_secret(secret);
    oxsum_server::prepare(&db, &config).await.unwrap();

    // One fixture identity owns independent customer billing accounts. This
    // avoids measuring password hashing during the load; every organization,
    // key, ledger and opening credit is created through production domain APIs.
    let owner = db
        .register(NewUser {
            email: "capacity-owner@example.test".into(),
            password: "isolated capacity password".into(),
            organization_name: Some("Capacity 0".into()),
        })
        .await
        .unwrap();
    let mut accounts = Vec::with_capacity(customers);
    accounts.push(owner.organization.clone());
    for i in 1..customers {
        accounts.push(
            db.create_team_organization(owner.user.id, &format!("Capacity {i}"))
                .await
                .unwrap(),
        );
    }
    let preparation = Instant::now();
    let mut provisioning = JoinSet::new();
    let mut credentials = Vec::with_capacity(customers * keys_each);
    let mut wallets = HashMap::new();
    for (index, org) in accounts.into_iter().enumerate() {
        let db = db.clone();
        let tenants = tenants.clone();
        let first = if index == 0 {
            Some(owner.api_key.secret.clone())
        } else {
            None
        };
        provisioning.spawn(async move {
            let wallet = tenants.get(&org.tenant_id).await.unwrap();
            wallet
                .top_up(
                    "capacity-opening",
                    FUNDING,
                    time::OffsetDateTime::now_utc().date(),
                )
                .await
                .unwrap();
            let mut keys = Vec::new();
            if let Some(first) = first {
                keys.push(first);
            }
            while keys.len() < keys_each {
                keys.push(
                    db.create_key(
                        org.id,
                        Some(format!("capacity-{}", keys.len())),
                        None,
                        None,
                        KeyConstraints::default(),
                    )
                    .await
                    .unwrap()
                    .secret,
                );
            }
            (org, wallet, keys)
        });
        if provisioning.len() >= 4 || index + 1 == customers {
            while let Some(result) = provisioning.join_next().await {
                let (org, wallet, keys) = result.unwrap();
                credentials.extend(keys.into_iter().map(|key| (org.id, key)));
                wallets.insert(org.id, wallet);
            }
        }
        if (index + 1) % 100 == 0 {
            eprintln!("provisioned {}/{customers} customers", index + 1);
        }
    }
    assert_eq!(credentials.len(), customers * keys_each);
    let schema_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM pg_namespace WHERE nspname LIKE 'ledger_%'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(
        schema_count, 0,
        "customer provisioning uses shared Cala tables"
    );
    let wallet_count: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.accounting_accounts WHERE purpose='Liabilities:Wallet' AND customer_id = ANY($1)")
        .bind(wallets.keys().copied().collect::<Vec<_>>()).fetch_one(db.pool()).await.unwrap();
    assert_eq!(wallet_count, customers as i64);
    let key_count: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.api_keys")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(key_count, (customers * keys_each) as i64);
    let provisioning_seconds = preparation.elapsed().as_secs_f64();
    let load = measurement::Load {
        seconds,
        rate,
        concurrency,
        customers,
        keys_each,
    };
    let baseline_progress = Arc::new(measurement::Progress::default());
    let baseline = measurement::run(
        &direct_endpoint,
        &[(uuid::Uuid::nil(), "isolated-stub-key".into())],
        measurement::Load {
            seconds: baseline_seconds,
            customers: 1,
            keys_each: 1,
            ..load
        },
        baseline_progress.clone(),
    )
    .await;
    let baseline_report = json!({"seconds":baseline_seconds,"progress":baseline_progress.snapshot(),
        "latency_us":measurement::latency(&baseline.samples,stream_ms),
        "admission_seconds":baseline.admission_seconds,"elapsed_seconds_including_drain":baseline.elapsed_seconds});
    evidence
        .lock()
        .await
        .append(&json!({"event":"baseline","report":baseline_report}));
    assert!(
        baseline.samples.iter().all(measurement::Sample::succeeded),
        "direct upstream fixture failed"
    );
    upstream.peak.store(0, Ordering::SeqCst);
    let config = comparison.config(config);
    let (app, _events, metrics) = oxsum_server::app_with_billing(db.clone(), config.clone());
    let (base, server) = comparison.listen(app).await;
    let shutdown = CancellationToken::new();
    let worker = oxsum_server::jobs::spawn_worker_with_shutdown(
        db.clone(),
        oxsum_server::jobs::JobContext {
            hold_timeout: config.hold_timeout(),
            metrics,
            webhook: Some((
                oxsum_server::jobs::http_client(),
                config.secret().unwrap().clone(),
            )),
            retention: config.retention(),
            upstream_price_sync: false,
            witness: None,
            bill_provider: None,
            solana: None,
        },
        shutdown.clone(),
    );
    let customer_ids: Vec<_> = wallets.keys().copied().collect();
    let initial = checkpoint::capture(&db, &customer_ids, FUNDING, CHARGE).await;
    evidence.lock().await.append(&json!({"event":"started","os":std::env::consts::OS,
        "arch":std::env::consts::ARCH,"logical_cpus":std::thread::available_parallelism().unwrap().get(),
        "source":measurement::source(),"seconds":seconds,"rate":rate,
        "customers":customers,"keys":key_count,"concurrency":concurrency,
        "stream_ms":stream_ms,"checkpoint_seconds":checkpoint_seconds,"accounting":initial}));
    assert_eq!(initial["valid"], true);
    let progress = Arc::new(measurement::Progress::default());
    let monitor_shutdown = CancellationToken::new();
    let monitor = {
        let db = db.clone();
        let customer_ids = customer_ids.clone();
        let evidence = evidence.clone();
        let progress = progress.clone();
        let stop = monitor_shutdown.clone();
        tokio::spawn(async move {
            let started = Instant::now();
            loop {
                tokio::select! {
                    () = stop.cancelled() => break,
                    () = tokio::time::sleep(Duration::from_secs(checkpoint_seconds as u64)) => {},
                }
                let accounting = checkpoint::capture(&db, &customer_ids, FUNDING, CHARGE).await;
                let valid = accounting["valid"] == true;
                evidence.lock().await.append(
                    &json!({"event":"checkpoint","elapsed_seconds":started.elapsed().as_secs_f64(),
                    "progress":progress.snapshot(),"accounting":accounting}),
                );
                assert!(
                    valid,
                    "periodic accounting or job failure; see durable checkpoint"
                );
            }
        })
    };
    let mut monitor = monitor;
    let endpoint = format!("{base}/v1/chat/completions");
    let run = tokio::select! {
        result = measurement::run(&endpoint, &credentials, load, progress.clone()) => result,
        result = &mut monitor => panic!("capacity monitor stopped unexpectedly: {result:?}"),
    };
    monitor_shutdown.cancel();
    monitor.await.unwrap();
    // Keep the production sweeper running. A swept zero-charge closure cannot
    // pass: every submitted request must finish succeeded at exactly CHARGE.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let open: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM oxsum.request_operations WHERE completed_at IS NULL",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        if open == 0 || Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(30), worker)
        .await
        .unwrap()
        .unwrap();
    let accounting = checkpoint::capture(&db, &customer_ids, FUNDING, CHARGE).await;
    let submitted = run.samples.len();
    let failures = run.samples.iter().filter(|s| !s.succeeded()).count();
    let mut expected_balance_drift = 0;
    for (org, wallet) in &wallets {
        let expected = *run.expected.get(org).unwrap_or(&0) as i64 * CHARGE;
        expected_balance_drift += (wallet.available().await.unwrap() - (FUNDING - expected)).abs();
    }
    let jobs_ran = ["sweep-holds", "reconcile-financial", "payment-fulfillment"]
        .iter()
        .all(|kind| {
            accounting["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|job| job["kind"] == *kind && job["status"] == "done")
        });
    let accounting_passed = jobs_ran
        && failures == 0
        && accounting["valid"] == true
        && accounting["operations"] == submitted
        && accounting["correct_operations"] == submitted
        && accounting["usage_rows"] == submitted
        && accounting["open_holds"] == 0
        && accounting["reserved_minor"] == 0
        && expected_balance_drift == 0;
    let report = json!({"accounting_passed":accounting_passed,"customer_accounts":customers,"keys":key_count,"ledger_schemas":schema_count,"customer_wallets":wallet_count,
        "concurrency_limit":concurrency,"peak_upstream_streams":upstream.peak.load(Ordering::SeqCst),
        "pool_connections":pool_size,"configured_rate":rate,"configured_seconds":seconds,"stub_stream_ms":stream_ms,
        "wallet_and_key_provisioning_seconds":provisioning_seconds,
        "admission_seconds":run.admission_seconds,"elapsed_seconds_including_drain":run.elapsed_seconds,
        "requests":submitted,"failures":failures,"admitted_per_second":submitted as f64 / run.admission_seconds,
        "completed_per_second":(submitted-failures) as f64 / run.elapsed_seconds,
        "progress":progress.snapshot(),"baseline":baseline_report,
        "latency_us":measurement::latency(&run.samples,stream_ms),
        "expected_minor":submitted as i64 * CHARGE,"expected_balance_drift_minor":expected_balance_drift,
        "accounting":accounting});
    evidence.lock().await.finish(&report);
    println!("CAPACITY_REPORT {report}");
    drop(server);
    stub_task.abort();
    assert!(jobs_ran, "production jobs did not complete");
    assert_eq!(failures, 0, "unexpected response or incomplete stream");
    assert_eq!(accounting["valid"], true);
    assert_eq!(accounting["operations"], submitted);
    assert_eq!(accounting["correct_operations"], submitted);
    assert_eq!(accounting["usage_rows"], submitted);
    assert_eq!(accounting["open_holds"], 0);
    assert_eq!(accounting["reserved_minor"], 0);
    assert_eq!(expected_balance_drift, 0);
}
