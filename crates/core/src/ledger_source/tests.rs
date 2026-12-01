//! Actual-effect, immutable fact and caller-snapshot reader regressions.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use doubleentry::{EntryId, Hash};
use sqlx::PgPool;
use time::macros::date;
use uuid::Uuid;

use crate::{Db, FinancialOp, Wallet};

struct World {
    pool: PgPool,
    wallet: Wallet,
    tenant: String,
}
async fn world() -> Option<World> {
    let url = std::env::var("OXSUM_CALA_ADAPTER_TEST_DATABASE_URL").ok()?;
    let db = Db::connect(&url, 8).await.unwrap();
    db.migrate().await.unwrap();
    let customer = Uuid::new_v4();
    let tenant = customer.simple().to_string();
    sqlx::query("INSERT INTO oxsum.organizations (organization_id,name,tenant_id,kind) VALUES ($1,'Source fixture',$2,'personal')")
        .bind(customer).bind(&tenant).execute(db.pool()).await.unwrap();
    let wallet = Wallet::open(db.pool().clone(), &tenant).await.unwrap();
    // A dedicated caller pool has no Cala LISTEN connections. Exhaust all of
    // its slots to test the reader boundary, while the process engine owns its
    // independent notification and posting connections.
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await
        .unwrap();
    Some(World {
        pool,
        wallet,
        tenant,
    })
}

#[tokio::test]
async fn source_reads_actual_effects_and_scopes_identity() {
    let Some(w) = world().await else { return };
    let receipt = w
        .wallet
        .top_up("source", 100, date!(2026 - 11 - 29))
        .await
        .unwrap();
    let mut op = FinancialOp::begin(&w.pool).await.unwrap();
    let captured = super::entry_in(op.connection(), &w.tenant, receipt.entry_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(captured.content_hash, receipt.content_hash);
    assert_eq!(captured.entry.idempotency_key().as_bytes(), b"source");
    assert_eq!(captured.entry.postings().len(), 2);
    assert_eq!(captured.entry.event().record.transactions.len(), 1);
    assert!(
        super::entry_in(op.connection(), &w.tenant, EntryId::generate())
            .await
            .unwrap()
            .is_none()
    );
    op.rollback().await.unwrap();
    let other = world().await.unwrap();
    let mut op = FinancialOp::begin(&w.pool).await.unwrap();
    assert!(
        super::entry_in(op.connection(), &other.tenant, receipt.entry_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn every_canonical_field_and_actual_entry_tamper_is_rejected() {
    let Some(w) = world().await else { return };
    let receipt = w
        .wallet
        .top_up("tamper", 100, date!(2026 - 11 - 29))
        .await
        .unwrap();
    let mutations = [
        (
            "financial_evidence_records",
            "record_json=jsonb_set(record_json,'{bookingDay}','1')",
        ),
        (
            "financial_evidence_records",
            "digest=decode(repeat('00',32),'hex')",
        ),
        (
            "financial_evidence_records",
            "canonical_record=decode('00','hex')",
        ),
        (
            "financial_evidence_facts",
            "facts_json=jsonb_set(facts_json,'{description}','\"changed\"')",
        ),
        (
            "financial_evidence_facts",
            "facts_json=jsonb_set(facts_json,'{sourceKey}','\"changed\"')",
        ),
        (
            "financial_evidence_facts",
            "facts_json=jsonb_set(facts_json,'{actor}','\"changed\"')",
        ),
        (
            "financial_evidence_facts",
            "facts_json=jsonb_set(facts_json,'{correlation}','\"changed\"')",
        ),
        (
            "financial_evidence_facts",
            "facts_json=jsonb_set(facts_json,'{document}','\"changed\"')",
        ),
    ];
    for (table, change) in mutations {
        let mut op = FinancialOp::begin(&w.pool).await.unwrap();
        // A retained isolated test transaction simulates an owner compromise.
        // Restore all triggers and bytes by rollback, never commit the tamper.
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "ALTER TABLE oxsum.{table} DISABLE TRIGGER USER"
        )))
        .execute(op.connection())
        .await
        .unwrap();
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE oxsum.{table} SET {change} WHERE event_id=$1"
        )))
        .bind(receipt.entry_id.as_uuid())
        .execute(op.connection())
        .await
        .unwrap();
        let rows = super::entries_in(op.connection(), &w.tenant, &[*receipt.entry_id.as_uuid()])
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].verification.is_err(), "{table}: {change}");
        op.rollback().await.unwrap();
    }
    let mut op = FinancialOp::begin(&w.pool).await.unwrap();
    sqlx::query("UPDATE public.cala_entry_events SET event=jsonb_set(event,'{values,units}','\"101\"') WHERE id IN (SELECT entry_id FROM oxsum.accounting_effect_entries WHERE effect_id IN (SELECT effect_id FROM oxsum.financial_evidence_effects WHERE event_id=$1)) AND sequence=1")
        .bind(receipt.entry_id.as_uuid()).execute(op.connection()).await.unwrap();
    assert!(
        super::entry_in(op.connection(), &w.tenant, receipt.entry_id)
            .await
            .is_err()
    );
    op.rollback().await.unwrap();
}

#[tokio::test]
async fn caller_snapshot_sees_own_effect_and_never_borrows_another_connection() {
    let Some(w) = world().await else { return };
    let mut op = FinancialOp::begin(&w.pool).await.unwrap();
    let receipt = w
        .wallet
        .top_up_in(&mut op, "uncommitted", 100, date!(2026 - 11 - 29))
        .await
        .unwrap();
    let held: Vec<_> = vec![
        w.pool.acquire().await.unwrap(),
        w.pool.acquire().await.unwrap(),
        w.pool.acquire().await.unwrap(),
    ];
    let read = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        super::entry_in(op.connection(), &w.tenant, receipt.entry_id),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    assert_eq!(read.content_hash, receipt.content_hash);
    op.rollback().await.unwrap();
    drop(held);
    let mut conn = w.pool.acquire().await.unwrap();
    assert!(
        super::entry_in(&mut conn, &w.tenant, receipt.entry_id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(w.wallet.available().await.unwrap(), 0);
}

#[tokio::test]
async fn repeatable_read_retains_prefix_while_new_effect_commits() {
    let Some(w) = world().await else { return };
    let before = w
        .wallet
        .top_up("before", 100, date!(2026 - 11 - 29))
        .await
        .unwrap();
    let mut op = FinancialOp::begin(&w.pool).await.unwrap();
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(op.connection())
        .await
        .unwrap();
    let original = super::entry_in(op.connection(), &w.tenant, before.entry_id)
        .await
        .unwrap()
        .unwrap();
    let later = w
        .wallet
        .top_up("later", 200, date!(2026 - 11 - 29))
        .await
        .unwrap();
    assert!(
        super::entry_in(op.connection(), &w.tenant, later.entry_id)
            .await
            .unwrap()
            .is_none()
    );
    let retained = super::entry_in(op.connection(), &w.tenant, before.entry_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retained.content_hash, original.content_hash);
    assert_ne!(retained.content_hash, Hash::from_bytes([0; 32]));
    op.rollback().await.unwrap();
}

#[tokio::test]
async fn shared_views_reject_fractional_entries_and_preserve_event_dates() {
    let Some(w) = world().await else { return };
    let receipt = w
        .wallet
        .top_up("view-exact", 100, date!(2026 - 11 - 29))
        .await
        .unwrap();
    let (day, count, amount): (time::Date, i64, i64) = sqlx::query_as("SELECT e.booking_date,count(p.*),sum(p.amount_minor)::bigint FROM oxsum.financial_event_rows e JOIN oxsum.accounting_posting_rows p USING(business_id,customer_id,entry_id) WHERE e.entry_id=$1 AND e.tenant_id=$2 GROUP BY e.booking_date")
        .bind(receipt.entry_id.as_uuid()).bind(&w.tenant).fetch_one(&w.pool).await.unwrap();
    assert_eq!((day, count, amount), (date!(2026 - 11 - 29), 2, 200));
    let layers: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT layer FROM oxsum.accounting_posting_rows WHERE entry_id=$1",
    )
    .bind(receipt.entry_id.as_uuid())
    .fetch_all(&w.pool)
    .await
    .unwrap();
    assert_eq!(layers, vec!["settled"]);
    for amount in ["0.5", "-1", "9223372036854775808", "NaN"] {
        let mut op = FinancialOp::begin(&w.pool).await.unwrap();
        sqlx::query("UPDATE public.cala_entry_events SET event=jsonb_set(event,'{values,units}',to_jsonb($2::text)) WHERE id IN (SELECT engine_entry_id FROM oxsum.accounting_posting_rows WHERE entry_id=$1) AND sequence=1")
            .bind(receipt.entry_id.as_uuid()).bind(amount).execute(op.connection()).await.unwrap();
        let value = sqlx::query_scalar::<_, i64>(
            "SELECT sum(amount_minor)::bigint FROM oxsum.accounting_posting_rows WHERE entry_id=$1",
        )
        .bind(receipt.entry_id.as_uuid())
        .fetch_one(op.connection())
        .await;
        assert!(value.is_err(), "invalid amount {amount} was accepted");
        op.rollback().await.unwrap();
    }
}

#[tokio::test]
async fn period_checkpoint_recomputes_complete_history_and_refuses_omission() {
    let Some(w) = world().await else { return };
    w.wallet
        .top_up("october", 100, date!(2026 - 10 - 14))
        .await
        .unwrap();
    let seal = w.wallet.close_month(date!(2026 - 10 - 01)).await.unwrap();
    assert_eq!(seal.entry_count, 1);
    assert_eq!(seal.tree_head.size, 1);
    assert_eq!(
        w.wallet
            .close_month(date!(2026 - 10 - 01))
            .await
            .unwrap()
            .seal_hash,
        seal.seal_hash
    );
    assert!(
        w.wallet
            .top_up("closed", 1, date!(2026 - 10 - 30))
            .await
            .is_err()
    );
    let ids:Vec<Uuid>=sqlx::query_scalar("SELECT event_id FROM oxsum.financial_evidence_records r JOIN oxsum.organizations o ON o.organization_id=r.customer_id WHERE o.tenant_id=$1 ORDER BY position")
        .bind(&w.tenant).fetch_all(&w.pool).await.unwrap();
    let mut connection = w.pool.acquire().await.unwrap();
    let mut events = Vec::new();
    for id in &ids {
        events.push(
            super::entry_in(&mut connection, &w.tenant, EntryId::from_uuid(*id))
                .await
                .unwrap()
                .unwrap()
                .entry
                .event()
                .clone(),
        );
    }
    seal.verify_complete_history(&events[..1]).unwrap();
    assert!(seal.verify_complete_history(&[]).is_err());
    assert!(seal.verify_complete_history(&events).is_err());
    let mut log = doubleentry::merkle::MerkleLog::new();
    for event in &events {
        log.append(event.content_hash().unwrap());
    }
    seal.verify_marker(
        &events[1],
        &log.inclusion_proof(1).unwrap(),
        Some(&log.consistency_proof(1).unwrap()),
        &log.head(),
    )
    .unwrap();
    let mut wrong = seal.clone();
    wrong.checkpoint[0].settled += 1;
    assert!(wrong.verify().is_err());
    wrong = seal.clone();
    wrong.entry_count = 2;
    assert!(wrong.verify().is_err());
    wrong = seal.clone();
    wrong.ledger.push_str("/foreign");
    assert!(wrong.verify_complete_history(&events[..1]).is_err());
    let mut tamper = events[0].clone();
    tamper.record.context.position = 1;
    assert!(seal.verify_complete_history(&[tamper]).is_err());
    drop(connection);
    let export = w.wallet.period_export("2026-10").await.unwrap().unwrap();
    export.verify(&seal.ledger, &export.head).unwrap();
    assert!(export.verify("foreign", &export.head).is_err());
    let page = w
        .wallet
        .accounting_event_page(seal.tree_head.size, 0, 1)
        .await
        .unwrap();
    page.verify(&seal.ledger, &seal.tree_head).unwrap();
    assert_eq!(page.next, None);
    seal.verify_complete_history(
        &page
            .entries
            .iter()
            .map(|e| e.entry.clone())
            .collect::<Vec<_>>(),
    )
    .unwrap();
    if let Ok(directory) = std::env::var("OXSUM_CALA_FIXTURE_DIR") {
        std::fs::create_dir_all(&directory).unwrap();
        let fixture = serde_json::json!({"export":export,"page":page,"history":events[..1],"customer":events[0].record.context.customer_id});
        std::fs::write(
            std::path::Path::new(&directory).join("accounting-period.json"),
            serde_json::to_vec_pretty(&fixture).unwrap(),
        )
        .unwrap();
    }
    let next = w
        .wallet
        .top_up("after-close", 50, date!(2026 - 11 - 29))
        .await
        .unwrap();
    assert!(next.is_new);
    assert_eq!(w.wallet.available().await.unwrap(), 150);
}

#[tokio::test]
async fn wallet_facades_reuse_one_process_accounting_runtime() {
    let Some(w) = world().await else { return };
    let first = crate::accounting::ProcessAccounting::shared(&w.pool)
        .await
        .unwrap();
    let second = crate::accounting::ProcessAccounting::shared(&w.pool)
        .await
        .unwrap();
    assert!(std::sync::Arc::ptr_eq(&first, &second));
}

#[tokio::test]
async fn empty_genesis_period_exports_a_real_marker_without_fake_consistency() {
    let Some(w) = world().await else { return };
    let seal = w.wallet.close_month(date!(2026 - 10 - 01)).await.unwrap();
    assert_eq!(seal.tree_head.size, 0);
    let export = w.wallet.period_export("2026-10").await.unwrap().unwrap();
    assert!(export.prefix.is_none());
    export.verify(&seal.ledger, &export.head).unwrap();
    seal.verify_complete_history(&[]).unwrap();
    let page = w.wallet.accounting_event_page(0, 0, 1).await.unwrap();
    page.verify(&seal.ledger, &seal.tree_head).unwrap();
    assert!(page.entries.is_empty());
}
