//! Isolated Cala correctness and open-loop screening; see docs/cala-integration.
#![allow(
    clippy::expect_used,
    reason = "benchmark invariants fail rather than fabricate evidence"
)]
#[path = "cala_integration/boundary.rs"]
mod boundary;
#[path = "cala_integration/concurrent.rs"]
mod concurrent;
#[path = "cala_integration/dataset.rs"]
mod dataset;
#[path = "cala_integration/faults.rs"]
mod faults;
#[path = "cala_integration/load.rs"]
mod load;
#[path = "cala_integration/oracle.rs"]
mod oracle;
#[path = "cala_integration/payments.rs"]
mod payments;
#[allow(
    clippy::unwrap_used,
    dead_code,
    reason = "shared loopback protocol fault fixture"
)]
#[path = "../tests/server/operations_pg_fault.rs"]
mod pg_proxy;
#[path = "cala_integration/processes.rs"]
mod processes;
#[path = "cala_integration/provider.rs"]
mod provider;
#[path = "cala_integration/storage.rs"]
mod storage;
#[path = "cala_integration/structure.rs"]
mod structure;
#[path = "cala_integration/support.rs"]
mod support;

use axum::{Router, routing};
use oxsum_core::Db;
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::{Result, Settings};

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 3 {
        return Err("usage: cala_integration seed|run|fault|processes|payments CONFIG.json".into());
    }
    let cfg: Settings = serde_json::from_slice(&std::fs::read(&args[2])?)?;
    cfg.validate()?;
    match args[1].as_str() {
        "seed" => dataset::seed(&cfg).await,
        "processes" => processes::run(cfg).await,
        "maintenance" => concurrent::worker(&cfg).await,
        "payments" => payments::run(cfg).await,
        name if name.starts_with("payment-") => payments::worker(&cfg, name).await,
        "hold-a" | "hold-b" | "hold-independent" => processes::wallet_worker(&cfg, &args[1]).await,
        "run" => run(cfg).await,
        "fault" => faults::run(cfg).await,
        _ => Err("unknown command".into()),
    }
}

async fn run(cfg: Settings) -> Result<()> {
    dataset::create_database(&cfg.database, Some(&cfg.template)).await?;
    let db = Db::connect(&support::database_url(&cfg.database)?, 4).await?;
    let accounts: Vec<dataset::Account> =
        serde_json::from_slice(&std::fs::read(&cfg.credentials)?)?;
    if accounts.len() != cfg.customers || accounts.iter().any(|a| a.keys.len() != cfg.keys_each) {
        return Err("dataset population does not match workload".into());
    }
    let cfg = Arc::new(cfg);
    let origin = Instant::now();
    let unix_ns = support::unix_ns();
    let mock = provider::Mock::new(&cfg.output, origin)?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", cfg.mock_port)).await?;
    let app = Router::new()
        .route("/v1/chat/completions", routing::post(provider::respond))
        .with_state(mock);
    let provider_task = tokio::spawn(async move { axum::serve(listener, app).await });
    let mut server = support::start_server(&cfg)?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .pool_max_idle_per_host(cfg.ceiling)
        .build()?;
    support::wait_ready(&client, &cfg, &mut server).await?;
    support::write_json(
        &cfg.output.join("clock.json"),
        &serde_json::json!({
        "origin_unix_ns":unix_ns,"clock":"std::time::Instant","cross_process_alignment":"startup wall-clock mapping; phase durations within a process are monotonic",
        "runner_pid":std::process::id(),"server_pid":server.id()}),
    )?;
    let sampler =
        support::sample_resources(db.clone(), client.clone(), cfg.clone(), origin, server.id())?;
    let accounts = Arc::new(accounts);
    storage::snapshot(&db, &cfg, "before-warmup").await?;
    let warm = load::generate(
        &cfg,
        &accounts,
        &client,
        origin,
        "warmup",
        cfg.warmup_secs,
        cfg.warmup_rate,
    )
    .await?;
    let warmup_drain = Instant::now();
    oracle::wait_drain(&db).await?;
    let warmup_settlement_drain = warmup_drain.elapsed().as_secs_f64();
    let initial = oracle::observed_balances(&db, &accounts).await?;
    support::write_json(&cfg.output.join("measurement-start.json"), &initial)?;
    storage::snapshot(&db, &cfg, "measurement-start").await?;
    let measured = load::generate(
        &cfg,
        &accounts,
        &client,
        origin,
        "measured",
        cfg.duration_secs,
        cfg.rate,
    )
    .await?;
    let settlement_drain = Instant::now();
    oracle::wait_drain(&db).await?;
    support::write_json(
        &cfg.output.join("settlement-drain.json"),
        &serde_json::json!({"warmup_seconds_after_client_drain":warmup_settlement_drain,
            "measured_seconds_after_client_drain":settlement_drain.elapsed().as_secs_f64()}),
    )?;
    storage::snapshot(&db, &cfg, "measurement-end").await?;
    let mut rows = warm;
    rows.extend(measured);
    load::correlate(&cfg, &mut rows)?;
    // Start the proof reader runtime only after timed windows; only the actual
    // server owns Cala workers while arrivals are being measured.
    db.start_accounting().await?;
    let audit = oracle::audit(&db, &accounts, &cfg, &rows, &initial).await?;
    server.stop()?;
    sampler.abort();
    let _ = sampler.await;
    provider_task.abort();
    load::summarize(&cfg, &rows, &audit, unix_ns)?;
    db.stop_accounting().await?;
    let pool = db.pool().clone();
    drop(db);
    tokio::time::timeout(Duration::from_secs(10), pool.close()).await?;
    if audit["passed"] != true {
        return Err("financial oracle failed; preserve database and evidence".into());
    }
    Ok(())
}
