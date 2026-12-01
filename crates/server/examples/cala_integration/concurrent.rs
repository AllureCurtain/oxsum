//! Two real gateways overlap financial maintenance in an independent process.
use super::support::{self, Result, Settings};
use super::{dataset, load};
use oxsum_core::{Db, KeyScope, ResetPeriod, Tenants};
use serde_json::{Value, json};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub async fn worker(cfg: &Settings) -> Result<()> {
    let accounts: Vec<dataset::Account> =
        serde_json::from_slice(&std::fs::read(&cfg.credentials)?)?;
    let db = Db::connect(&support::database_url(&cfg.database)?, 6).await?;
    db.start_accounting().await?;
    let tenants = Tenants::for_database(&db);
    let wallet = tenants.get(&accounts[3].tenant).await?;
    let on = time::OffsetDateTime::now_utc().date();
    let start = Instant::now();
    let expired = loop {
        let count = db.expire_due_promo_lots(&tenants, 10, on).await?;
        if count > 0 {
            break count;
        }
        if start.elapsed() > Duration::from_secs(10) {
            return Err("promo expiry boundary not reached".into());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    wallet.set_credit_limit("process-shrink", 50, on).await?;
    db.revoke_key(accounts[3].id, accounts[3].keys[9].id, KeyScope::All)
        .await?
        .ok_or("revocation missing")?;
    let rollover = db.rollover_due_subscriptions().await?;
    let previous = on
        .replace_day(1)?
        .previous_day()
        .ok_or("previous month missing")?
        .replace_day(1)?;
    let seal = wallet.close_month(previous).await?;
    support::write_json(
        &cfg.output.join("maintenance-result.json"),
        &json!({
        "pid":std::process::id(),"expired":expired,"elapsed_seconds":start.elapsed().as_secs_f64(),
        "rollover":{"rolled":rollover.rolled,"expired":rollover.expired},"seal":seal,"revoked_key":accounts[3].keys[9].id}),
    )?;
    drop((wallet, tenants));
    db.stop_accounting().await?;
    let pool = db.pool().clone();
    drop(db);
    tokio::time::timeout(Duration::from_secs(10), pool.close()).await?;
    Ok(())
}

pub async fn run(
    db: &Db,
    cfg: &Settings,
    second: &Settings,
    accounts: &[dataset::Account],
) -> Result<Value> {
    let tenants = Tenants::for_database(db);
    let wallet = tenants.get(&accounts[3].tenant).await?;
    let other = tenants.get(&accounts[4].tenant).await?;
    let now = time::OffsetDateTime::now_utc();
    wallet
        .set_credit_limit("process-grant", 100, now.date())
        .await?;
    let lot = db
        .grant_promo_lot(
            &wallet,
            accounts[3].id,
            "admin",
            "process-expiry",
            1000,
            Some(now + time::Duration::seconds(3)),
            now.date(),
        )
        .await?;
    let plan = db
        .set_subscription_plan(
            "process-rollover",
            Some(1),
            ResetPeriod::Daily,
            true,
            None,
            None,
            true,
            0,
        )
        .await?;
    let subscription = db
        .bind_subscription(accounts[3].id, plan.plan_id, "admin", None)
        .await?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()?;
    let mut requests = Vec::new();
    for (account, base) in [(&accounts[3], cfg.base()), (&accounts[4], second.base())] {
        let id = uuid::Uuid::new_v4().to_string();
        requests.push(
            client
                .post(format!("{base}/v1/chat/completions"))
                .bearer_auth(&account.keys[0].secret)
                .header("idempotency-key", &id)
                .json(&load::body(&id, true))
                .send(),
        );
    }
    let b = requests.pop().ok_or("second request missing")?;
    let a = requests.pop().ok_or("first request missing")?;
    let (a, b) = tokio::join!(a, b);
    let a = a?;
    let b = b?;
    if a.status() != 200 || b.status() != 200 {
        return Err("concurrent gateway admission failed".into());
    }
    let pending = wallet.reserved().await?;
    if pending == 0 {
        return Err("maintenance was not overlapped with a reservation".into());
    }
    // Only this synthetic source's period is positioned at a due boundary.
    // No production timeout, lease, evidence window or retry setting changes.
    sqlx::query("UPDATE oxsum.org_subscriptions SET current_period_start=now()-interval '2 days',current_period_end=now()-interval '1 second' WHERE subscription_id=$1")
        .bind(subscription.subscription_id).execute(db.pool()).await?;
    sqlx::query("UPDATE oxsum.subscription_periods SET period_start=now()-interval '2 days',period_end=now()-interval '1 second' WHERE subscription_id=$1 AND outcome='open'")
        .bind(subscription.subscription_id).execute(db.pool()).await?;
    let log = std::fs::File::create(cfg.output.join("maintenance.log"))?;
    let mut child = Command::new(std::env::current_exe()?)
        .arg("maintenance")
        .arg(cfg.output.join("workload.json"))
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log))
        .spawn()?;
    let (a, b) = tokio::join!(a.text(), b.text());
    let a = a?;
    let b = b?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err("maintenance process failed".into());
            }
            break;
        }
        if start.elapsed() > Duration::from_secs(20) {
            child.kill()?;
            child.wait()?;
            return Err("maintenance deadlock".into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let maintenance: Value =
        serde_json::from_slice(&std::fs::read(cfg.output.join("maintenance-result.json"))?)?;
    let denied = client
        .post(format!("{}/v1/chat/completions", second.base()))
        .bearer_auth(&accounts[3].keys[9].secret)
        .json(&load::body(&uuid::Uuid::new_v4().to_string(), false))
        .send()
        .await?
        .status()
        .as_u16();
    let lot = db.promo_lot(lot.lot_id).await?.ok_or("lot disappeared")?;
    let passed = a.contains("[DONE]")
        && b.contains("[DONE]")
        && denied == 401
        && wallet.reserved().await? == 0
        && other.reserved().await? == 0
        && wallet.available().await? == support::FUNDING + 50
        && other.available().await? == support::FUNDING - 192
        && lot.closed_at.is_some()
        && maintenance["rollover"]["rolled"] == 1;
    let result = json!({"passed":passed,"maintenance":maintenance,"reserved_during_maintenance":pending,
        "customer_available":wallet.available().await?,"other_available":other.available().await?,
        "revoked_key_status":denied,"sse_terminal_success":[a.contains("[DONE]"),b.contains("[DONE]")],
        "scope":"two real server processes plus separate expiry, credit shrink, rollover, key revocation and seal process"});
    support::write_json(&cfg.output.join("concurrent-maintenance.json"), &result)?;
    if !passed {
        return Err("cross-process maintenance exact oracle failed".into());
    }
    Ok(result)
}
