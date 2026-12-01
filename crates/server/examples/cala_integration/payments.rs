//! Real process loss after payment confirmation, refund dispatch and internal posting.

use super::support::{self, Lines, Result, Settings};
use super::{boundary, dataset};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Json, Router, routing};
use oxsum_core::{
    CollectionCurrency, Db, MerchantCreateRequest, MerchantEventKind, MerchantMode, MerchantRail,
    MerchantStatusRequest, NewPaymentOrder, NewRefundRequest, PaymentOrderPurpose, RefundDecision,
    SecretKey, SessionContext, SessionContextRequest, Tenants, VerifiedMerchantEvent,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
struct Fixture {
    order: Uuid,
    merchant: Uuid,
    version: Uuid,
    refund: Option<Uuid>,
    event: Option<VerifiedMerchantEvent>,
}

#[derive(Clone)]
struct Processor {
    stored: Arc<Mutex<Option<Value>>>,
    events: Lines,
}

async fn retrieve(
    State(state): State<Processor>,
    Path(id): Path<String>,
) -> (StatusCode, Json<Value>) {
    let value = state.stored.lock().expect("processor mutex").clone();
    state
        .events
        .push(&json!({"method":"GET","id":id}))
        .expect("processor evidence");
    match value.filter(|v| v["refund_id"] == id) {
        Some(value) => (StatusCode::OK, Json(value)),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error":{"code":"HE_02"}})),
        ),
    }
}
async fn create(State(state): State<Processor>, Json(body): Json<Value>) -> Json<Value> {
    state
        .events
        .push(&json!({"method":"POST","body":body}))
        .expect("processor evidence");
    let result = json!({"refund_id":body["refund_id"],"payment_id":body["payment_id"],
        "amount":body["amount"],"currency":"USD","status":"succeeded","metadata":body["metadata"]});
    let duplicate = state
        .stored
        .lock()
        .expect("processor mutex")
        .replace(result.clone());
    assert!(duplicate.is_none(), "external refund was submitted twice");
    // The parent kills the caller after the durable external operation exists,
    // before any response can reveal its handle. Retrieval remains available.
    tokio::time::sleep(Duration::from_secs(600)).await;
    Json(result)
}

fn spawn(cfg: &Settings, name: &str) -> Result<Child> {
    let log = std::fs::File::create(cfg.output.join(format!("{name}.log")))?;
    Ok(Command::new(std::env::current_exe()?)
        .arg(name)
        .arg(cfg.output.join("workload.json"))
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log))
        .spawn()?)
}
async fn wait_child(child: &mut Child) -> Result<()> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(format!("payment worker exited {status}").into())
            };
        }
        if start.elapsed() > Duration::from_secs(150) {
            child.kill()?;
            child.wait()?;
            return Err("payment worker exceeded production retry allowance".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
async fn crash_at_sql(db: &Db, cfg: &Settings, name: &str) -> Result<Value> {
    let mut child = spawn(cfg, name)?;
    let start = Instant::now();
    let event = loop {
        if let Some(event) = boundary::observed(db, "evidence").await? {
            break event;
        }
        if child.try_wait()?.is_some() || start.elapsed() > Duration::from_secs(30) {
            if child.try_wait()?.is_none() {
                child.kill()?;
                child.wait()?;
            }
            return Err("payment posting boundary was not observed".into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let pid = child.id();
    child.kill()?;
    child.wait()?;
    boundary::remove_after_kill(db, "evidence", &event).await?;
    Ok(json!({"killed_pid":pid,"boundary":event}))
}
async fn barrier(db: &Db, action: &str) -> Result<()> {
    if !matches!(action, "oxsum/fund/v1" | "oxsum/nonplan-refund/v1") {
        return Err("unknown payment boundary".into());
    }
    sqlx::raw_sql("CREATE FUNCTION oxsum.cala_rehearsal_barrier() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM set_config('application_name','cala-rehearsal-barrier',true); PERFORM pg_sleep(600); RETURN NEW; END $$")
        .execute(db.pool()).await?;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE TRIGGER cala_rehearsal_barrier AFTER INSERT ON oxsum.financial_evidence_records FOR EACH ROW WHEN (NEW.action='{action}') EXECUTE FUNCTION oxsum.cala_rehearsal_barrier()")))
        .execute(db.pool()).await?;
    Ok(())
}

pub async fn worker(cfg: &Settings, name: &str) -> Result<()> {
    let fixture: Fixture =
        serde_json::from_slice(&std::fs::read(cfg.output.join("payment-fixture.json"))?)?;
    let accounts: Vec<dataset::Account> =
        serde_json::from_slice(&std::fs::read(&cfg.credentials)?)?;
    let db = Db::connect(&support::database_url(&cfg.database)?, 6).await?;
    db.start_accounting().await?;
    let tenants = Tenants::for_database(&db);
    let wallet = tenants.get(&accounts[0].tenant).await?;
    let on = time::OffsetDateTime::now_utc().date();
    match name {
        "payment-fulfill" | "payment-fulfill-replay" => {
            db.fulfill_payment_order(fixture.order, &wallet, on).await?;
        }
        "payment-refund-send" | "payment-refund-retry" => {
            let id = fixture.refund.ok_or("refund fixture missing")?;
            let start = Instant::now();
            let target = loop {
                if let Some(target) = db.claim_refund_attempt(id).await? {
                    break target;
                }
                if name == "payment-refund-send" || start.elapsed() > Duration::from_secs(130) {
                    return Err("refund claim unavailable within normal window".into());
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            };
            let context = db
                .merchant_signing_context(
                    fixture.merchant,
                    fixture.version,
                    &SecretKey::from_bytes(support::SECRET),
                )
                .await?
                .ok_or("merchant missing")?;
            let handle = oxsum_integrations::merchant_checkout::create_refund(
                &context,
                &target.refund,
                target
                    .provider_payment_id
                    .as_deref()
                    .ok_or("provider payment missing")?,
                &oxsum_integrations::provider_http::ProviderHttp::default(),
            )
            .await
            .map_err(|_| "external refund result unknown")?;
            db.note_refund_provider(id, &handle.provider_refund_id)
                .await?;
        }
        "payment-refund-apply" | "payment-refund-replay" => {
            let context = db
                .merchant_signing_context(
                    fixture.merchant,
                    fixture.version,
                    &SecretKey::from_bytes(support::SECRET),
                )
                .await?
                .ok_or("merchant missing")?;
            let receipt = db
                .receive_merchant_event(
                    &context,
                    fixture.event.as_ref().ok_or("refund event missing")?,
                    &[37; 32],
                )
                .await?;
            db.apply_refund_event(&wallet, &receipt, on).await?;
        }
        _ => return Err("unknown payment worker".into()),
    }
    drop((wallet, tenants));
    db.stop_accounting().await?;
    let pool = db.pool().clone();
    drop(db);
    tokio::time::timeout(Duration::from_secs(10), pool.close()).await?;
    Ok(())
}

pub async fn run(cfg: Settings) -> Result<()> {
    dataset::create_database(&cfg.database, Some(&cfg.template)).await?;
    let db = Db::connect(&support::database_url(&cfg.database)?, 8).await?;
    db.start_accounting().await?;
    let accounts: Vec<dataset::Account> =
        serde_json::from_slice(&std::fs::read(&cfg.credentials)?)?;
    let tenants = Tenants::for_database(&db);
    let wallet = tenants.get(&accounts[0].tenant).await?;
    let session = db
        .login("baseline@example.test", "isolated baseline password")
        .await?
        .into_session();
    db.switch_session_context(
        &session.token,
        &SessionContextRequest {
            idempotency_key: "payment-fault-business".into(),
            context: SessionContext::Business,
            organization_id: None,
        },
    )
    .await?;
    db.bootstrap_collection_terms(&CollectionCurrency {
        code: "USD".into(),
        rate_per_credit: "1".into(),
    })
    .await?;
    let processor = Processor {
        stored: Arc::default(),
        events: Lines::new(&cfg.output.join("processor.ndjson"))?,
    };
    let app = Router::new()
        .route("/refunds", routing::post(create))
        .route("/refunds/{id}", routing::get(retrieve))
        .with_state(processor.clone());
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", cfg.mock_port)).await?;
    let provider = tokio::spawn(async move { axum::serve(listener, app).await });
    let merchant = db.create_merchant(&session.token, &MerchantCreateRequest {
        idempotency_key:"payment-fault-merchant".into(), reason:"Isolated process interruption rehearsal".into(),
        name:"payment-fault".into(), rail:MerchantRail::Hyperswitch, mode:MerchantMode::Test,
        account_id:"payment-fault-account".into(), config:serde_json::from_value(json!({
            "apiUrl":format!("http://127.0.0.1:{}",cfg.mock_port),"apiKey":"isolated-api-secret",
            "webhookSecret":"isolated-webhook-secret","publishableKey":"pk_isolated",
            "sdkUrl":"https://sdk.example","destinationPolicy":{"network":"internal","allowedIps":["127.0.0.1"]}
        }))?,
    }, &SecretKey::from_bytes(support::SECRET)).await?;
    db.set_merchant_enabled(
        &session.token,
        merchant.merchant_id,
        &MerchantStatusRequest {
            idempotency_key: "payment-fault-enable".into(),
            reason: "Isolated fixture".into(),
            enabled: true,
        },
    )
    .await?;
    let context = db
        .merchant_signing_context(
            merchant.merchant_id,
            merchant.version_id,
            &SecretKey::from_bytes(support::SECRET),
        )
        .await?
        .ok_or("merchant context missing")?;
    let order = db
        .create_payment_order(
            &context,
            accounts[0].id,
            &NewPaymentOrder {
                purpose: PaymentOrderPurpose::WalletTopup,
                purpose_ref: None,
                display_amount_minor: 250,
                display_currency: "USD".into(),
                idempotency_key: "payment-process".into(),
                promo_minor: 0,
                expected_statement_quote: None,
                statement_amount_minor: None,
                expected_plan_quote: None,
                expected_collection_revision: None,
            },
        )
        .await?;
    let mut event = VerifiedMerchantEvent {
        event_id: "paid-process-fixture".into(),
        kind: MerchantEventKind::Succeeded,
        payment_id: Some(order.order_id),
        provider_payment_id: Some(order.order_id.to_string()),
        organization_id: Some(accounts[0].id),
        provider_account_id: Some(context.account_id.clone()),
        mode: Some(MerchantMode::Test),
        amount_minor: Some(250),
        currency: Some("USD".into()),
        refund_id: None,
    };
    let receipt = db
        .receive_merchant_event(&context, &event, &[37; 32])
        .await?;
    db.apply_order_event(&receipt).await?;
    let mut fixture = Fixture {
        order: order.order_id,
        merchant: merchant.merchant_id,
        version: merchant.version_id,
        refund: None,
        event: None,
    };
    let fixture_path = cfg.output.join("payment-fixture.json");
    support::write_json(&fixture_path, &fixture)?;
    barrier(&db, "oxsum/fund/v1").await?;
    let fulfillment_crash = crash_at_sql(&db, &cfg, "payment-fulfill").await?;
    let after_crash = db
        .payment_order(accounts[0].id, order.order_id)
        .await?
        .ok_or("order missing")?;
    if after_crash.status != "paid" || wallet.available().await? != support::FUNDING {
        return Err("partial payment fulfillment survived process death".into());
    }
    wait_child(&mut spawn(&cfg, "payment-fulfill-replay")?).await?;
    db.fulfill_payment_order(
        order.order_id,
        &wallet,
        time::OffsetDateTime::now_utc().date(),
    )
    .await?;
    if wallet.available().await? != support::FUNDING + order.amount_minor {
        return Err("payment replay mismatch".into());
    }
    let refund = db
        .request_order_refund(
            accounts[0].id,
            order.order_id,
            &NewRefundRequest {
                amount_minor: None,
                reason: "Process recovery fixture".into(),
                request_key: "refund-process".into(),
                requested_by: None,
            },
        )
        .await?;
    let (refund, _) = db
        .resolve_order_refund(
            &session.token,
            refund.refund_id,
            RefundDecision::Approve,
            Some("Isolated full return"),
            "refund-process-approve",
        )
        .await?;
    fixture.refund = Some(refund.refund_id);
    std::fs::rename(
        &fixture_path,
        cfg.output.join("payment-fixture-before-refund.json"),
    )?;
    support::write_json(&fixture_path, &fixture)?;
    let mut sender = spawn(&cfg, "payment-refund-send")?;
    let start = Instant::now();
    while processor.stored.lock().expect("processor mutex").is_none() {
        if sender.try_wait()?.is_some() || start.elapsed() > Duration::from_secs(30) {
            if sender.try_wait()?.is_none() {
                sender.kill()?;
                sender.wait()?;
            }
            return Err("external refund was not observed".into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let sender_pid = sender.id();
    sender.kill()?;
    sender.wait()?;
    let retry_start = Instant::now();
    wait_child(&mut spawn(&cfg, "payment-refund-retry")?).await?;
    let retry_seconds = retry_start.elapsed().as_secs_f64();
    let external_rows: Vec<Value> = std::fs::read_to_string(cfg.output.join("processor.ndjson"))?
        .lines()
        .map(serde_json::from_str)
        .collect::<std::result::Result<_, _>>()?;
    if external_rows
        .iter()
        .filter(|v| v["method"] == "POST")
        .count()
        != 1
    {
        return Err("refund recovery repeated the external payout".into());
    }
    event.event_id = "refunded-process-fixture".into();
    event.kind = MerchantEventKind::RefundSucceeded;
    event.refund_id = Some(refund.refund_id.to_string());
    fixture.event = Some(event);
    std::fs::rename(
        &fixture_path,
        cfg.output.join("payment-fixture-before-callback.json"),
    )?;
    support::write_json(&fixture_path, &fixture)?;
    barrier(&db, "oxsum/nonplan-refund/v1").await?;
    let refund_crash = crash_at_sql(&db, &cfg, "payment-refund-apply").await?;
    let partial: i64 =
        sqlx::query_scalar("SELECT count(*) FROM oxsum.nonplan_refund_effects WHERE refund_id=$1")
            .bind(refund.refund_id)
            .fetch_one(db.pool())
            .await?;
    if partial != 0 {
        return Err("partial refund effect survived process death".into());
    }
    wait_child(&mut spawn(&cfg, "payment-refund-replay")?).await?;
    let receipt = db
        .receive_merchant_event(
            &context,
            fixture.event.as_ref().ok_or("refund event missing")?,
            &[37; 32],
        )
        .await?;
    db.apply_refund_event(&wallet, &receipt, time::OffsetDateTime::now_utc().date())
        .await?;
    let final_refund = db
        .business_refund(&session.token, refund.refund_id)
        .await?
        .ok_or("refund missing")?;
    let passed = final_refund.state == "succeeded"
        && final_refund.provider_refund_id == Some(refund.refund_id.to_string())
        && wallet.available().await? == support::FUNDING
        && wallet.reserved().await? == 0;
    for (name, key) in [
        ("fund", format!("payment-order:{}", order.order_id)),
        ("refund", format!("order-refund/{}", refund.refund_id)),
    ] {
        let proof = wallet
            .receipt_proof(wallet.event_id_for(&key), None)
            .await?
            .ok_or("payment proof absent")?;
        if !oxsum_verify::verify_bundle(
            &serde_json::to_string(&proof)?,
            &proof.entry.content_hash(),
        )? {
            return Err("payment proof verification failed".into());
        }
        support::write_json(&cfg.output.join(format!("{name}-proof.json")), &proof)?;
    }
    support::write_json(
        &cfg.output.join("summary.json"),
        &json!({"passed":passed,"order_id":order.order_id,
        "refund_id":refund.refund_id,"funding_minor":order.amount_minor,"final_available":wallet.available().await?,
        "payment_crash":fulfillment_crash,"refund_internal_crash":refund_crash,"external_sender_killed_pid":sender_pid,
        "external_posts":1,"retry_wait_seconds":retry_seconds,"retry_policy":"unmodified production 60-second first retry",
        "scope":"production domain fulfillment and merchant HTTP adapter in separate processes; local synthetic PSP, no external payment certification"}),
    )?;
    provider.abort();
    drop((wallet, tenants));
    db.stop_accounting().await?;
    let pool = db.pool().clone();
    drop(db);
    tokio::time::timeout(Duration::from_secs(10), pool.close()).await?;
    if !passed {
        return Err("payment/refund exact oracle failed".into());
    }
    Ok(())
}
