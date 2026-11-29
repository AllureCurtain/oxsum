//! Transaction and external-dispatch regressions through production workflows.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use sqlx::PgPool;
use time::macros::date;
use uuid::Uuid;

use crate::{
    Db, FinancialOp, RailSettlement, RailVerifier, SettleRefusal, Tenants, VerifiedPayment, Wallet,
};

async fn world() -> Option<(Db, Uuid, Tenants, Arc<Wallet>)> {
    let url = std::env::var("OXSUM_CALA_ADAPTER_TEST_DATABASE_URL").ok()?;
    let db = Db::connect(&url, 8).await.unwrap();
    db.migrate().await.unwrap();
    db.start_accounting().await.unwrap();
    let customer = Uuid::new_v4();
    let tenant = customer.simple().to_string();
    sqlx::query("INSERT INTO oxsum.organizations(organization_id,name,tenant_id,kind) VALUES($1,'Commercial fixture',$2,'personal')")
        .bind(customer).bind(&tenant).execute(db.pool()).await.unwrap();
    let tenants = Tenants::for_database(&db);
    let wallet = tenants.get(&tenant).await.unwrap();
    Some((db, customer, tenants, wallet))
}

#[tokio::test]
async fn manual_receipt_failure_rolls_back_funds_evidence_source_and_audit() {
    let Some((db, customer, tenants, wallet)) = world().await else {
        return;
    };
    let name = format!("fixture_deposit_{}", customer.simple());
    sqlx::query(sqlx::AssertSqlSafe(format!("ALTER TABLE oxsum.deposits ADD CONSTRAINT {name} CHECK(organization_id <> '{customer}'::uuid) NOT VALID")))
        .execute(db.pool()).await.unwrap();
    let request = crate::ManualReceiptRequest {
        idempotency_key: "atomic-manual".into(),
        amount_minor: 100,
        reference: customer.to_string(),
        reason: "Confirmed external receipt".into(),
    };
    assert!(
        db.manual_receipt(
            crate::FundingAuthority::Deployment,
            &tenants,
            customer,
            &request
        )
        .await
        .is_err()
    );
    assert_eq!(wallet.available().await.unwrap(), 0);
    let sources: i64 =
        sqlx::query_scalar("SELECT count(*) FROM oxsum.manual_receipts WHERE organization_id=$1")
            .bind(customer)
            .fetch_one(db.pool())
            .await
            .unwrap();
    let evidence: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM oxsum.financial_evidence_records WHERE customer_id=$1",
    )
    .bind(customer)
    .fetch_one(db.pool())
    .await
    .unwrap();
    let audit: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.admin_audit WHERE target=$1")
        .bind(customer.to_string())
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!((sources, evidence, audit), (0, 0, 0));
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "ALTER TABLE oxsum.deposits DROP CONSTRAINT {name}"
    )))
    .execute(db.pool())
    .await
    .unwrap();
    let receipt = db
        .manual_receipt(
            crate::FundingAuthority::Deployment,
            &tenants,
            customer,
            &request,
        )
        .await
        .unwrap();
    assert!(receipt.is_new);
    assert!(
        !db.manual_receipt(
            crate::FundingAuthority::Deployment,
            &tenants,
            customer,
            &request
        )
        .await
        .unwrap()
        .is_new
    );
    assert_eq!(wallet.available().await.unwrap(), 100);
    let deposits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM oxsum.deposits WHERE organization_id=$1 AND status='credited'",
    )
    .bind(customer)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(deposits, 1);
    db.stop_accounting().await.unwrap();
}

#[derive(Debug)]
struct Rail {
    pool: PgPool,
    customer: Uuid,
    reference: String,
    calls: AtomicUsize,
    unknown: bool,
    hang: bool,
}
impl RailVerifier for Rail {
    fn verify<'a>(
        &'a self,
        _payload: &'a [u8],
        _amount: Option<i64>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<VerifiedPayment>> + Send + 'a>>
    {
        Box::pin(async move {
            Some(VerifiedPayment {
                amount_minor: 100,
                payment_ref: self.reference.clone(),
                payer: "fixture-payer".into(),
                context: serde_json::Value::Null,
            })
        })
    }
    fn settle<'a>(
        &'a self,
        _payment: &'a VerifiedPayment,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<RailSettlement, SettleRefusal>> + Send + 'a>,
    > {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            // A separate connection can acquire this customer's financial guard
            // during the external phase: the request holds no SQL transaction.
            let mut op = FinancialOp::begin(&self.pool).await.unwrap();
            op.lock_organization(self.customer).await.unwrap();
            op.commit().await.unwrap();
            if self.hang {
                std::future::pending::<()>().await;
            }
            if self.unknown {
                return Err(SettleRefusal {
                    reason: "lost external reply".into(),
                    may_have_settled: true,
                });
            }
            Ok(RailSettlement {
                tx_hash: format!("confirmed-{}", self.reference),
            })
        })
    }
}
fn rail(db: &Db, customer: Uuid, unknown: bool, hang: bool) -> Rail {
    Rail {
        pool: db.pool().clone(),
        customer,
        reference: Uuid::new_v4().to_string(),
        calls: AtomicUsize::new(0),
        unknown,
        hang,
    }
}

#[tokio::test]
async fn external_settlement_runs_without_locks_and_replays_one_atomic_credit() {
    let Some((db, customer, _tenants, wallet)) = world().await else {
        return;
    };
    let rail = rail(&db, customer, false, false);
    let first = db
        .credit_x402_deposit(
            &wallet,
            customer,
            &rail,
            b"fixture",
            None,
            date!(2026 - 11 - 29),
        )
        .await
        .unwrap();
    let replay = db
        .credit_x402_deposit(
            &wallet,
            customer,
            &rail,
            b"fixture",
            None,
            date!(2026 - 11 - 29),
        )
        .await
        .unwrap();
    assert_eq!(rail.calls.load(Ordering::SeqCst), 1);
    assert_eq!(first.entry_id, replay.entry_id);
    assert!(!replay.is_new);
    assert_eq!(wallet.available().await.unwrap(), 100);
    db.stop_accounting().await.unwrap();
}

#[tokio::test]
async fn unknown_or_abandoned_external_dispatch_never_reexecutes_transfer() {
    let Some((db, customer, _tenants, wallet)) = world().await else {
        return;
    };
    for hang in [false, true] {
        let rail = rail(&db, customer, true, hang);
        if hang {
            assert!(
                tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    db.credit_x402_deposit(
                        &wallet,
                        customer,
                        &rail,
                        b"fixture",
                        None,
                        date!(2026 - 11 - 29)
                    )
                )
                .await
                .is_err()
            );
        } else {
            assert!(
                db.credit_x402_deposit(
                    &wallet,
                    customer,
                    &rail,
                    b"fixture",
                    None,
                    date!(2026 - 11 - 29)
                )
                .await
                .is_err()
            );
        }
        assert!(
            db.credit_x402_deposit(
                &wallet,
                customer,
                &rail,
                b"fixture",
                None,
                date!(2026 - 11 - 29)
            )
            .await
            .is_err()
        );
        assert_eq!(rail.calls.load(Ordering::SeqCst), 1);
    }
    assert_eq!(wallet.available().await.unwrap(), 0);
    let report = db
        .recover_x402_credits(&Tenants::for_database(&db), date!(2026 - 11 - 29))
        .await
        .unwrap();
    assert_eq!(report.recovered, 0);
    db.stop_accounting().await.unwrap();
}

#[tokio::test]
async fn confirmed_payment_recovers_after_atomic_credit_failure_without_resending() {
    let Some((db, customer, tenants, wallet)) = world().await else {
        return;
    };
    let name = format!("fixture_credit_{}", customer.simple());
    sqlx::query(sqlx::AssertSqlSafe(format!("ALTER TABLE oxsum.deposits ADD CONSTRAINT {name} CHECK(organization_id <> '{customer}'::uuid OR status <> 'credited') NOT VALID")))
        .execute(db.pool()).await.unwrap();
    let rail = rail(&db, customer, false, false);
    assert!(
        db.credit_x402_deposit(
            &wallet,
            customer,
            &rail,
            b"fixture",
            None,
            date!(2026 - 11 - 29)
        )
        .await
        .is_err()
    );
    assert_eq!(wallet.available().await.unwrap(), 0);
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "ALTER TABLE oxsum.deposits DROP CONSTRAINT {name}"
    )))
    .execute(db.pool())
    .await
    .unwrap();
    let report = db
        .recover_x402_credits(&tenants, date!(2026 - 11 - 29))
        .await
        .unwrap();
    assert!(report.recovered >= 1);
    assert_eq!(wallet.available().await.unwrap(), 100);
    assert_eq!(rail.calls.load(Ordering::SeqCst), 1);
    db.stop_accounting().await.unwrap();
}

#[tokio::test]
async fn monthly_checkpoints_cover_complete_history_usage_and_trusted_continuation() {
    use super::{Accounting, AccountingScope};
    use crate::financial_evidence;
    use oxsum_verify::accounting::EvidenceEvent;
    let Some((db, customer, _tenants, wallet)) = world().await else {
        return;
    };
    wallet
        .top_up("september-funding", 100, date!(2026 - 09 - 01))
        .await
        .unwrap();
    wallet
        .hold("september-call", "", 20, date!(2026 - 09 - 01))
        .await
        .unwrap();
    let charge = wallet
        .settle("september-call", "", 15, date!(2026 - 09 - 01))
        .await
        .unwrap();
    // Exercise a checkpoint larger than the bounded evidence description. These
    // are explicitly fixture attributions; the seal attests them, not their truth.
    let mut usage = doubleentry::merkle::MerkleLog::new();
    usage.append(charge.content_hash);
    let leaf = oxsum_verify::usage_day_leaf("2026-09-01", 1, &usage.head().root);
    for index in 0..80 {
        sqlx::query("INSERT INTO oxsum.usage_day_log(tenant_id,end_user,day,entry_count,rows_root,leaf_hash) VALUES($1,$2,$3,1,$4,$5)")
            .bind(wallet.tenant_id()).bind(format!("fixture-{index:03}")).bind(date!(2026-09-01))
            .bind(usage.head().root.as_bytes().as_slice()).bind(leaf.as_bytes().as_slice())
            .execute(db.pool()).await.unwrap();
    }
    // A later-dated record is in the covered prefix and its balances, but not
    // the earlier period's event count. This is not a date-contiguous log.
    wallet
        .top_up("october-funding", 7, date!(2026 - 10 - 01))
        .await
        .unwrap();
    let september = wallet.close_month(date!(2026 - 09 - 01)).await.unwrap();
    assert_eq!(september.entry_count, 3);
    assert_eq!(september.tree_head.size, 4);
    assert_eq!(september.usage_days.len(), 80);
    assert!(serde_json::to_vec(&september).unwrap().len() > 16_384);
    assert!(september.marker_description().unwrap().len() < 1024);
    assert_eq!(september.checkpoint[0].settled, 92);
    assert_eq!(
        wallet
            .close_month(date!(2026 - 09 - 01))
            .await
            .unwrap()
            .seal_hash,
        september.seal_hash
    );
    assert!(
        wallet
            .top_up("late-funding", 1, date!(2026 - 09 - 30))
            .await
            .is_err()
    );
    assert!(
        !wallet
            .top_up("september-funding", 100, date!(2026 - 09 - 01))
            .await
            .unwrap()
            .is_new
    );
    wallet
        .top_up("second-october-funding", 8, date!(2026 - 10 - 02))
        .await
        .unwrap();
    let october = wallet.close_month(date!(2026 - 10 - 01)).await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let scope = AccountingScope::for_tenant_in(op.connection(), wallet.tenant_id())
        .await
        .unwrap();
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT event_id FROM oxsum.financial_evidence_records WHERE customer_id=$1 ORDER BY position")
        .bind(customer).fetch_all(op.connection()).await.unwrap();
    let mut events: Vec<EvidenceEvent> = Vec::new();
    for id in ids {
        events.push(
            Accounting::event_in(op.connection(), scope, id)
                .await
                .unwrap()
                .unwrap(),
        );
    }
    september.verify_complete_history(&events[..4]).unwrap();
    october
        .verify_complete_history(&events[..october.tree_head.size as usize])
        .unwrap();
    assert!(september.verify_complete_history(&events[..3]).is_err());
    let mut swapped = events[..4].to_vec();
    swapped.swap(0, 1);
    assert!(september.verify_complete_history(&swapped).is_err());
    let mut tampered = september.clone();
    tampered.usage_days[0].entry_count += 1;
    assert!(tampered.verify().is_err());
    let mut suffix = Vec::new();
    for position in september.tree_head.size..october.tree_head.size {
        let proof = financial_evidence::inclusion_on(
            op.connection(),
            scope,
            position,
            october.tree_head.size,
        )
        .await
        .unwrap();
        suffix.push((events[position as usize].clone(), proof));
    }
    october
        .verify_balances_from_checkpoint(&september, &suffix)
        .unwrap();
    assert!(
        october
            .verify_balances_from_checkpoint(&september, &suffix[1..])
            .is_err()
    );
    let head = financial_evidence::head_on(op.connection(), scope)
        .await
        .unwrap();
    let marker_proof = financial_evidence::inclusion_on(
        op.connection(),
        scope,
        september.tree_head.size,
        head.size,
    )
    .await
    .unwrap();
    let consistency = financial_evidence::consistency_on(
        op.connection(),
        scope,
        september.tree_head.size,
        head.size,
    )
    .await
    .unwrap();
    september
        .verify_marker(&events[4], &marker_proof, Some(&consistency), &head)
        .unwrap();
    let charge_proof =
        financial_evidence::inclusion_on(op.connection(), scope, 2, september.tree_head.size)
            .await
            .unwrap();
    september.usage_days[0]
        .verify_rows(
            &[(events[2].clone(), charge_proof)],
            &september.tree_head,
            &september.ledger,
        )
        .unwrap();
    assert!(
        september.usage_days[0]
            .verify_rows(&[], &september.tree_head, &september.ledger)
            .is_err()
    );
    drop(op);
    db.stop_accounting().await.unwrap();
}

#[tokio::test]
async fn independent_facades_queue_hot_customer_before_checkout() {
    let Ok(url) = std::env::var("OXSUM_CALA_ADAPTER_TEST_DATABASE_URL") else {
        return;
    };
    let db = Db::connect(&url, 4).await.unwrap();
    db.migrate().await.unwrap();
    db.start_accounting().await.unwrap();
    let mut wallets = Vec::new();
    for _ in 0..2 {
        let customer = Uuid::new_v4();
        let tenant = customer.simple().to_string();
        sqlx::query("INSERT INTO oxsum.organizations(organization_id,name,tenant_id,kind) VALUES($1,'Queue fixture',$2,'personal')")
            .bind(customer).bind(&tenant).execute(db.pool()).await.unwrap();
        wallets.push(Arc::new(
            Wallet::open(db.pool().clone(), &tenant).await.unwrap(),
        ));
    }
    let mut facades = Vec::new();
    for _ in 0..8 {
        facades.push(Arc::new(
            Wallet::open_existing(db.pool().clone(), wallets[0].tenant_id())
                .await
                .unwrap(),
        ));
    }
    let mut blocker = wallets[0].begin_financial().await.unwrap();
    wallets[0].lock_append_in(&mut blocker).await.unwrap();
    let barrier = Arc::new(tokio::sync::Barrier::new(33));
    let mut waiters = tokio::task::JoinSet::new();
    for index in 0..32 {
        let wallet = facades[index % facades.len()].clone();
        let barrier = barrier.clone();
        waiters.spawn(async move {
            barrier.wait().await;
            wallet
                .top_up(&format!("queued-{index}"), 1, date!(2026 - 11 - 29))
                .await
        });
    }
    barrier.wait().await;
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        wallets[1].top_up("quiet", 7, date!(2026 - 11 - 29)),
    )
    .await
    .expect("quiet customer must retain the remaining caller connection")
    .unwrap();
    assert!(waiters.try_join_next().is_none());
    blocker.rollback().await.unwrap();
    while let Some(result) = waiters.join_next().await {
        assert!(result.unwrap().unwrap().is_new);
    }
    assert_eq!(wallets[0].available().await.unwrap(), 32);
    assert_eq!(wallets[0].log_size().await.unwrap(), 32);
    assert_eq!(wallets[1].available().await.unwrap(), 7);
    db.stop_accounting().await.unwrap();
}

#[tokio::test]
async fn repeated_migration_shutdown_and_reopen_release_all_runtime_connections() {
    let Ok(url) = std::env::var("OXSUM_CALA_ADAPTER_TEST_DATABASE_URL") else {
        return;
    };
    let observer = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    let label = format!("cala-lifecycle-{}", Uuid::new_v4().simple());
    for _ in 0..3 {
        let options: sqlx::postgres::PgConnectOptions = url.parse().unwrap();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(3)
            .connect_with(options.application_name(&label))
            .await
            .unwrap();
        let db = Db::from_pool(pool.clone());
        db.migrate().await.unwrap();
        db.migrate().await.unwrap();
        db.start_accounting().await.unwrap();
        sqlx::query("SELECT 1").execute(&pool).await.unwrap();
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE application_name=$1")
                .bind(&label)
                .fetch_one(&observer)
                .await
                .unwrap();
        assert!(
            count <= 7,
            "three application plus four fixed job connections: {count}"
        );
        db.stop_accounting().await.unwrap();
        drop(db);
        tokio::time::timeout(std::time::Duration::from_secs(5), pool.close())
            .await
            .expect("runtime listeners must release their pool on last owner drop");
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let count: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM pg_stat_activity WHERE application_name=$1",
                )
                .bind(&label)
                .fetch_one(&observer)
                .await
                .unwrap();
                if count == 0 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the internal job pool must also stop");
    }
    observer.close().await;
}
