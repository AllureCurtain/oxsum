//! Scratch-database barriers around real posting, evidence and SQL COMMIT.

use super::support::{Result, Settings};
use oxsum_core::Db;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub fn sql_stage(stage: &str) -> bool {
    matches!(stage, "posting" | "evidence" | "commit")
}

pub async fn install(db: &Db, cfg: &Settings, stage: &str) -> Result<()> {
    let current: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(db.pool())
        .await?;
    if current != cfg.database || !current.starts_with("oxsum_cala_integration_") {
        return Err("fault barrier requires the newly created rehearsal database".into());
    }
    let definition = match stage {
        "posting" => {
            "CREATE TRIGGER cala_rehearsal_barrier BEFORE INSERT ON oxsum.accounting_effects FOR EACH ROW WHEN (NEW.action='settle') EXECUTE FUNCTION oxsum.cala_rehearsal_barrier()"
        }
        "evidence" => {
            "CREATE TRIGGER cala_rehearsal_barrier AFTER INSERT ON oxsum.financial_evidence_records FOR EACH ROW WHEN (NEW.action='settle') EXECUTE FUNCTION oxsum.cala_rehearsal_barrier()"
        }
        "commit" => {
            "CREATE CONSTRAINT TRIGGER cala_rehearsal_barrier AFTER INSERT ON oxsum.financial_evidence_records DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.action='settle') EXECUTE FUNCTION oxsum.cala_rehearsal_barrier()"
        }
        _ => return Err("unknown SQL fault boundary".into()),
    };
    sqlx::raw_sql("CREATE FUNCTION oxsum.cala_rehearsal_barrier() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM set_config('application_name','cala-rehearsal-barrier',true); PERFORM pg_sleep(600); RETURN NEW; END $$")
        .execute(db.pool()).await?;
    sqlx::raw_sql(sqlx::AssertSqlSafe(definition))
        .execute(db.pool())
        .await?;
    Ok(())
}

pub async fn observed(db: &Db, stage: &str) -> Result<Option<Value>> {
    let row: Option<(i32, String)> = sqlx::query_as(
        "SELECT pid,query FROM pg_stat_activity WHERE datname=current_database() AND application_name='cala-rehearsal-barrier' AND wait_event='PgSleep'",
    ).fetch_optional(db.pool()).await?;
    Ok(row.map(|(pid, query)| {
        json!({"stage":stage,"backend_pid":pid,"query":query,
        "observation":"backend blocked in task-owned trigger before transaction visibility"})
    }))
}

pub async fn remove_after_kill(db: &Db, stage: &str, event: &Value) -> Result<()> {
    let pid = event["backend_pid"]
        .as_i64()
        .ok_or("missing owned backend")? as i32;
    // The app has already received SIGKILL. Cancel only its recorded barrier
    // query so PostgreSQL observes the lost socket and rolls back promptly.
    let cancelled: bool = sqlx::query_scalar("SELECT pg_cancel_backend(pid) FROM pg_stat_activity WHERE pid=$1 AND datname=current_database() AND application_name='cala-rehearsal-barrier'")
        .bind(pid).fetch_one(db.pool()).await?;
    if !cancelled {
        return Err("could not cancel owned barrier after process loss".into());
    }
    let start = Instant::now();
    loop {
        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND xact_start IS NOT NULL)",
        )
        .bind(pid)
        .fetch_one(db.pool())
        .await?;
        if !active {
            break;
        }
        if start.elapsed() > Duration::from_secs(10) {
            return Err("killed transaction did not end".into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let table = if stage == "posting" {
        "accounting_effects"
    } else {
        "financial_evidence_records"
    };
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("DROP TRIGGER cala_rehearsal_barrier ON oxsum.{table}; DROP FUNCTION oxsum.cala_rehearsal_barrier()")))
        .execute(db.pool()).await?;
    Ok(())
}
