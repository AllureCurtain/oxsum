//! Executable real-PostgreSQL correctness gates and independent amount assertions.
use crate::flow::{Request, Service};
use crate::{engine, proof};
use anyhow::{Result, ensure};
use cala_ledger::es_entity::AtomicOperation;
use serde_json::json;
use sqlx::Row;
use std::time::Duration;
use uuid::Uuid;

fn request(n: u32, key: &str, hold: i64, price: i64, quantity: i64) -> Request {
    Request {
        customer: engine::customer(n),
        key: key.into(),
        hold,
        price,
        quantity,
        input_digest: String::new(),
    }
}
pub(crate) async fn run(s: &Service) -> Result<()> {
    for n in 0..8 {
        engine::provision(&s.ledger, engine::customer(n), 100 * engine::SCALE).await?;
    }
    let a = request(0, "race-a", 80 * engine::SCALE, engine::SCALE, 30);
    let b = request(0, "race-b", 80 * engine::SCALE, engine::SCALE, 30);
    let (x, y) = tokio::join!(s.reserve(&a), s.reserve(&b));
    ensure!(
        x.is_ok() != y.is_ok(),
        "two 80 holds against 100: {x:?} {y:?}"
    );
    crate::recover(s).await?;
    let admitted: i64 =
        sqlx::query_scalar("SELECT count(*) FROM cf_operations WHERE state='admitted'")
            .fetch_one(s.ledger.pool())
            .await?;
    ensure!(admitted == 1, "worker prematurely closed fresh admission");
    let winner = if x.is_ok() { &a } else { &b };
    let result = s.execute(winner).await?;
    ensure!(result.charge == Some(30 * engine::SCALE), "charge");
    ensure!(
        engine::balance(&s.ledger, a.customer).await? == (70 * engine::SCALE, 70 * engine::SCALE),
        "partial closure"
    );
    let before = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM cf_provider_receipts")
        .fetch_one(s.ledger.pool())
        .await?;
    s.execute(winner).await?;
    let after = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM cf_provider_receipts")
        .fetch_one(s.ledger.pool())
        .await?;
    ensure!(before == after, "provider repeated");
    let mut conflict = winner.clone();
    conflict.quantity = 31;
    ensure!(s.execute(&conflict).await.is_err(), "conflict accepted");
    s.refund(winner, "refund", 10 * engine::SCALE).await?;
    s.refund(winner, "refund", 10 * engine::SCALE).await?;
    ensure!(
        s.refund(winner, "refund", 11 * engine::SCALE)
            .await
            .is_err(),
        "refund content conflict"
    );
    ensure!(
        s.refund(winner, "too-large", 21 * engine::SCALE)
            .await
            .is_err(),
        "excess refund"
    );
    ensure!(
        engine::balance(&s.ledger, a.customer).await? == (80 * engine::SCALE, 80 * engine::SCALE),
        "refund balance"
    );
    println!(
        "{}",
        json!({"gate":"reserve_settle_refund_replay","status":"passed"})
    );
    let zero = request(1, "zero", 80 * engine::SCALE, 0, 30);
    s.execute(&zero).await?;
    let free = request(1, "free", 0, 0, 30);
    s.execute(&free).await?;
    ensure!(
        engine::balance(&s.ledger, zero.customer).await?
            == (100 * engine::SCALE, 100 * engine::SCALE),
        "zero balance"
    );
    let release = request(2, "release", 80 * engine::SCALE, engine::SCALE, 30);
    s.reserve(&release).await?;
    s.close(&release, "release").await?;
    s.close(&release, "release").await?;
    ensure!(
        engine::balance(&s.ledger, release.customer).await?
            == (100 * engine::SCALE, 100 * engine::SCALE),
        "release balance"
    );
    println!("{}", json!({"gate":"zero_and_release","status":"passed"}));
    let mut op = s.ledger.begin_operation().await?;
    sqlx::query("SELECT id FROM cf_customers WHERE id=$1 FOR UPDATE")
        .bind(engine::customer(3))
        .fetch_one(op.as_executor())
        .await?;
    tokio::time::timeout(
        Duration::from_secs(2),
        s.execute(&request(
            4,
            "independent",
            80 * engine::SCALE,
            engine::SCALE,
            30,
        )),
    )
    .await??;
    drop(op);
    let mut op = s.ledger.begin_operation().await?;
    ensure!(
        engine::scope(
            &mut op,
            engine::customer(3),
            engine::journal(),
            &[engine::account(engine::customer(4), "wallet")]
        )
        .await
        .is_err(),
        "foreign account"
    );
    ensure!(
        engine::scope(&mut op, engine::customer(3), Uuid::new_v4(), &[])
            .await
            .is_err(),
        "foreign journal"
    );
    ensure!(
        engine::scope(
            &mut op,
            engine::customer(3),
            engine::journal(),
            &[
                engine::account(engine::customer(3), "wallet"),
                engine::account(engine::customer(4), "wallet")
            ]
        )
        .await
        .is_err(),
        "mixed account batch"
    );
    drop(op);
    for n in [3, 4, 3, 4] {
        let mut op = s.ledger.begin_operation().await?;
        engine::scope(
            &mut op,
            engine::customer(n),
            engine::journal(),
            &[engine::account(engine::customer(n), "wallet")],
        )
        .await?;
        op.commit().await?;
    }
    println!(
        "{}",
        json!({"gate":"scope_and_customer_independence","status":"passed"})
    );
    native_race(s).await?;
    savepoints(s).await?;
    hook_failure(s).await?;
    audit(s).await?;
    Ok(())
}
async fn savepoints(s: &Service) -> Result<()> {
    let c = engine::customer(5);
    let tx = engine::id("rolled-savepoint");
    let mut op = s.ledger.begin_operation().await?;
    {
        let mut sp = op.begin_savepoint().await?;
        engine::post(
            &s.ledger,
            &mut sp,
            c,
            tx,
            "reserve-v1",
            80 * engine::SCALE,
            0,
        )
        .await?;
        sp.rollback().await?;
    }
    let kept = engine::id("kept-savepoint");
    {
        let mut sp = op.begin_savepoint().await?;
        engine::post(
            &s.ledger,
            &mut sp,
            c,
            kept,
            "reserve-v1",
            20 * engine::SCALE,
            0,
        )
        .await?;
        sp.release().await?;
    }
    op.commit().await?;
    ensure!(
        s.ledger.transactions().find_by_id(tx.into()).await.is_err(),
        "rolled-back transaction exists"
    );
    ensure!(
        s.ledger
            .transactions()
            .find_by_id(kept.into())
            .await
            .is_ok(),
        "released transaction missing"
    );
    let mut op = s.ledger.begin_operation().await?;
    engine::post(
        &s.ledger,
        &mut op,
        c,
        engine::id("release-savepoint"),
        "close-v1",
        20 * engine::SCALE,
        0,
    )
    .await?;
    op.commit().await?;
    ensure!(
        engine::balance(&s.ledger, c).await? == (100 * engine::SCALE, 100 * engine::SCALE),
        "savepoint balance"
    );
    println!(
        "{}",
        json!({"gate":"savepoint_rollback_release","status":"passed"})
    );
    Ok(())
}
pub(crate) async fn audit(s: &Service) -> Result<()> {
    let rows = sqlx::query("SELECT id,head,sequence FROM cf_customers ORDER BY id")
        .fetch_all(s.ledger.pool())
        .await?;
    let mut count = 0;
    for row in rows {
        let customer: Uuid = row.get("id");
        let trust = proof::Trust {
            customer,
            business: engine::business(),
            journal: engine::journal(),
            wallet: engine::account(customer, "wallet"),
            revenue: engine::account(customer, "revenue"),
            key: s.signing.verifying_key(),
        };
        let records: Vec<(serde_json::Value,)> =
            sqlx::query_as("SELECT receipt FROM cf_evidence WHERE customer=$1 ORDER BY sequence")
                .bind(customer)
                .fetch_all(s.ledger.pool())
                .await?;
        let receipts: Vec<proof::Receipt> = records
            .into_iter()
            .map(|(v,)| serde_json::from_value(v))
            .collect::<Result<_, _>>()?;
        proof::verify_extension(&receipts, "", 0, &trust)?;
        if let Some(receipt) = receipts.last() {
            ensure!(
                receipt.hash == row.get::<String, _>("head")
                    && receipt.body.sequence == row.get::<i64, _>("sequence"),
                "head mismatch"
            );
            let mut bad = receipt.clone();
            bad.body.charge += 1;
            ensure!(
                proof::verify(&bad, &trust, &receipt.hash).is_err(),
                "tamper accepted"
            );
            let mut bad = receipt.clone();
            bad.body.customer = Uuid::new_v4();
            ensure!(
                proof::verify(&bad, &trust, &receipt.hash).is_err(),
                "customer substitution accepted"
            );
        }
        count += receipts.len();
    }
    println!(
        "{}",
        json!({"gate":"independent_receipts_tamper_customer_substitution","status":"passed","receipts":count})
    );
    Ok(())
}

async fn native_race(s: &Service) -> Result<()> {
    let c = engine::customer(6);
    let post = async |tag: &str| -> Result<()> {
        let mut op = s.ledger.begin_operation().await?;
        engine::post(
            &s.ledger,
            &mut op,
            c,
            engine::id(tag),
            "reserve-v1",
            80 * engine::SCALE,
            0,
        )
        .await?;
        op.commit().await?;
        Ok(())
    };
    let (a, b) = tokio::join!(post("native-race-a"), post("native-race-b"));
    ensure!(a.is_ok() != b.is_ok(), "native limit race {a:?} {b:?}");
    let mut op = s.ledger.begin_operation().await?;
    engine::post(
        &s.ledger,
        &mut op,
        c,
        engine::id("native-race-release"),
        "close-v1",
        80 * engine::SCALE,
        0,
    )
    .await?;
    op.commit().await?;
    println!(
        "{}",
        json!({"gate":"native_engine_overspend_without_customer_lock","status":"passed","a":format!("{a:?}"),"b":format!("{b:?}")})
    );
    Ok(())
}
struct FailingHook;
impl cala_ledger::es_entity::hooks::CommitHook for FailingHook {
    async fn pre_commit(
        self,
        _op: cala_ledger::es_entity::hooks::HookOperation<'_>,
    ) -> Result<cala_ledger::es_entity::hooks::PreCommitRet<'_, Self>, sqlx::Error> {
        Err(sqlx::Error::Protocol(
            "injected pre-commit hook failure".into(),
        ))
    }
}
async fn hook_failure(s: &Service) -> Result<()> {
    let c = engine::customer(7);
    let tx = engine::id("failed-hook");
    let mut op = s.ledger.begin_operation().await?;
    engine::post(
        &s.ledger,
        &mut op,
        c,
        tx,
        "reserve-v1",
        80 * engine::SCALE,
        0,
    )
    .await?;
    ensure!(op.add_commit_hook(FailingHook).is_ok(), "hooks unsupported");
    ensure!(op.commit().await.is_err(), "hook error ignored");
    ensure!(
        s.ledger.transactions().find_by_id(tx.into()).await.is_err(),
        "hook orphan posting"
    );
    ensure!(
        engine::balance(&s.ledger, c).await? == (100 * engine::SCALE, 100 * engine::SCALE),
        "hook orphan balance"
    );
    for marker in [tx, engine::id("rolled-savepoint")] {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM cala_persistent_outbox_events WHERE payload::text LIKE $1",
        )
        .bind(format!("%{marker}%"))
        .fetch_one(s.ledger.pool())
        .await?;
        ensure!(count == 0, "rolled-back event escaped into outbox");
    }
    println!(
        "{}",
        json!({"gate":"precommit_hook_failure_outbox_atomicity","status":"passed"})
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::flow::Service;
    use crate::{engine, suite};
    use anyhow::Result;
    use ed25519_dalek::SigningKey;

    #[tokio::test]
    #[ignore = "requires a fresh CALA_DATABASE_URL; database is retained"]
    async fn real_postgres_vertical_slice() -> Result<()> {
        let pool = sqlx::PgPool::connect(&std::env::var("CALA_DATABASE_URL")?).await?;
        let (ledger, jobs) = engine::init(&pool).await?;
        let service = Service {
            ledger,
            signing: SigningKey::from_bytes(&[42; 32]),
        };
        let result = suite::run(&service).await;
        jobs.shutdown().await?;
        result
    }
}
