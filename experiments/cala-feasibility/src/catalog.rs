//! Database-object and storage census over genuinely funded customers.
use crate::engine;
use crate::flow::Service;
use anyhow::{Result, ensure};
use serde_json::json;
use sqlx::PgPool;

pub(crate) async fn snapshot(pool: &PgPool) -> Result<serde_json::Value> {
    Ok(sqlx::query_scalar("SELECT jsonb_build_object('schemas',(SELECT count(*) FROM pg_namespace WHERE nspname NOT LIKE 'pg_%' AND nspname!='information_schema'),'tables',(SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public' AND c.relkind IN ('r','p')),'indexes',(SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public' AND c.relkind IN ('i','I')),'triggers',(SELECT count(*) FROM pg_trigger t JOIN pg_class c ON c.oid=t.tgrelid JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public'),'sequences',(SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public' AND c.relkind='S'),'partitions',(SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public' AND c.relispartition AND c.relkind IN ('r','p')),'partition_indexes',(SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public' AND c.relispartition AND c.relkind IN ('i','I')),'customers',(SELECT count(*) FROM cf_customers),'funded',(SELECT count(*) FROM cf_customers c JOIN cala_current_balances b ON b.account_id=c.wallet AND b.journal_id=c.journal WHERE (b.latest_values->'settled'->>'cr_balance')::numeric > (b.latest_values->'settled'->>'dr_balance')::numeric),'database_bytes',pg_database_size(current_database()),'relation_bytes',(SELECT sum(pg_total_relation_size(c.oid)) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public' AND c.relkind='r'))")
    .fetch_one(pool).await?)
}
pub(crate) async fn run(s: &Service) -> Result<()> {
    let base = snapshot(s.ledger.pool()).await?;
    println!(
        "{}",
        json!({"gate":"catalog","population":0,"snapshot":base})
    );
    let mut prior = 0;
    for count in [10, 100, 1000] {
        for n in prior..count {
            engine::provision(&s.ledger, engine::customer(n), 1_000_000_000).await?;
        }
        let current = snapshot(s.ledger.pool()).await?;
        for k in [
            "schemas",
            "tables",
            "indexes",
            "triggers",
            "sequences",
            "partitions",
        ] {
            ensure!(current[k] == base[k], "object growth: {k}");
        }
        ensure!(current["funded"] == count, "funded population");
        println!(
            "{}",
            json!({"gate":"catalog","population":count,"snapshot":current,"status":"passed"})
        );
        prior = count;
    }
    Ok(())
}
