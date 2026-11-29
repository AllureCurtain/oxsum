//! Deterministic shared-account and synchronous-set lock probes, not throughput tests.
use crate::engine;
use anyhow::{Result, ensure};
use cala_ledger::account_set::NewAccountSet;
use cala_ledger::tx_template::Params;
use cala_ledger::{AccountId, BalanceRollup, CalaLedger};
use rust_decimal::Decimal;
use serde_json::json;
use std::time::{Duration, Instant};
use uuid::Uuid;

pub(crate) async fn run(ledger: &CalaLedger) -> Result<()> {
    for n in [80, 81] {
        engine::provision(ledger, engine::customer(n), 100 * engine::SCALE).await?;
    }
    probe(ledger, "attributed", false, false).await?;
    probe(ledger, "shared_revenue", true, true).await?;
    let set = ledger
        .account_sets()
        .create(
            NewAccountSet::builder()
                .id(engine::id("sync-set"))
                .name("Synchronous Business revenue")
                .journal_id(engine::journal())
                .balance_rollup(BalanceRollup::Synchronous)
                .build(),
        )
        .await?;
    for n in [80, 81] {
        ledger
            .account_sets()
            .add_member(
                set.id(),
                AccountId::from(engine::account(engine::customer(n), "revenue")),
            )
            .await?;
    }
    probe(ledger, "synchronous_aggregate", false, true).await?;
    Ok(())
}
async fn probe(ledger: &CalaLedger, label: &str, shared: bool, expected_block: bool) -> Result<()> {
    let mut first = ledger.begin_operation().await?;
    let params = |customer: u32, revenue: Uuid| {
        let mut p = Params::new();
        p.insert(
            "wallet",
            engine::account(engine::customer(customer), "wallet"),
        );
        p.insert(
            "funding",
            engine::account(engine::customer(customer), "funding"),
        );
        p.insert("revenue", revenue);
        p.insert("units", Decimal::ONE);
        p.insert("charge", Decimal::ZERO);
        p
    };
    ledger
        .post_transaction_in_op(
            &mut first,
            engine::id(&format!("{label}-a")).into(),
            "reserve-v1",
            params(80, engine::account(engine::customer(80), "revenue")),
        )
        .await?;
    let second_ledger = ledger.clone();
    let p = params(
        81,
        engine::account(engine::customer(if shared { 80 } else { 81 }), "revenue"),
    );
    let tx = engine::id(&format!("{label}-b"));
    let start = Instant::now();
    let mut task = tokio::spawn(async move {
        let mut op = second_ledger.begin_operation().await?;
        second_ledger
            .post_transaction_in_op(&mut op, tx.into(), "reserve-v1", p)
            .await?;
        // Probe transactions intentionally roll back, including staged hooks.
        Ok::<_, anyhow::Error>(())
    });
    let completed = tokio::time::timeout(Duration::from_millis(300), &mut task).await;
    let blocked = completed.is_err();
    let waits:serde_json::Value=sqlx::query_scalar("SELECT coalesce(jsonb_agg(t),'[]') FROM (SELECT wait_event_type,wait_event,count(*) FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' GROUP BY wait_event_type,wait_event) t").fetch_one(ledger.pool()).await?;
    drop(first);
    if let Ok(result) = completed {
        result??;
    } else {
        tokio::time::timeout(Duration::from_secs(3), task).await???;
    }
    ensure!(blocked == expected_block, "unexpected {label} contention");
    println!(
        "{}",
        json!({"gate":"contention_probe","mapping":label,"blocked_300ms":blocked,"elapsed_ms":start.elapsed().as_secs_f64()*1000.0,"waits":waits,"status":"passed"})
    );
    Ok(())
}
