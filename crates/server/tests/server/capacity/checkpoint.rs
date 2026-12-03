//! Consistent financial checkpoints and observational process/database telemetry.
use std::time::Instant;

use oxsum_core::Db;
use serde_json::{Value, json};
use sqlx::Row;
use uuid::Uuid;

/// Reconcile each customer separately so opposite drifts cannot cancel out.
fn drift(funding: i64, charged: i64, settled: i64, reserved: i64, holds: i64) -> i64 {
    (settled - (funding - charged)).abs() + (reserved - holds).abs()
}

pub(super) async fn capture(db: &Db, customers: &[Uuid], funding: i64, charge: i64) -> Value {
    let started = Instant::now();
    let mut tx = db.pool().begin().await.unwrap();
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SET LOCAL statement_timeout='30s'")
        .execute(&mut *tx)
        .await
        .unwrap();
    // Read the authoritative Cala wallet plus usage and watch rows in one MVCC
    // snapshot. Only the wallet pool is funded in this fixture; no credit/bonus.
    let rows = sqlx::query(r#"
        WITH usage AS (
            SELECT tenant_id, count(*) AS n, sum(charged_minor) AS charged
            FROM oxsum.usage_records GROUP BY tenant_id
        ), holds AS (
            SELECT tenant_id, count(*) AS n, sum(wallet_minor) AS reserved
            FROM oxsum.open_holds GROUP BY tenant_id
        ), operations AS (
            SELECT organization_id, count(*) AS n,
                count(*) FILTER (WHERE state='succeeded') AS succeeded,
                count(*) FILTER (WHERE completed_at IS NOT NULL
                    AND (state<>'succeeded' OR charged_minor IS DISTINCT FROM $2)) AS bad
            FROM oxsum.request_operations GROUP BY organization_id
        )
        SELECT a.customer_id,
            (COALESCE((b.latest_values #>> '{settled,cr_balance}')::numeric,0)
             - COALESCE((b.latest_values #>> '{settled,dr_balance}')::numeric,0))::bigint AS settled,
            (COALESCE((b.latest_values #>> '{pending,dr_balance}')::numeric,0)
             - COALESCE((b.latest_values #>> '{pending,cr_balance}')::numeric,0))::bigint AS reserved,
            COALESCE(u.n,0)::bigint AS usage_rows, COALESCE(u.charged,0)::bigint AS charged,
            COALESCE(h.n,0)::bigint AS open_holds, COALESCE(h.reserved,0)::bigint AS held,
            COALESCE(p.n,0)::bigint AS operations, COALESCE(p.succeeded,0)::bigint AS succeeded,
            COALESCE(p.bad,0)::bigint AS bad_operations
        FROM oxsum.accounting_accounts a
        JOIN oxsum.organizations o ON o.organization_id=a.customer_id
        LEFT JOIN public.cala_current_balances b ON b.account_id=a.account_id
            AND b.journal_id=a.journal_id AND b.currency=a.unit
        LEFT JOIN usage u ON u.tenant_id=o.tenant_id
        LEFT JOIN holds h ON h.tenant_id=o.tenant_id
        LEFT JOIN operations p ON p.organization_id=a.customer_id
        WHERE a.customer_id=ANY($1) AND a.purpose='Liabilities:Wallet'
            AND a.unit='OXSUM_CREDIT_MINOR'
    "#).bind(customers).bind(charge).fetch_all(&mut *tx).await.unwrap();
    let mut customer_rows = Vec::new();
    let mut absolute_drift = 0;
    let mut bad_operations = 0;
    let mut usage_rows = 0;
    let mut operations = 0;
    let mut succeeded = 0;
    let mut charged = 0;
    let mut reserved = 0;
    let mut open_holds = 0;
    for row in rows {
        let row_charged: i64 = row.get("charged");
        let row_settled: i64 = row.get("settled");
        let row_reserved: i64 = row.get("reserved");
        let row_drift = drift(
            funding,
            row_charged,
            row_settled,
            row_reserved,
            row.get("held"),
        );
        absolute_drift += row_drift;
        bad_operations += row.get::<i64, _>("bad_operations");
        usage_rows += row.get::<i64, _>("usage_rows");
        operations += row.get::<i64, _>("operations");
        succeeded += row.get::<i64, _>("succeeded");
        charged += row_charged;
        reserved += row_reserved;
        open_holds += row.get::<i64, _>("open_holds");
        customer_rows.push(json!({"customer_id":row.get::<Uuid,_>("customer_id"),
            "operations":row.get::<i64,_>("operations"),"usage_rows":row.get::<i64,_>("usage_rows"),
            "charged_minor":row_charged,"settled_minor":row_settled,"reserved_minor":row_reserved,
            "open_holds":row.get::<i64,_>("open_holds"),"absolute_drift_minor":row_drift}));
    }
    // Match individual identities and amounts as well as aggregate totals.
    let mismatches: i64 = sqlx::query_scalar(
        r#"
        SELECT count(*) FROM oxsum.request_operations p
        FULL JOIN oxsum.usage_records u ON u.request_id=p.operation_id::text
        LEFT JOIN oxsum.organizations o ON o.organization_id=p.organization_id
        WHERE (p.completed_at IS NOT NULL OR u.request_id IS NOT NULL)
        AND (p.state IS DISTINCT FROM 'succeeded' OR u.request_id IS NULL
            OR u.tenant_id IS DISTINCT FROM o.tenant_id OR u.key_id IS DISTINCT FROM p.key_id
            OR u.charged_minor IS DISTINCT FROM p.charged_minor
            OR u.charged_minor IS DISTINCT FROM $1)
    "#,
    )
    .bind(charge)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let jobs: Vec<Value> = sqlx::query_scalar(
        r#"
        SELECT jsonb_build_object('kind',kind,'status',status,'runs',count(*),
            'max_attempts',max(attempts),'errors',count(*) FILTER (WHERE last_error IS NOT NULL))
        FROM oxsum.jobs GROUP BY kind,status ORDER BY kind,status
    "#,
    )
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    let job_failures: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.jobs WHERE status='dead' OR attempts>0 OR last_error IS NOT NULL")
        .fetch_one(&mut *tx).await.unwrap();
    let telemetry: Value = sqlx::query_scalar(r#"
        SELECT jsonb_build_object('database_bytes',pg_database_size(current_database()),
            'connections',(SELECT count(*) FROM pg_stat_activity WHERE datname=current_database()),
            'waiting_connections',(SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock'),
            'waiting_locks',(SELECT count(*) FROM pg_locks WHERE database=(SELECT oid FROM pg_database WHERE datname=current_database()) AND NOT granted),
            'deadlocks',deadlocks,'temp_bytes',temp_bytes,'xact_commit',xact_commit,'xact_rollback',xact_rollback)
        FROM pg_stat_database WHERE datname=current_database()
    "#).fetch_one(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    let valid = customer_rows.len() == customers.len()
        && absolute_drift == 0
        && bad_operations == 0
        && usage_rows == succeeded
        && charged == succeeded * charge
        && mismatches == 0
        && job_failures == 0
        && reserved >= 0;
    json!({"valid":valid,"customers":customer_rows,"absolute_balance_drift_minor":absolute_drift,
        "operations":operations,"correct_operations":succeeded,"usage_rows":usage_rows,
        "charged_minor":charged,"open_holds":open_holds,"reserved_minor":reserved,
        "bad_operations":bad_operations,"operation_usage_mismatches":mismatches,
        "job_failures":job_failures,"jobs":jobs,"database":telemetry,
        "pool_connections":db.pool().size(),"pool_idle":db.pool().num_idle(),
        "process_rss_bytes":rss_bytes(),"checkpoint_ms":started.elapsed().as_millis()})
}

fn rss_bytes() -> Option<u64> {
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout)
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?
        .checked_mul(1024)
}

#[test]
fn opposing_customer_errors_do_not_cancel() {
    assert_eq!(drift(100, 7, 94, 5, 5) + drift(100, 7, 92, 5, 5), 2);
    assert_eq!(drift(100, 7, 93, 6, 5), 1);
    assert_eq!(drift(100, 7, 93, 5, 5), 0);
}

#[tokio::test]
async fn checkpoint_detects_unmatched_holds_unrecorded_spend_and_failed_jobs() {
    let Some(url) = oxsum_testkit::suite_db_url("capacity_checkpoint") else {
        return;
    };
    let db = Db::connect(&url, 5).await.unwrap();
    db.migrate().await.unwrap();
    let owner = db
        .register(oxsum_core::NewUser {
            email: "checkpoint@example.test".into(),
            password: "checkpoint fixture password".into(),
            organization_name: Some("Checkpoint".into()),
        })
        .await
        .unwrap();
    let wallet = oxsum_core::Tenants::for_database(&db)
        .get(&owner.organization.tenant_id)
        .await
        .unwrap();
    let customers = [owner.organization.id];
    let on = time::OffsetDateTime::now_utc().date();
    wallet.top_up("funding", 100, on).await.unwrap();
    assert_eq!(capture(&db, &customers, 100, 7).await["valid"], true);
    wallet.hold("unwatched", "", 20, on).await.unwrap();
    let reserved = capture(&db, &customers, 100, 7).await;
    assert_eq!(reserved["valid"], false);
    assert_eq!(reserved["absolute_balance_drift_minor"], 20);
    wallet.settle("unwatched", "", 7, on).await.unwrap();
    let spent = capture(&db, &customers, 100, 7).await;
    assert_eq!(spent["valid"], false);
    assert_eq!(spent["absolute_balance_drift_minor"], 7);
    db.enqueue_job(
        oxsum_core::kinds::RECONCILE,
        time::OffsetDateTime::now_utc(),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE oxsum.jobs SET status='dead',last_error='injected fixture failure'")
        .execute(db.pool())
        .await
        .unwrap();
    assert_eq!(capture(&db, &customers, 100, 7).await["job_failures"], 1);
}
