//! Production adapter contracts on a retained fresh candidate database.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use doubleentry::Hash;
use oxsum_verify::accounting::{BusinessFacts, Purpose, Source};
use time::macros::date;
use uuid::Uuid;

use super::reservations::Pools;
use super::templates::Action;
use super::{Accounting, AccountingScope, FinancialOp};

fn source(id: Uuid, action: &str, value: u8) -> Source {
    Source::new(
        "adapter-test".into(),
        id,
        action.into(),
        0,
        Hash::from_bytes([value; 32]),
    )
}
fn payload(value: u8) -> BusinessFacts {
    BusinessFacts::new(format!("fixture-{value}"), format!("fixture facts {value}"))
}

#[tokio::test]
async fn adapter_funds_reserves_and_closes_actual_effects_atomically() {
    let Ok(url) = std::env::var("OXSUM_CALA_ADAPTER_TEST_DATABASE_URL") else {
        eprintln!(
            "OXSUM_CALA_ADAPTER_TEST_DATABASE_URL absent: adapter database test not executed"
        );
        return;
    };
    let db = crate::Db::connect(&url, 6).await.unwrap();
    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert!(database.starts_with("oxsum_cala_integration_"));
    db.migrate().await.unwrap();
    let (accounting, _jobs) = Accounting::initialize(db.pool()).await.unwrap();
    let business: Uuid =
        sqlx::query_scalar("SELECT business_id FROM oxsum.businesses WHERE singleton")
            .fetch_one(db.pool())
            .await
            .unwrap();
    let customer = Uuid::new_v4();
    sqlx::query("INSERT INTO oxsum.organizations (organization_id,name,tenant_id,kind) VALUES ($1,'Adapter fixture',$2,'personal')").bind(customer).bind(customer.simple().to_string()).execute(db.pool()).await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let scope = AccountingScope::resolve_in(op.connection(), business, customer)
        .await
        .unwrap();
    accounting.provision_in(&mut op, scope).await.unwrap();
    op.commit().await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let fund = source(Uuid::new_v4(), "fund", 1);
    let amounts = BTreeMap::from([("wallet".into(), 100), ("credit".into(), 0)]);
    let receipt = accounting
        .post_in(
            &mut op,
            scope,
            &fund,
            Action::Fund,
            &amounts,
            date!(2026 - 11 - 29),
            &payload(1),
            vec![],
        )
        .await
        .unwrap();
    assert!(receipt.is_new);
    assert_eq!(receipt.record.transactions[0].entries.len(), 2);
    op.commit().await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let replay = accounting
        .post_in(
            &mut op,
            scope,
            &fund,
            Action::Fund,
            &amounts,
            date!(2026 - 11 - 29),
            &payload(1),
            vec![],
        )
        .await
        .unwrap();
    assert!(!replay.is_new);
    assert_eq!(receipt.record, replay.record);
    op.commit().await.unwrap();
    let request = Uuid::new_v4();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let split = accounting.split_in(&mut op, scope, 80).await.unwrap();
    assert_eq!(
        split,
        Pools {
            wallet: 80,
            ..Default::default()
        }
    );
    let hold = accounting
        .reserve_in(
            &mut op,
            scope,
            &source(request, "reserve", 2),
            split,
            date!(2026 - 11 - 29),
            &payload(2),
            vec![],
        )
        .await
        .unwrap();
    assert_eq!(hold.record.context.position, 1);
    op.commit().await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let state = accounting
        .balance_in(op.connection(), scope, Purpose::Wallet)
        .await
        .unwrap();
    assert_eq!(
        (state.settled, state.reserved, state.available),
        (100, 80, 20)
    );
    assert!(accounting.split_in(&mut op, scope, 80).await.is_err());
    assert!(
        accounting
            .settle_in(
                &mut op,
                scope,
                &source(Uuid::new_v4(), "settle", 3),
                30,
                date!(2026 - 11 - 29),
                &payload(3),
                vec![]
            )
            .await
            .is_err()
    );
    assert!(
        accounting
            .settle_in(
                &mut op,
                scope,
                &source(request, "settle", 3),
                81,
                date!(2026 - 11 - 29),
                &payload(3),
                vec![]
            )
            .await
            .is_err()
    );
    drop(op);
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let close = accounting
        .settle_in(
            &mut op,
            scope,
            &source(request, "settle", 3),
            30,
            date!(2026 - 11 - 29),
            &payload(3),
            vec![],
        )
        .await
        .unwrap();
    assert_eq!(close.record.context.position, 2);
    assert_eq!(close.record.transactions[0].entries.len(), 4);
    // Loss of the owning operation rolls all closure effects and evidence back.
    drop(op);
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let before = accounting
        .balance_in(op.connection(), scope, Purpose::Wallet)
        .await
        .unwrap();
    assert_eq!(before.reserved, 80);
    let close = accounting
        .settle_in(
            &mut op,
            scope,
            &source(request, "settle", 3),
            30,
            date!(2026 - 11 - 29),
            &payload(3),
            vec![],
        )
        .await
        .unwrap();
    op.commit().await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let state = accounting
        .balance_in(op.connection(), scope, Purpose::Wallet)
        .await
        .unwrap();
    assert_eq!(
        (state.settled, state.reserved, state.available),
        (70, 0, 70)
    );
    let head = crate::financial_evidence::head_in(&mut op, scope)
        .await
        .unwrap();
    let proof = crate::financial_evidence::inclusion_in(&mut op, scope, 2, 3)
        .await
        .unwrap();
    oxsum_verify::accounting::verify_record(
        &close.record,
        &close.record.origin(),
        customer,
        close.record.content_hash().unwrap(),
        &proof,
        &head,
    )
    .unwrap();
    assert!(
        !accounting
            .settle_in(
                &mut op,
                scope,
                &source(request, "settle", 3),
                30,
                date!(2026 - 11 - 29),
                &payload(3),
                vec![]
            )
            .await
            .unwrap()
            .is_new
    );
    assert!(
        accounting
            .settle_in(
                &mut op,
                scope,
                &source(request, "settle", 9),
                30,
                date!(2026 - 11 - 29),
                &payload(3),
                vec![]
            )
            .await
            .is_err()
    );
    drop(op);
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let oversized = BTreeMap::from([("minor".into(), 71)]);
    assert!(
        accounting
            .post_in(
                &mut op,
                scope,
                &source(Uuid::new_v4(), "reverse", 4),
                Action::DepositReversal,
                &oversized,
                date!(2026 - 11 - 29),
                &payload(4),
                vec![]
            )
            .await
            .is_err()
    );
    assert!(op.commit().await.is_err());
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    assert_eq!(
        accounting
            .balance_in(op.connection(), scope, Purpose::Wallet)
            .await
            .unwrap(),
        state
    );
    drop(op);
    // A restarted initializer verifies the stored immutable template bodies.
    Accounting::initialize(db.pool()).await.unwrap();
}

async fn fixture() -> Option<(crate::Db, Accounting, AccountingScope)> {
    let Ok(url) = std::env::var("OXSUM_CALA_ADAPTER_TEST_DATABASE_URL") else {
        eprintln!("OXSUM_CALA_ADAPTER_TEST_DATABASE_URL absent: database test not executed");
        return None;
    };
    let db = crate::Db::connect(&url, 6).await.unwrap();
    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert!(database.starts_with("oxsum_cala_integration_"));
    db.migrate().await.unwrap();
    let (accounting, _jobs) = Accounting::initialize(db.pool()).await.unwrap();
    let business: Uuid =
        sqlx::query_scalar("SELECT business_id FROM oxsum.businesses WHERE singleton")
            .fetch_one(db.pool())
            .await
            .unwrap();
    let customer = Uuid::new_v4();
    sqlx::query("INSERT INTO oxsum.organizations (organization_id,name,tenant_id,kind) VALUES ($1,'Adapter fixture',$2,'personal')")
        .bind(customer).bind(customer.simple().to_string()).execute(db.pool()).await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let scope = AccountingScope::resolve_in(op.connection(), business, customer)
        .await
        .unwrap();
    accounting.provision_in(&mut op, scope).await.unwrap();
    op.commit().await.unwrap();
    Some((db, accounting, scope))
}

async fn fund(db: &crate::Db, accounting: &Accounting, scope: AccountingScope, amount: i64) {
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    accounting
        .post_in(
            &mut op,
            scope,
            &source(Uuid::new_v4(), "fund", 1),
            Action::Fund,
            &BTreeMap::from([("wallet".into(), amount), ("credit".into(), 0)]),
            date!(2026 - 11 - 29),
            &payload(1),
            vec![],
        )
        .await
        .unwrap();
    op.commit().await.unwrap();
}

#[tokio::test]
async fn native_control_serializes_overspend_without_customer_guard() {
    let Some((db, accounting, scope)) = fixture().await else {
        return;
    };
    fund(&db, &accounting, scope, 100).await;
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let mut tasks = Vec::new();
    for _ in 0..2 {
        let pool = db.pool().clone();
        let ledger = accounting.ledger.clone();
        let barrier = barrier.clone();
        tasks.push(tokio::spawn(async move {
            let mut op = FinancialOp::begin(&pool).await.unwrap();
            let mut params = cala_ledger::tx_template::Params::new();
            params.insert("journal", scope.journal);
            params.insert("on", chrono::NaiveDate::from_ymd_opt(2026, 11, 29).unwrap());
            for definition in &super::chart::CHART {
                params.insert(
                    format!("account_{}", definition.purpose as u8),
                    Accounting::account(scope, definition.purpose),
                );
            }
            for (name, amount) in [("promo", 0), ("bonus", 0), ("wallet", 80), ("credit", 0)] {
                params.insert(name, super::to_decimal(amount));
            }
            barrier.wait().await;
            // Deliberately bypass the adapter guard only in this native-control test.
            let result = ledger
                .post_transaction_in_op(
                    op.engine_op(),
                    Uuid::new_v4().into(),
                    Action::Reserve.code(),
                    params,
                )
                .await;
            match result {
                Ok(_) => {
                    op.commit().await.unwrap();
                    true
                }
                Err(cala_ledger::es_entity::errlanes::Fail::Rejected(
                    cala_ledger::posting::PostingRejection::Apply(
                        cala_ledger::posting::ApplyPostingRejection::Velocity(
                            cala_ledger::velocity::error::EnforceVelocityRejection::LimitExceeded(
                                _,
                            ),
                        ),
                    ),
                )) => false,
                Err(error) => panic!("unexpected native rejection: {error}"),
            }
        }));
    }
    let mut accepted = 0;
    for task in tasks {
        accepted += i32::from(task.await.unwrap());
    }
    assert_eq!(accepted, 1);
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let balance = accounting
        .balance_in(op.connection(), scope, Purpose::Wallet)
        .await
        .unwrap();
    assert_eq!(
        (balance.settled, balance.reserved, balance.available),
        (100, 80, 20)
    );
}

#[tokio::test]
async fn source_bounds_zero_closure_and_foreign_scope_are_enforced() {
    let Some((db, accounting, scope)) = fixture().await else {
        return;
    };
    fund(&db, &accounting, scope, 100).await;
    let request = Uuid::new_v4();
    let reserve = source(request, "reserve", 2);
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    accounting
        .reserve_in(
            &mut op,
            scope,
            &reserve,
            Pools {
                wallet: 80,
                ..Default::default()
            },
            date!(2026 - 11 - 29),
            &payload(2),
            vec![],
        )
        .await
        .unwrap();
    op.commit().await.unwrap();
    // Reusing the source and fingerprint cannot rewrite the original pool split.
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    assert!(matches!(
        accounting
            .reserve_in(
                &mut op,
                scope,
                &reserve,
                Pools {
                    bonus: 80,
                    ..Default::default()
                },
                date!(2026 - 11 - 29),
                &payload(2),
                vec![]
            )
            .await,
        Err(crate::WalletError::Conflict(_))
    ));
    assert!(op.commit().await.is_err());
    let foreign_customer = Uuid::new_v4();
    sqlx::query("INSERT INTO oxsum.organizations (organization_id,name,tenant_id,kind) VALUES ($1,'Foreign fixture',$2,'personal')")
        .bind(foreign_customer).bind(foreign_customer.simple().to_string()).execute(db.pool()).await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let foreign = AccountingScope::resolve_in(op.connection(), scope.business, foreign_customer)
        .await
        .unwrap();
    accounting.provision_in(&mut op, foreign).await.unwrap();
    op.commit().await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    assert!(matches!(
        accounting
            .settle_in(
                &mut op,
                foreign,
                &source(request, "settle", 3),
                0,
                date!(2026 - 11 - 29),
                &payload(3),
                vec![]
            )
            .await,
        Err(crate::WalletError::HoldNotFound(_))
    ));
    assert!(op.commit().await.is_err());
    // Holding one customer cannot serialize another customer's committed funding.
    let mut blocked = FinancialOp::begin(db.pool()).await.unwrap();
    blocked.lock_customer(scope).await.unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        fund(&db, &accounting, foreign, 5),
    )
    .await
    .unwrap();
    drop(blocked);
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    accounting
        .settle_in(
            &mut op,
            scope,
            &source(request, "settle", 3),
            30,
            date!(2026 - 11 - 29),
            &payload(3),
            vec![],
        )
        .await
        .unwrap();
    op.commit().await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    assert!(matches!(
        accounting
            .settle_in(
                &mut op,
                scope,
                &source(request, "settle", 3),
                31,
                date!(2026 - 11 - 29),
                &payload(3),
                vec![]
            )
            .await,
        Err(crate::WalletError::Conflict(_))
    ));
    assert!(op.commit().await.is_err());
    let zero = Uuid::new_v4();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let reserve = accounting
        .reserve_in(
            &mut op,
            scope,
            &source(zero, "reserve", 4),
            Pools::default(),
            date!(2026 - 11 - 29),
            &payload(4),
            vec![],
        )
        .await
        .unwrap();
    let close = accounting
        .settle_in(
            &mut op,
            scope,
            &source(zero, "settle", 5),
            0,
            date!(2026 - 11 - 29),
            &payload(5),
            vec![],
        )
        .await
        .unwrap();
    assert!(reserve.record.transactions.is_empty());
    assert!(close.record.transactions.is_empty());
    op.commit().await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let engine_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM public.cala_transactions WHERE id=ANY($1)")
            .bind(
                [
                    reserve.record.context.event_id,
                    close.record.context.event_id,
                ]
                .as_slice(),
            )
            .fetch_one(op.connection())
            .await
            .unwrap();
    assert_eq!(engine_count, 0);
    assert_eq!(
        accounting
            .balance_in(op.connection(), scope, Purpose::Wallet)
            .await
            .unwrap()
            .available,
        70
    );
}

#[tokio::test]
async fn restart_checks_templates_controls_and_account_bindings() {
    let Some((db, accounting, scope)) = fixture().await else {
        return;
    };
    let mut jobs = cala_ledger::job::Jobs::init(
        cala_ledger::job::JobSvcConfig::builder()
            .pool(db.pool().clone())
            .exec_migrations(false)
            .build()
            .unwrap(),
    )
    .await
    .unwrap();
    Accounting::connect(db.pool(), &mut jobs).await.unwrap();
    // Corruption is transactional and rolled back; retained fixture history is unchanged.
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    sqlx::query("UPDATE public.cala_tx_template_events SET event=jsonb_set(event,'{values,entries,0,units}',to_jsonb('decimal(99)'::text)) WHERE id=$1")
        .bind(Action::Fund.id()).execute(op.connection()).await.unwrap();
    assert!(
        Accounting::validate_runtime_in(op.connection())
            .await
            .is_err()
    );
    drop(op);
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    sqlx::query("UPDATE public.cala_velocity_limit_events SET event=jsonb_set(event,'{values,limit,balance,0,amount}',to_jsonb('decimal(99)'::text)) WHERE id=$1")
        .bind(super::runtime::limit_id()).execute(op.connection()).await.unwrap();
    assert!(
        Accounting::validate_runtime_in(op.connection())
            .await
            .is_err()
    );
    drop(op);
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    sqlx::query("UPDATE public.cala_velocity_account_controls SET values=jsonb_set(values,'{velocity_limits}', '[]'::jsonb) WHERE account_id=$1")
        .bind(Accounting::account(scope,Purpose::Wallet)).execute(op.connection()).await.unwrap();
    assert!(accounting.provision_in(&mut op, scope).await.is_err());
}

#[tokio::test]
async fn business_facts_commit_with_effects_and_bad_binding_poisons() {
    use oxsum_verify::accounting::BusinessFacts;
    let Some((db, accounting, scope)) = fixture().await else {
        return;
    };
    let mut facts = BusinessFacts::new("fixture-funding".into(), "retained payment source".into());
    facts.actor = Some("operator".into());
    let src = source(Uuid::new_v4(), "fund", 8);
    let amounts = BTreeMap::from([("wallet".into(), 100), ("credit".into(), 0)]);
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let receipt = accounting
        .post_in(
            &mut op,
            scope,
            &src,
            Action::Fund,
            &amounts,
            date!(2026 - 11 - 29),
            &facts,
            vec![],
        )
        .await
        .unwrap();
    accounting
        .bind_facts_in(&mut op, scope, &receipt.record, &facts)
        .await
        .unwrap();
    drop(op);
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    assert!(
        accounting
            .replay_in(&mut op, scope, &src)
            .await
            .unwrap()
            .is_none()
    );
    let receipt = accounting
        .post_in(
            &mut op,
            scope,
            &src,
            Action::Fund,
            &amounts,
            date!(2026 - 11 - 29),
            &facts,
            vec![],
        )
        .await
        .unwrap();
    accounting
        .bind_facts_in(&mut op, scope, &receipt.record, &facts)
        .await
        .unwrap();
    op.commit().await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    assert_eq!(
        accounting
            .facts_in(&mut op, scope, &receipt.record)
            .await
            .unwrap(),
        facts
    );
    facts.description.push('!');
    assert!(
        accounting
            .bind_facts_in(&mut op, scope, &receipt.record, &facts)
            .await
            .is_err()
    );
    assert!(op.commit().await.is_err());
}

#[tokio::test]
async fn request_corrections_are_source_bounded_and_replay_before_remaining() {
    let Some((db, accounting, scope)) = fixture().await else {
        return;
    };
    fund(&db, &accounting, scope, 100).await;
    let request = Uuid::new_v4();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    accounting
        .reserve_in(
            &mut op,
            scope,
            &source(request, "reserve", 1),
            Pools {
                wallet: 80,
                ..Default::default()
            },
            date!(2026 - 11 - 29),
            &payload(2),
            vec![],
        )
        .await
        .unwrap();
    let description = format!(
        r#"{{"v":15,"request":"{request}","channel":"fixture","model":"fixture","servedModel":"fixture","priceVersion":1,"kind":"usage","usage":{{"inputTokens":30,"outputTokens":0}},"lines":[["input",30,1000000],["output",0,0]],"upstreamAttempts":1,"charged":30,"freeze":80}}"#
    );
    let facts = BusinessFacts::new("original-request".into(), description);
    let original = accounting
        .settle_in(
            &mut op,
            scope,
            &source(request, "settle", 2),
            30,
            date!(2026 - 11 - 29),
            &facts,
            vec![],
        )
        .await
        .unwrap()
        .record;
    op.commit().await.unwrap();
    let original_id = original.context.event_id;
    let original_hash = original.content_hash().unwrap();
    let correction = source(Uuid::new_v4(), "correct-request", 3);
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let receipt = accounting
        .correct_request_in(
            &mut op,
            scope,
            &correction,
            original_id,
            original_hash,
            20,
            date!(2026 - 11 - 29),
            &payload(3),
        )
        .await
        .unwrap();
    op.commit().await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let replay = accounting
        .correct_request_in(
            &mut op,
            scope,
            &correction,
            original_id,
            original_hash,
            20,
            date!(2026 - 11 - 29),
            &payload(3),
        )
        .await
        .unwrap();
    assert!(!replay.is_new);
    assert_eq!(replay.record, receipt.record);
    op.commit().await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    assert!(
        accounting
            .correct_request_in(
                &mut op,
                scope,
                &source(Uuid::new_v4(), "correct-request", 4),
                original_id,
                original_hash,
                11,
                date!(2026 - 11 - 29),
                &payload(4)
            )
            .await
            .is_err()
    );
    assert!(op.commit().await.is_err());
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    assert!(
        accounting
            .correct_request_in(
                &mut op,
                scope,
                &correction,
                original_id,
                original_hash,
                21,
                date!(2026 - 11 - 29),
                &payload(3)
            )
            .await
            .is_err()
    );
    assert!(op.commit().await.is_err());
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    assert_eq!(
        accounting
            .balance_in(op.connection(), scope, Purpose::Wallet)
            .await
            .unwrap()
            .settled,
        90
    );
    let reread = accounting
        .replay_in(&mut op, scope, &original.source)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reread.record, original);
}

#[tokio::test]
async fn actual_event_reader_and_historical_proofs_share_the_snapshot() {
    let Some((db, accounting, scope)) = fixture().await else {
        return;
    };
    let mut ids = Vec::new();
    for amount in [10, 20, 30, 40, 50, 60, 70] {
        let mut op = FinancialOp::begin(db.pool()).await.unwrap();
        let receipt = accounting
            .post_in(
                &mut op,
                scope,
                &source(Uuid::new_v4(), "fund", amount as u8),
                Action::Fund,
                &BTreeMap::from([("wallet".into(), amount), ("credit".into(), 0)]),
                date!(2026 - 11 - 29),
                &payload(amount as u8),
                vec![],
            )
            .await
            .unwrap();
        ids.push(receipt.record.context.event_id);
        op.commit().await.unwrap();
    }
    let mut connection = db.pool().acquire().await.unwrap();
    let current = crate::financial_evidence::head_on(&mut connection, scope)
        .await
        .unwrap();
    assert_eq!(current.size, 7);
    for size in 1..=7 {
        let head = crate::financial_evidence::head_at_on(&mut connection, scope, size)
            .await
            .unwrap();
        let consistency =
            crate::financial_evidence::consistency_on(&mut connection, scope, size, 7)
                .await
                .unwrap();
        assert!(consistency.verify(&head, &current));
        for position in 0..size {
            let event = Accounting::event_in(&mut connection, scope, ids[position as usize])
                .await
                .unwrap()
                .unwrap();
            let proof =
                crate::financial_evidence::inclusion_on(&mut connection, scope, position, size)
                    .await
                    .unwrap();
            oxsum_verify::accounting::verify_record(
                &event.record,
                &event.record.origin(),
                scope.customer,
                event.content_hash().unwrap(),
                &proof,
                &head,
            )
            .unwrap();
        }
    }
    assert!(
        crate::financial_evidence::head_at_on(&mut connection, scope, 8)
            .await
            .is_err()
    );
    let mut foreign = scope;
    foreign.customer = Uuid::new_v4();
    assert!(
        Accounting::event_in(&mut connection, foreign, ids[0])
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn wallet_facade_posts_real_entries_and_pure_proof() {
    let Some((db, accounting, scope)) = fixture().await else {
        return;
    };
    let wallet = crate::Wallet::open_with(
        accounting.clone(),
        &scope.customer.simple().to_string(),
        false,
    )
    .await
    .unwrap();
    let on = date!(2026 - 11 - 29);
    let funding = wallet.top_up("facade-fund", 100, on).await.unwrap();
    assert!(funding.is_new);
    assert_eq!(wallet.available().await.unwrap(), 100);
    let held = wallet
        .hold("facade-hold", "facade admission", 70, on)
        .await
        .unwrap();
    assert_eq!(wallet.available().await.unwrap(), 30);
    let settled = wallet
        .settle("facade-hold", "facade usage", 40, on)
        .await
        .unwrap();
    assert_eq!(wallet.available().await.unwrap(), 60);
    assert_eq!(wallet.reserved().await.unwrap(), 0);
    let proof = wallet
        .receipt_proof(settled.entry_id, None)
        .await
        .unwrap()
        .unwrap();
    let json = serde_json::to_string(&proof).unwrap();
    assert!(oxsum_verify::verify_bundle(&json, &settled.content_hash).unwrap());
    assert_eq!(
        proof.entry.event().record.context.customer_id,
        scope.customer
    );
    assert_eq!(
        proof.entry.event().record.references[0].id,
        *held.entry_id.as_uuid()
    );
    assert!(!wallet.top_up("facade-fund", 100, on).await.unwrap().is_new);
    assert!(wallet.top_up("facade-fund", 101, on).await.is_err());
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let original = super::Intent::new(
        wallet.event_id_for("zero-hold"),
        doubleentry::IdempotencyKey::new(b"zero-hold".to_vec()).unwrap(),
        on,
    )
    .for_action(Action::Reserve);
    accounting
        .post_intent_in(&mut op, scope, original)
        .await
        .unwrap();
    op.commit().await.unwrap();
    let zero = wallet
        .usage_receipt("zero-hold", "quota-only closure", None, None, on)
        .await
        .unwrap();
    let proof = wallet
        .receipt_proof(zero.entry_id, None)
        .await
        .unwrap()
        .unwrap();
    assert!(proof.entry.postings().is_empty());
    assert_eq!(proof.entry.event().record.references.len(), 1);
    assert!(
        oxsum_verify::verify_bundle(&serde_json::to_string(&proof).unwrap(), &zero.content_hash)
            .unwrap()
    );
}

#[tokio::test]
async fn marker_retry_keeps_original_booking_day_and_rejects_changed_facts() {
    let Some((db, accounting, scope)) = fixture().await else {
        return;
    };
    let key = "cross-day-marker";
    let make = |day, description: &str| {
        super::Intent::new(
            doubleentry::EntryId::from_uuid(scope.event_id(key)),
            doubleentry::IdempotencyKey::new(key.as_bytes().to_vec()).unwrap(),
            day,
        )
        .marker(oxsum_verify::accounting::EventKind::ReportMarker)
        .with_description(doubleentry::Description::new(description).unwrap())
    };
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let original = accounting
        .post_intent_in(
            &mut op,
            scope,
            make(date!(2026 - 11 - 28), "retained report"),
        )
        .await
        .unwrap();
    op.commit().await.unwrap();
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    let replay = accounting
        .post_intent_in(
            &mut op,
            scope,
            make(date!(2026 - 11 - 29), "retained report"),
        )
        .await
        .unwrap();
    assert!(!replay.is_new);
    assert_eq!(replay.record, original.record);
    assert!(
        accounting
            .post_intent_in(
                &mut op,
                scope,
                make(date!(2026 - 11 - 29), "different report")
            )
            .await
            .is_err()
    );
    assert!(op.commit().await.is_err());
    let mut op = FinancialOp::begin(db.pool()).await.unwrap();
    assert!(
        accounting
            .post_intent_in(&mut op, scope, make(date!(2025 - 12 - 31), "too early"))
            .await
            .is_err()
    );
    assert!(op.commit().await.is_err());
}
