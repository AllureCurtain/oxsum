//! Catalog cardinality and row growth measured independently during provisioning.

use super::support::{self, Result, Settings};
use oxsum_core::Db;
use serde_json::{Value, json};

pub async fn snapshot(db: &Db, cfg: &Settings, customers: usize) -> Result<()> {
    let families: Value = sqlx::query_scalar(
        "WITH namespaces AS (SELECT oid FROM pg_namespace WHERE nspname !~ '^pg_' AND nspname <> 'information_schema') \
         SELECT jsonb_build_object(\
         'schemas',(SELECT count(*) FROM namespaces),\
         'relations',(SELECT coalesce(jsonb_object_agg(kind,n),'{}') FROM (SELECT relkind::text AS kind,count(*) AS n FROM pg_class WHERE relnamespace IN (SELECT oid FROM namespaces) GROUP BY relkind) r),\
         'triggers',(SELECT count(*) FROM pg_trigger WHERE tgrelid IN (SELECT oid FROM pg_class WHERE relnamespace IN (SELECT oid FROM namespaces))),\
         'policies',(SELECT count(*) FROM pg_policy WHERE polrelid IN (SELECT oid FROM pg_class WHERE relnamespace IN (SELECT oid FROM namespaces))),\
         'partitions',(SELECT count(*) FROM pg_class WHERE relispartition AND relnamespace IN (SELECT oid FROM namespaces)),\
         'constraints',(SELECT count(*) FROM pg_constraint WHERE connamespace IN (SELECT oid FROM namespaces)),\
         'functions',(SELECT count(*) FROM pg_proc WHERE pronamespace IN (SELECT oid FROM namespaces)),\
         'types',(SELECT count(*) FROM pg_type WHERE typnamespace IN (SELECT oid FROM namespaces)),\
         'rules',(SELECT count(*) FROM pg_rewrite WHERE ev_class IN (SELECT oid FROM pg_class WHERE relnamespace IN (SELECT oid FROM namespaces))),\
         'extensions',(SELECT count(*) FROM pg_extension),\
         'operators',(SELECT count(*) FROM pg_operator WHERE oprnamespace IN (SELECT oid FROM namespaces)))",
    ).fetch_one(db.pool()).await?;
    let relations: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('schema',n.nspname,'name',c.relname,'kind',c.relkind::text,'partition',c.relispartition) \
         FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace \
         WHERE n.nspname !~ '^pg_' AND n.nspname <> 'information_schema' ORDER BY n.nspname,c.relname",
    ).fetch_all(db.pool()).await?;
    let data: Value = sqlx::query_scalar(
        "SELECT jsonb_build_object(\
         'customers',(SELECT count(*) FROM oxsum.organizations),\
         'keys',(SELECT count(*) FROM oxsum.api_keys),\
         'bindings',(SELECT count(*) FROM oxsum.accounting_accounts),\
         'funding_effects',(SELECT count(*) FROM oxsum.accounting_effects WHERE template_code='oxsum/fund/v1'),\
         'streams',(SELECT count(*) FROM oxsum.financial_evidence_streams),\
         'entries',(SELECT count(*) FROM cala_entries),\
         'evidence_records',(SELECT count(*) FROM oxsum.financial_evidence_records),\
         'database_bytes',pg_database_size(current_database()),\
         'catalog_relation_bytes',(SELECT sum(pg_total_relation_size(c.oid)) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='pg_catalog' AND c.relkind IN ('r','m')),\
         'observer_backend_memory_bytes',(SELECT sum(total_bytes) FROM pg_backend_memory_contexts),\
         'connections',(SELECT count(*) FROM pg_stat_activity WHERE datname=current_database()))",
    ).fetch_one(db.pool()).await?;
    if data["customers"] != customers
        || data["funding_effects"] != customers
        || data["bindings"] != customers * 14
        || data["streams"] != customers
        || data["keys"] != customers * cfg.keys_each
    {
        return Err(format!("incomplete structural population: {data}").into());
    }
    let current = json!({"customers":customers,"catalog":families,"relations":relations,
        "data":data,"memory_scope":"observer backend only; external guard records VM/cgroup separately"});
    if customers > 10 {
        let previous: Value =
            serde_json::from_slice(&std::fs::read(cfg.output.join("structure-10.json"))?)?;
        if current["catalog"] != previous["catalog"]
            || current["relations"] != previous["relations"]
        {
            support::write_json(
                &cfg.output
                    .join(format!("structure-{customers}-failed.json")),
                &current,
            )?;
            return Err("catalog objects changed with customer population".into());
        }
    }
    support::write_json(
        &cfg.output.join(format!("structure-{customers}.json")),
        &current,
    )
}
