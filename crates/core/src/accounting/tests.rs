//! Real PostgreSQL dependency and atomic-operation contract tests.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cala_ledger::account::NewAccount;
use cala_ledger::es_entity::AtomicOperation;
use cala_ledger::es_entity::operation::hooks::{CommitHook, HookOperation, PreCommitRet};
use cala_ledger::job::{JobSvcConfig, Jobs};
use cala_ledger::journal::NewJournal;
use cala_ledger::tx_template::{
    NewParamDefinition, NewTxTemplate, NewTxTemplateEntry, NewTxTemplateTransaction, ParamDataType,
    Params,
};
use cala_ledger::{CalaLedger, CalaLedgerConfig, DebitOrCredit};
use sqlx::PgPool;
use uuid::Uuid;

use super::{FinancialOp, UNIT, from_decimal, to_decimal};

#[derive(Debug)]
struct Probe {
    id: Uuid,
    fail: bool,
    committed: Arc<AtomicUsize>,
}
impl CommitHook for Probe {
    async fn pre_commit(
        self,
        mut op: HookOperation<'_>,
    ) -> Result<PreCommitRet<'_, Self>, sqlx::Error> {
        sqlx::query("INSERT INTO public.oxsum_cala_hook_probe(id) VALUES ($1)")
            .bind(self.id)
            .execute(op.as_executor())
            .await?;
        if self.fail {
            return Err(sqlx::Error::Protocol("injected hook failure".into()));
        }
        PreCommitRet::ok(self, op)
    }
    fn post_commit(self) {
        self.committed.fetch_add(1, Ordering::SeqCst);
    }
}

async fn post(ledger: &CalaLedger, op: &mut impl AtomicOperation, code: &str, amount: i64) -> Uuid {
    let id = Uuid::new_v4();
    let mut params = Params::new();
    params.insert("units", to_decimal(amount));
    ledger
        .post_transaction_in_op(op, id.into(), code, params)
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn explicit_rollback_releases_locks_and_discards_work() {
    let Some(url) = oxsum_testkit::suite_db_url("cala_rollback") else {
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    sqlx::query("CREATE TABLE public.oxsum_cala_hook_probe(id uuid PRIMARY KEY)")
        .execute(&pool)
        .await
        .unwrap();
    let mut observer = pool.acquire().await.unwrap();
    let mut op = FinancialOp::begin(&pool).await.unwrap();
    let key = 7_413_932_i64;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(key)
        .execute(op.connection())
        .await
        .unwrap();
    sqlx::query("INSERT INTO public.oxsum_cala_hook_probe(id) VALUES ($1)")
        .bind(Uuid::new_v4())
        .execute(op.connection())
        .await
        .unwrap();
    let committed = Arc::new(AtomicUsize::new(0));
    op.engine_op()
        .add_commit_hook(Probe {
            id: Uuid::new_v4(),
            fail: false,
            committed: committed.clone(),
        })
        .unwrap();
    op.rollback().await.unwrap();

    let released: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
        .bind(key)
        .fetch_one(&mut *observer)
        .await
        .unwrap();
    assert!(
        released,
        "rollback must finish before returning to its caller"
    );
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM public.oxsum_cala_hook_probe")
        .fetch_one(&mut *observer)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    assert_eq!(committed.load(Ordering::SeqCst), 0);

    let mut next = FinancialOp::begin(&pool).await.unwrap();
    next.engine_op()
        .add_commit_hook(Probe {
            id: Uuid::new_v4(),
            fail: false,
            committed: committed.clone(),
        })
        .unwrap();
    next.commit().await.unwrap();
    assert_eq!(committed.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn explicit_rollback_reports_a_lost_connection() {
    let Some(url) = oxsum_testkit::suite_db_url("cala_rollback_disconnect") else {
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let mut observer = pool.acquire().await.unwrap();
    let mut op = FinancialOp::begin(&pool).await.unwrap();
    let backend: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(op.connection())
        .await
        .unwrap();
    let terminated: bool = sqlx::query_scalar("SELECT pg_terminate_backend($1, 5000)")
        .bind(backend)
        .fetch_one(&mut *observer)
        .await
        .unwrap();
    assert!(terminated);
    assert!(op.rollback().await.is_err());
}

#[tokio::test]
async fn postgres_custom_unit_and_hook_savepoint_atomicity() {
    // This test deliberately retains its candidate database. Never point it at
    // a legacy deployment or another session's experimental database.
    let Ok(url) = std::env::var("OXSUM_CALA_TEST_DATABASE_URL") else {
        eprintln!("OXSUM_CALA_TEST_DATABASE_URL absent: PostgreSQL Cala test not executed");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(database.starts_with("oxsum_cala_integration_"));
    crate::Db::connect(&url, 2)
        .await
        .unwrap()
        .migrate()
        .await
        .unwrap();
    let mut jobs = Jobs::init(JobSvcConfig::builder().pool(pool.clone()).build().unwrap())
        .await
        .unwrap();
    let ledger = CalaLedger::init(
        CalaLedgerConfig::builder()
            .pool(pool.clone())
            .exec_migrations(true)
            .build()
            .unwrap(),
        &mut jobs,
    )
    .await
    .unwrap();
    sqlx::query("CREATE TABLE IF NOT EXISTS public.oxsum_cala_hook_probe(id uuid PRIMARY KEY)")
        .execute(&pool)
        .await
        .unwrap();
    let journal = Uuid::new_v4();
    let cash = Uuid::new_v4();
    let wallet = Uuid::new_v4();
    let code = format!("oxsum-unit-test-{journal}-v1");
    let mut op = FinancialOp::begin(&pool).await.unwrap();
    ledger
        .journals()
        .create_in_op(
            op.engine_op(),
            NewJournal::builder()
                .id(journal)
                .name("Cala unit contract")
                .build(),
        )
        .await
        .unwrap();
    for (id, normal) in [
        (cash, DebitOrCredit::Debit),
        (wallet, DebitOrCredit::Credit),
    ] {
        ledger
            .accounts()
            .create_in_op(
                op.engine_op(),
                NewAccount::builder()
                    .id(id)
                    .name(id.to_string())
                    .code(id.to_string())
                    .normal_balance_type(normal)
                    .build(),
            )
            .await
            .unwrap();
    }
    let entries = [(cash, "DEBIT"), (wallet, "CREDIT")]
        .into_iter()
        .map(|(id, direction)| {
            NewTxTemplateEntry::builder()
                .entry_type("'FUND'")
                .account_id(format!("uuid('{id}')"))
                .layer("SETTLED")
                .direction(direction)
                .units("params.units")
                .currency("'OXSUM_CREDIT_MINOR'")
                .build()
                .unwrap()
        })
        .collect::<Vec<_>>();
    ledger
        .tx_templates()
        .create_in_op(
            op.engine_op(),
            NewTxTemplate::builder()
                .id(Uuid::new_v4())
                .code(code.clone())
                .params(vec![
                    NewParamDefinition::builder()
                        .name("units")
                        .r#type(ParamDataType::Decimal)
                        .build()
                        .unwrap(),
                ])
                .transaction(
                    NewTxTemplateTransaction::builder()
                        .effective("date()")
                        .journal_id(format!("uuid('{journal}')"))
                        .build()
                        .unwrap(),
                )
                .entries(entries)
                .build(),
        )
        .await
        .unwrap();
    op.commit().await.unwrap();
    let committed = Arc::new(AtomicUsize::new(0));
    let keep_hook = Uuid::new_v4();
    let drop_hook = Uuid::new_v4();
    let mut op = FinancialOp::begin(&pool).await.unwrap();
    let keep_tx = post(&ledger, op.engine_op(), &code, 100).await;
    let mut sp = op.begin_savepoint().await.unwrap();
    let drop_tx = post(&ledger, &mut sp, &code, 200).await;
    sp.add_commit_hook(Probe {
        id: drop_hook,
        fail: false,
        committed: committed.clone(),
    })
    .unwrap();
    sp.rollback().await.unwrap();
    let mut sp = op.begin_savepoint().await.unwrap();
    sp.add_commit_hook(Probe {
        id: keep_hook,
        fail: false,
        committed: committed.clone(),
    })
    .unwrap();
    sp.release().await.unwrap();
    assert_eq!(committed.load(Ordering::SeqCst), 0);
    op.commit().await.unwrap();
    assert_eq!(committed.load(Ordering::SeqCst), 1);
    let balance = ledger
        .balances()
        .find(journal.into(), wallet, UNIT)
        .await
        .unwrap();
    assert_eq!(from_decimal(balance.settled()).unwrap(), 100);
    assert!(
        ledger
            .transactions()
            .find_by_id(drop_tx.into())
            .await
            .is_err()
    );
    let actual = ledger
        .entries()
        .list_for_transaction_id(keep_tx.into())
        .await
        .unwrap();
    assert_eq!(actual.len(), 2);
    for entry in actual {
        assert_eq!(entry.values().currency, UNIT);
        assert_eq!(from_decimal(entry.values().units).unwrap(), 100);
        let json = serde_json::to_string(entry.values()).unwrap();
        assert!(json.contains("OXSUM_CREDIT_MINOR"));
    }
    let mut op = FinancialOp::begin(&pool).await.unwrap();
    let fail_tx = post(&ledger, op.engine_op(), &code, 300).await;
    op.engine_op()
        .add_commit_hook(Probe {
            id: Uuid::new_v4(),
            fail: true,
            committed: committed.clone(),
        })
        .unwrap();
    assert!(op.commit().await.is_err());
    assert!(
        ledger
            .transactions()
            .find_by_id(fail_tx.into())
            .await
            .is_err()
    );
    assert_eq!(
        from_decimal(
            ledger
                .balances()
                .find(journal.into(), wallet, UNIT)
                .await
                .unwrap()
                .settled()
        )
        .unwrap(),
        100
    );
    let dropped: i64 =
        sqlx::query_scalar("SELECT count(*) FROM public.oxsum_cala_hook_probe WHERE id=$1")
            .bind(drop_hook)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(dropped, 0);
    let events: i64 = sqlx::query_scalar("SELECT count(*) FROM public.cala_entry_events WHERE event::text LIKE '%OXSUM_CREDIT_MINOR%'").fetch_one(&pool).await.unwrap();
    assert!(events >= 2);
    for transaction in [drop_tx, fail_tx] {
        let escaped: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM public.cala_persistent_outbox_events WHERE payload::text LIKE $1",
        )
        .bind(format!("%{transaction}%"))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(escaped, 0, "rolled back posting escaped into the outbox");
    }
    let published: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM public.cala_persistent_outbox_events WHERE payload::text LIKE $1",
    )
    .bind(format!("%{keep_tx}%"))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        published > 0,
        "committed posting is missing from the outbox"
    );
}

#[tokio::test]
async fn shared_scope_constraints_and_rollback_safe_evidence() {
    use super::AccountingScope;
    use crate::financial_evidence;
    use doubleentry::Hash;
    use oxsum_verify::accounting::{Context, EventKind, Payload, PayloadSchema, Record, Source};
    let Ok(url) = std::env::var("OXSUM_CALA_TEST_DATABASE_URL") else {
        return;
    };
    let db = crate::Db::connect(&url, 3).await.unwrap();
    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert!(database.starts_with("oxsum_cala_integration_"));
    db.migrate().await.unwrap();
    let business: Uuid =
        sqlx::query_scalar("SELECT business_id FROM oxsum.businesses WHERE singleton")
            .fetch_one(db.pool())
            .await
            .unwrap();
    let deployment = Uuid::new_v4();
    let journal = Uuid::new_v4();
    sqlx::query("INSERT INTO oxsum.accounting_runtime (business_id,deployment_id,generation,journal_id,engine_version,layout_version,binary_generation,unit,readiness) VALUES ($1,$2,1,$3,'cala/0.37.0',1,1,'OXSUM_CREDIT_MINOR','ready') ON CONFLICT (business_id) DO NOTHING")
        .bind(business).bind(deployment).bind(journal).execute(db.pool()).await.unwrap();
    let customers = [Uuid::new_v4(), Uuid::new_v4()];
    for customer in customers {
        sqlx::query("INSERT INTO oxsum.organizations (organization_id,name,tenant_id,kind) VALUES ($1,'Evidence fixture',$2,'personal')")
            .bind(customer).bind(customer.simple().to_string()).execute(db.pool()).await.unwrap();
    }
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let scope = AccountingScope::resolve_in(op.connection(), business, customers[0])
        .await
        .unwrap();
    let foreign = AccountingScope::resolve_in(op.connection(), business, customers[1])
        .await
        .unwrap();
    financial_evidence::ensure_stream_in(&mut op, scope)
        .await
        .unwrap();
    op.commit().await.unwrap();
    let record = |position| {
        Record::new(
            Context::new(
                scope.deployment,
                business,
                scope.customer,
                1,
                Uuid::new_v4(),
                position,
                EventKind::ZeroClosure,
                20_786,
                1,
            ),
            Source::new(
                "operation".into(),
                Uuid::new_v4(),
                "close".into(),
                0,
                Hash::from_bytes([1; 32]),
            ),
            Payload::new(PayloadSchema::Settlement, 15, Hash::from_bytes([2; 32])),
            vec![],
            vec![],
        )
    };
    let first = record(0);
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    financial_evidence::append_in(&mut op, scope, &first)
        .await
        .unwrap();
    // Dropping the coordinator rolls back both the position and its nodes.
    drop(op);
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    assert_eq!(
        financial_evidence::head_in(&mut op, scope)
            .await
            .unwrap()
            .size,
        0
    );
    let head = financial_evidence::append_in(&mut op, scope, &first)
        .await
        .unwrap();
    assert_eq!(head.size, 1);
    op.commit().await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let proof = financial_evidence::inclusion_in(&mut op, scope, 0, 1)
        .await
        .unwrap();
    assert!(
        oxsum_verify::accounting::verify_record(
            &first,
            &first.origin(),
            scope.customer,
            first.content_hash().unwrap(),
            &proof,
            &head
        )
        .is_ok()
    );
    assert_eq!(
        financial_evidence::append_in(&mut op, scope, &first)
            .await
            .unwrap(),
        head
    );
    let mut conflict = first.clone();
    conflict.source.fingerprint = Hash::from_bytes([3; 32]);
    assert!(
        financial_evidence::append_in(&mut op, scope, &conflict)
            .await
            .is_err()
    );
    assert!(op.lock_customer(foreign).await.is_err());
    drop(op);
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    assert!(
        financial_evidence::append_in(&mut op, foreign, &first)
            .await
            .is_err()
    );
    drop(op);
    // A source belonging to the first customer cannot be linked to the second.
    let effect = scope.effect_id("payment", Uuid::new_v4(), "fund", 0);
    let account = Uuid::new_v4();
    sqlx::query("INSERT INTO oxsum.accounting_accounts (business_id,customer_id,purpose,unit,account_id,journal_id,owner_kind,normal_balance) VALUES ($1,$2,'Liabilities:Wallet','OXSUM_CREDIT_MINOR',$3,$4,'customer','credit')")
        .bind(business).bind(scope.customer).bind(account).bind(scope.journal).execute(db.pool()).await.unwrap();
    assert!(
        sqlx::query("UPDATE oxsum.accounting_accounts SET customer_id=$2 WHERE account_id=$1")
            .bind(account)
            .bind(foreign.customer)
            .execute(db.pool())
            .await
            .is_err()
    );
    assert!(sqlx::query("INSERT INTO oxsum.accounting_effect_entries (business_id,customer_id,effect_id,entry_id,ordinal,account_id) VALUES ($1,$2,$3,$4,1,$5)")
        .bind(business).bind(foreign.customer).bind(effect).bind(Uuid::new_v4()).bind(account).execute(db.pool()).await.is_err());

    assert!(sqlx::query("INSERT INTO oxsum.accounting_accounts (business_id,customer_id,purpose,unit,account_id,journal_id,owner_kind,normal_balance) VALUES ($1,$2,'Income:Discounts','OXSUM_CREDIT_MINOR',$3,$4,'customer','debit')")
        .bind(business).bind(scope.customer).bind(Uuid::new_v4()).bind(scope.journal).execute(db.pool()).await.is_err());
    assert!(
        sqlx::query("UPDATE oxsum.financial_evidence_streams SET size=0 WHERE customer_id=$1")
            .bind(scope.customer)
            .execute(db.pool())
            .await
            .is_err()
    );
    assert!(
        sqlx::query("DELETE FROM oxsum.financial_evidence_records WHERE event_id=$1")
            .bind(first.context.event_id)
            .execute(db.pool())
            .await
            .is_err()
    );

    let on = time::Date::from_julian_day(2_440_588 + first.context.booking_day).unwrap();
    let mut marker = record(1);
    marker.context.event_kind = EventKind::PeriodSeal;
    marker.payload = Payload::new(PayloadSchema::PeriodSeal, 1, Hash::from_bytes([4; 32]));
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let sealed_head = financial_evidence::append_in(&mut op, scope, &marker)
        .await
        .unwrap();
    sqlx::query("INSERT INTO oxsum.financial_period_seals (business_id,customer_id,stream_id,starts_on,ends_on,prefix_size,prefix_root,checkpoint,event_id) SELECT $1,$2,stream_id,$3,$3,1,$4,$5,$6 FROM oxsum.financial_evidence_streams WHERE customer_id=$2")
        .bind(business).bind(scope.customer).bind(on).bind(head.root.as_bytes().as_slice())
        .bind(b"schema constraint fixture".as_slice()).bind(marker.context.event_id)
        .execute(op.connection()).await.unwrap();
    op.commit().await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    assert!(
        financial_evidence::append_in(&mut op, scope, &record(2))
            .await
            .is_err()
    );
    // An exact replay remains valid even after its booking date is sealed.
    assert_eq!(
        financial_evidence::append_in(&mut op, scope, &first)
            .await
            .unwrap(),
        sealed_head
    );
    drop(op);
    let mut later_marker = record(2);
    later_marker.context.booking_day += 1;
    later_marker.context.event_kind = EventKind::PeriodSeal;
    later_marker.payload = marker.payload.clone();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    financial_evidence::append_in(&mut op, scope, &later_marker)
        .await
        .unwrap();
    assert!(sqlx::query("INSERT INTO oxsum.financial_period_seals (business_id,customer_id,stream_id,starts_on,ends_on,prefix_size,prefix_root,checkpoint,event_id) SELECT $1,$2,stream_id,$3,$3,2,$4,$5,$6 FROM oxsum.financial_evidence_streams WHERE customer_id=$2")
        .bind(business).bind(scope.customer).bind(on).bind(sealed_head.root.as_bytes().as_slice())
        .bind(b"overlap fixture".as_slice()).bind(later_marker.context.event_id)
        .execute(op.connection()).await.is_err());
    drop(op);
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    assert_eq!(
        financial_evidence::head_in(&mut op, scope).await.unwrap(),
        sealed_head
    );
}
