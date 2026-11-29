//! Independent process races using production Wallet and two HTTP servers.

use super::support::{self, Result, Settings};
use super::{concurrent, dataset, load, oracle, provider};
use axum::{Router, routing};
use oxsum_core::{Db, Tenants};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub async fn wallet_worker(cfg: &Settings, name: &str) -> Result<()> {
    let db = Db::connect(&support::database_url(&cfg.database)?, 4).await?;
    db.start_accounting().await?;
    let accounts: Vec<dataset::Account> =
        serde_json::from_slice(&std::fs::read(&cfg.credentials)?)?;
    let tenants = Tenants::for_database(&db);
    let wallet = tenants
        .get(&accounts[if name == "hold-independent" { 2 } else { 0 }].tenant)
        .await?;
    support::write_json(
        &cfg.output.join(format!("{name}-ready.json")),
        &json!({"pid":std::process::id()}),
    )?;
    let start = Instant::now();
    while name != "hold-independent" && !cfg.output.join("race-start.json").exists() {
        if start.elapsed() > Duration::from_secs(20) {
            return Err("race barrier timeout".into());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let result = wallet
        .hold(
            name,
            "two-process reservation",
            80,
            time::OffsetDateTime::now_utc().date(),
        )
        .await;
    if name == "hold-independent" && result.is_ok() {
        wallet
            .settle(
                name,
                "Independent customer process closure",
                30,
                time::OffsetDateTime::now_utc().date(),
            )
            .await?;
    }
    support::write_json(
        &cfg.output.join(format!("{name}-result.json")),
        &json!({
        "accepted":result.is_ok(),"error":result.err().map(|e|e.to_string()),"pid":std::process::id()}),
    )?;
    drop((wallet, tenants));
    db.stop_accounting().await?;
    let pool = db.pool().clone();
    drop(db);
    tokio::time::timeout(Duration::from_secs(10), pool.close()).await?;
    Ok(())
}

pub async fn run(cfg: Settings) -> Result<()> {
    dataset::create_database(&cfg.database, Some(&cfg.template)).await?;
    let db = Db::connect(&support::database_url(&cfg.database)?, 6).await?;
    db.start_accounting().await?;
    let accounts: Vec<dataset::Account> =
        serde_json::from_slice(&std::fs::read(&cfg.credentials)?)?;
    let tenants = Tenants::for_database(&db);
    let wallet = tenants.get(&accounts[0].tenant).await?;
    let on = time::OffsetDateTime::now_utc().date();
    wallet
        .adjust(
            "race-budget",
            "Bounded process race fixture",
            100 - support::FUNDING,
            on,
        )
        .await?;
    let executable = std::env::current_exe()?;
    let mut children = Vec::new();
    for name in ["hold-a", "hold-b"] {
        let log = std::fs::File::create(cfg.output.join(format!("{name}.log")))?;
        children.push(
            Command::new(&executable)
                .arg(name)
                .arg(cfg.output.join("workload.json"))
                .stdout(Stdio::from(log.try_clone()?))
                .stderr(Stdio::from(log))
                .spawn()?,
        );
    }
    let start = Instant::now();
    while !["hold-a", "hold-b"]
        .iter()
        .all(|name| cfg.output.join(format!("{name}-ready.json")).exists())
    {
        if start.elapsed() > Duration::from_secs(30) {
            return Err("worker readiness timeout".into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    support::write_json(
        &cfg.output.join("race-start.json"),
        &json!({"unix_ns":support::unix_ns()}),
    )?;
    for child in &mut children {
        if !child.wait()?.success() {
            return Err("wallet worker failed".into());
        }
    }
    let mut accepted = Vec::new();
    for name in ["hold-a", "hold-b"] {
        let result: Value = serde_json::from_slice(&std::fs::read(
            cfg.output.join(format!("{name}-result.json")),
        )?)?;
        if result["accepted"] == true {
            accepted.push(name);
        } else if result["error"]
            .as_str()
            .is_none_or(|e| !e.contains("insufficient"))
        {
            return Err(format!("race failed for an unrelated reason: {result}").into());
        }
    }
    if accepted.len() != 1 || wallet.reserved().await? != 80 || wallet.available().await? != 20 {
        return Err("two processes exceeded 100 funds with 80 holds".into());
    }
    wallet
        .settle(accepted[0], "two-process charge", 30, on)
        .await?;
    if wallet.available().await? != 70
        || wallet.settled().await? != 70
        || wallet.reserved().await? != 0
    {
        return Err("reservation closure did not leave exactly 70".into());
    }
    // Deliberately hold customer 0's exact production financial guard in this
    // process while a separate process commits customer 2's hold and charge.
    let business: uuid::Uuid = sqlx::query_scalar(
        "SELECT business_id FROM oxsum.customer_profiles WHERE organization_id=$1",
    )
    .bind(accounts[0].id)
    .fetch_one(db.pool())
    .await?;
    let mut hash = Sha256::new();
    hash.update(b"oxsum/customer-financial-lock/v1");
    hash.update(business.as_bytes());
    hash.update(accounts[0].id.as_bytes());
    let bytes: [u8; 32] = hash.finalize().into();
    let lock_key = i64::from_le_bytes(bytes[..8].try_into()?);
    let mut locked = db.pool().begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(lock_key)
        .execute(&mut *locked)
        .await?;
    let log = std::fs::File::create(cfg.output.join("hold-independent.log"))?;
    let mut independent = Command::new(&executable)
        .arg("hold-independent")
        .arg(cfg.output.join("workload.json"))
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log))
        .spawn()?;
    let independent_started = Instant::now();
    loop {
        if let Some(status) = independent.try_wait()? {
            if !status.success() {
                return Err("independent customer process failed".into());
            }
            break;
        }
        if independent_started.elapsed() > Duration::from_secs(10) {
            independent.kill()?;
            independent.wait()?;
            return Err("independent customer blocked behind foreign guard".into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let independent_result: Value = serde_json::from_slice(&std::fs::read(
        cfg.output.join("hold-independent-result.json"),
    )?)?;
    if independent_result["accepted"] != true {
        return Err("independent reservation failed".into());
    }
    let independent_seconds = independent_started.elapsed().as_secs_f64();
    locked.rollback().await?;
    // Both real servers share one database, but have independent runtime queues.
    let origin = Instant::now();
    let mock = provider::Mock::new(&cfg.output, origin)?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", cfg.mock_port)).await?;
    let app = Router::new()
        .route("/v1/chat/completions", routing::post(provider::respond))
        .with_state(mock);
    let provider = tokio::spawn(async move { axum::serve(listener, app).await });
    let mut second = cfg.clone();
    second.output = cfg.output.join("second");
    second.server_port += 1;
    std::fs::create_dir_all(second.output.join("resources"))?;
    let mut one = support::start_server(&cfg)?;
    let mut two = support::start_server(&second)?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()?;
    support::wait_ready(&client, &cfg, &mut one).await?;
    support::wait_ready(&client, &second, &mut two).await?;
    let request = uuid::Uuid::new_v4().to_string();
    let body = load::body(&request, false);
    let call = |base: String| {
        client
            .post(format!("{base}/v1/chat/completions"))
            .bearer_auth(&accounts[1].keys[0].secret)
            .header("idempotency-key", &request)
            .json(&body)
            .send()
    };
    let (a, b) = tokio::join!(call(cfg.base()), call(second.base()));
    let mut statuses = Vec::new();
    for response in [a?, b?] {
        statuses.push(response.status().as_u16());
        let _ = response.bytes().await?;
    }
    oracle::wait_drain(&db).await?;
    let receipt_count = std::fs::read_to_string(cfg.output.join("mock-receipts.ndjson"))?
        .lines()
        .count();
    let operations: Vec<Value> =
        sqlx::query_scalar("SELECT to_jsonb(o) FROM oxsum.request_operations o")
            .fetch_all(db.pool())
            .await?;
    let other = tenants.get(&accounts[1].tenant).await?;
    let passed = receipt_count == 1
        && operations.len() == 1
        && operations[0]["charged_minor"] == 192
        && statuses.contains(&200)
        && other.available().await? == support::FUNDING - 192
        && other.reserved().await? == 0;
    let maintenance = concurrent::run(&db, &cfg, &second, &accounts).await?;
    if oracle::observed_balances(&db, &accounts[..5]).await?
        != oracle::balances(&db, &accounts[..5]).await?
    {
        return Err("independent observer differs from Wallet balances".into());
    }
    support::write_json(
        &cfg.output.join("summary.json"),
        &json!({"passed":passed,
        "wallet_race":{"funds":100,"each_reserve":80,"accepted":accepted,"settled_charge":30,"final_available":70},
        "independent_customer":{"passed":true,"seconds_while_foreign_guard_held":independent_seconds,"result":independent_result},
        "server_pids":[one.id(),two.id()],"statuses":statuses,"provider_receipts":receipt_count,
        "operations":operations,"gateway_charge":192,"concurrent_maintenance":maintenance}),
    )?;
    one.stop()?;
    two.stop()?;
    provider.abort();
    drop((wallet, other, tenants));
    db.stop_accounting().await?;
    let pool = db.pool().clone();
    drop(db);
    tokio::time::timeout(Duration::from_secs(10), pool.close()).await?;
    if !passed {
        return Err("two-server replay duplicated or lost a financial outcome".into());
    }
    Ok(())
}
