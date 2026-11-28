//! Real SIGKILL at an observed phase, followed by ordinary worker recovery.
use super::support::{Lines, Result, Settings};
use super::{dataset, load, oracle, provider, support};
use axum::Router;
use axum::routing::post;
use oxsum_core::{Db, Tenants};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub async fn run(mut cfg: Settings) -> Result<()> {
    let stage = cfg.pause_stage.clone().ok_or("fault stage required")?;
    let expected_charge = if matches!(stage.as_str(), "usage_checkpoint" | "settled") {
        192
    } else {
        0
    };
    let expected_receipts = usize::from(matches!(
        stage.as_str(),
        "upstream_headers" | "usage_checkpoint" | "settled"
    ));
    dataset::create_database(&cfg.database, Some(&cfg.template)).await?;
    let db = Db::connect(&support::database_url(&cfg.database)?, 4).await?;
    let accounts: Vec<dataset::Account> =
        serde_json::from_slice(&std::fs::read(&cfg.credentials)?)?;
    let accounts = Arc::new(accounts);
    let origin = Instant::now();
    let mock = provider::Mock::new(&cfg.output, origin)?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", cfg.mock_port)).await?;
    let app = Router::new()
        .route("/v1/chat/completions", post(provider::respond))
        .with_state(mock);
    let task = tokio::spawn(async move { axum::serve(listener, app).await });
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()?;
    let mut server = support::start_server(&cfg)?;
    support::wait_ready(&client, &cfg, &mut server).await?;
    let request = {
        let cfg = Arc::new(cfg.clone());
        let accounts = accounts.clone();
        let client = client.clone();
        tokio::spawn(async move {
            load::generate(&cfg, &accounts, &client, origin, "fault", 1, 1).await
        })
    };
    let event_path = cfg.output.join("resources/phases.ndjson");
    let mut observed = None;
    while origin.elapsed() < Duration::from_secs(45) {
        if let Ok(bytes) = std::fs::read_to_string(&event_path) {
            observed = bytes
                .lines()
                .filter_map(|s| serde_json::from_str::<Value>(s).ok())
                .find(|v| v["stage"] == stage);
            if observed.is_some() {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let event = observed.ok_or("fault boundary was not reached; no crash claim")?;
    let killed_at = origin.elapsed().as_secs_f64();
    let killed_pid = server.id();
    server.kill()?;
    let rows = request.await??;
    std::fs::rename(
        &event_path,
        cfg.output.join("resources/phases-before-crash.ndjson"),
    )?;
    std::fs::rename(
        cfg.output.join("server.log"),
        cfg.output.join("server-before-crash.log"),
    )?;
    std::fs::rename(
        cfg.output.join(".env"),
        cfg.output.join(".before-crash.env"),
    )?;
    cfg.pause_stage = None;
    let mut replacement = support::start_server(&cfg)?;
    support::wait_ready(&client, &cfg, &mut replacement).await?;
    let replacement_pid = replacement.id();
    oracle::wait_drain(&db).await?;
    let recovered_at = origin.elapsed().as_secs_f64();
    let operations: Vec<Value> =
        sqlx::query_scalar("SELECT to_jsonb(o) FROM oxsum.request_operations o")
            .fetch_all(db.pool())
            .await?;
    let attempts: Vec<Value> =
        sqlx::query_scalar("SELECT to_jsonb(a) FROM oxsum.request_attempts a")
            .fetch_all(db.pool())
            .await?;
    let before_replay = std::fs::read_to_string(cfg.output.join("mock-receipts.ndjson"))?
        .lines()
        .count();
    let mut replay_status = None;
    if stage != "received" {
        let response = client
            .post(format!("{}/v1/chat/completions", cfg.base()))
            .bearer_auth(&accounts[0].keys[0].secret)
            .header("idempotency-key", &rows[0].request_id)
            .json(&load::body(&rows[0].request_id, true))
            .send()
            .await?;
        replay_status = Some(response.status().as_u16());
        let _ = response.bytes().await?;
    }
    let after_replay = std::fs::read_to_string(cfg.output.join("mock-receipts.ndjson"))?
        .lines()
        .count();
    let balances = oracle::balances(&db, &accounts).await?;
    let mut passed = before_replay == expected_receipts
        && after_replay == before_replay
        && operations.len() == usize::from(stage != "received")
        && balances.iter().enumerate().all(|(i, b)| {
            b["reserved"] == 0
                && b["available"] == support::FUNDING - if i == 0 { expected_charge } else { 0 }
        });
    if let Some(op) = operations.first() {
        passed &= op["charged_minor"] == expected_charge;
    }
    let holds: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.open_holds")
        .fetch_one(db.pool())
        .await?;
    let pending: i64 =
        sqlx::query_scalar("SELECT count(*) FROM oxsum.usage_recovery WHERE closed_at IS NULL")
            .fetch_one(db.pool())
            .await?;
    passed &= holds == 0 && pending == 0;
    let mut proof_verified = None;
    if stage != "received" {
        let op = &operations[0];
        let wallet = Tenants::new(db.pool().clone())
            .get(&accounts[0].tenant)
            .await?;
        let id = op["operation_id"].as_str().ok_or("operation id missing")?;
        let entry =
            oxsum_core::entry_id_for(&oxsum_core::settlement_key_for(&format!("req-{id}:hold")));
        let proof = wallet
            .receipt_proof(entry, None)
            .await?
            .ok_or("recovered settlement proof absent")?;
        let hash = proof.entry.content_hash();
        let verified = oxsum_verify::verify_bundle(&serde_json::to_string(&proof)?, &hash)?;
        passed &= verified;
        proof_verified = Some(verified);
        support::write_json(
            &cfg.output.join("proof.json"),
            &json!({"bundle":proof,"expected_hash":hash,"verified":verified}),
        )?;
    }
    for (name, values) in [
        ("operations.ndjson", &operations),
        ("attempts.ndjson", &attempts),
    ] {
        let out = Lines::new(&cfg.output.join(name))?;
        for value in values {
            out.push(value)?;
        }
    }
    let out = Lines::new(&cfg.output.join("requests.ndjson"))?;
    for row in &rows {
        out.push(row)?;
    }
    let result = json!({"passed":passed,"stage":stage,"expected_charge_minor":expected_charge,"expected_provider_receipts":expected_receipts,
        "provider_receipts":before_replay,"receipts_after_replay":after_replay,"replay_status":replay_status,"customers":balances,
        "open_holds":holds,"pending_recovery":pending,"proof_verified":proof_verified,
        "crash":{"signal":"SIGKILL","event":event,"killed_pid":killed_pid,"replacement_pid":replacement_pid,"killed_at_seconds":killed_at,
            "recovered_at_seconds":recovered_at,"recovery_seconds":recovered_at-killed_at,
            "configured_operation_lease_seconds":60,"hold_timeout_seconds":60,"evidence_window_seconds":900,"worker_poll_seconds":5,
            "hold_sweep_interval_seconds":60,"worker_claim_lease_seconds":300,"drain_bound_seconds":1330},
        "interpretation":"The observer parks only this dedicated fault process at the recorded boundary, then its parent sends SIGKILL. Replacement uses normal workers; no row backdating or forced settlement."});
    support::write_json(&cfg.output.join("financial-oracle.json"), &result)?;
    support::write_json(&cfg.output.join("summary.json"), &result)?;
    replacement.stop()?;
    task.abort();
    db.pool().close().await;
    if !passed {
        return Err("process-loss oracle failed; evidence and database preserved".into());
    }
    Ok(())
}
