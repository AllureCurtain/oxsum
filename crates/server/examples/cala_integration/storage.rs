//! Storage snapshots outside timed arrival windows; authoritative history is retained.
use super::support::{self, Result, Settings};
use oxsum_core::Db;
use serde_json::{Value, json};

pub async fn snapshot(db: &Db, cfg: &Settings, phase: &str) -> Result<()> {
    let relations: Vec<Value> = sqlx::query_scalar("SELECT jsonb_build_object('schema',n.nspname,'name',c.relname,'kind',c.relkind::text,'total_bytes',pg_total_relation_size(c.oid),'heap_bytes',pg_relation_size(c.oid),'estimated_rows',c.reltuples,'inserts',s.n_tup_ins,'updates',s.n_tup_upd,'deletes',s.n_tup_del) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace LEFT JOIN pg_stat_user_tables s ON s.relid=c.oid WHERE c.relkind IN ('r','p','m') AND n.nspname NOT IN ('pg_catalog','information_schema') AND n.nspname NOT LIKE 'pg_toast%' ORDER BY n.nspname,c.relname")
        .fetch_all(db.pool()).await?;
    let state: Value = sqlx::query_scalar("SELECT jsonb_build_object('database_bytes',pg_database_size(current_database()),'wal_lsn',pg_current_wal_lsn()::text,'wal_bytes',pg_wal_lsn_diff(pg_current_wal_lsn(),'0/0'),'accepted_operations',(SELECT count(*) FROM oxsum.request_operations),'server_time',clock_timestamp())")
        .fetch_one(db.pool()).await?;
    support::write_json(
        &cfg.output.join(format!("storage-{phase}.json")),
        &json!({
        "state":state,"relations":relations,"rows_scope":"catalog/statistics estimates, not monetary authority",
        "wal_scope":"cluster-wide LSN delta; concurrent activity can inflate this upper bound"}),
    )
}
