//! A03: preserve historical identity through the additive ownership schema.
//! Cala history starts fresh; old financial layout conversion is not supported.
use std::sync::Arc;
use std::time::Instant;

use oxsum_core::{Db, SecretKey, Tenants, WalletError, signing_key, verify_bundle};
use serde_json::Value;
use sqlx::Executor;
use uuid::Uuid;

const DAY: time::Date = time::macros::date!(2026 - 09 - 10);

async fn baseline() -> Option<Db> {
    let url = oxsum_testkit::suite_db_url("business")?;
    let db = Db::connect(&url, 5).await.unwrap();
    // Apply the actual pre-ownership migration files, with the same migration
    // bookkeeping. This suite has one test so the upgrade fixture is isolated.
    db.pool().execute("CREATE SCHEMA oxsum; CREATE TABLE oxsum._migrations (version text PRIMARY KEY, name text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now())").await.unwrap();
    let mut files = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect::<Vec<_>>();
    files.sort();
    for file in files {
        let version = file.file_stem().unwrap().to_str().unwrap();
        if version >= "0072" {
            continue;
        }
        let mut tx = db.pool().begin().await.unwrap();
        tx.execute("SET LOCAL search_path = ''").await.unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(std::fs::read_to_string(&file).unwrap()))
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("INSERT INTO oxsum._migrations (version,name) VALUES ($1,$1)")
            .bind(version)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    Some(db)
}

async fn identity_snapshot(db: &Db) -> Value {
    // Ownership changes may add columns to config only; identity/history tables
    // must compare byte-for-byte at the JSON value level across migration.
    let mut out = serde_json::Map::new();
    for table in [
        "organizations",
        "users",
        "memberships",
        "api_keys",
        "channel_prices",
        "statements",
        "statement_lines",
        "deposits",
        "usage_records",
        "usage_daily",
    ] {
        // `cost_basis` and `media_terms` are additive nullable columns: their keys
        // is absent from `to_jsonb` before the migration and `NULL` after, so it
        // is stripped to compare the *history content* the snapshot exists for —
        // a migration adding a column is schema change, not history change.
        let rows:Value=sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COALESCE(jsonb_agg(v ORDER BY v::text),'[]'::jsonb) FROM (SELECT to_jsonb(t)-'cost_basis'-'media_terms' AS v FROM oxsum.{table} t) s"))).fetch_one(db.pool()).await.unwrap();
        out.insert(table.into(), rows);
    }
    Value::Object(out)
}

#[path = "../support/historical_identity.rs"]
mod historical;

#[tokio::test]
async fn ownership_upgrade_preserves_history_and_maps_new_customers_without_staff() {
    let Some(db) = baseline().await else { return };
    assert!(
        !db.business_migration_preview()
            .await
            .unwrap()
            .already_mapped
    );
    let identity = historical::insert(&db).await;
    let secret = SecretKey::from_bytes([7; 32]);
    db.set_channel(
        "legacy",
        "https://example.invalid/v1",
        "test-secret",
        "openai",
        &secret,
    )
    .await
    .unwrap();
    // Seed the actual historical schema; current price writers include columns
    // added by the migration this fixture is about to exercise.
    sqlx::query("INSERT INTO oxsum.channel_prices(channel_id,model,version,input_price_per_million,output_price_per_million,max_output_tokens,weight) SELECT channel_id,'test-model',1,1,2,100,100 FROM oxsum.channels WHERE name='legacy'")
        .execute(db.pool()).await.unwrap();
    sqlx::query("INSERT INTO oxsum.subscription_plans(plan_id,name,quota_minor,reset_period) VALUES($1,'legacy',100,'monthly')")
        .bind(Uuid::new_v4()).execute(db.pool()).await.unwrap();
    // An opaque historical usage reference stays historical; this test never
    // claims to migrate its old financial effects into the fresh Cala book.
    sqlx::query("INSERT INTO oxsum.usage_records(request_id,tenant_id,key_id,model,channel,price_version,kind,entry_id,input_tokens,output_tokens,charged_minor,freeze_minor,upstream_attempts,provider_input_tokens,provider_output_tokens,status) VALUES('legacy-request',$1,$2,'test-model','legacy',1,'usage',$3,100,50,700000,1000000,1,100,50,'settled')")
        .bind(&identity.tenant).bind(identity.key).bind(Uuid::new_v4()).execute(db.pool()).await.unwrap();
    let snapshot = identity_snapshot(&db).await;
    let preview = db.business_migration_preview().await.unwrap();
    assert_eq!(
        (
            preview.customers,
            preview.channels,
            preview.plans,
            preview.ledger_schemas
        ),
        (1, 1, 1, 0)
    );
    assert_eq!(
        identity_snapshot(&db).await,
        snapshot,
        "preview is read-only"
    );
    db.migrate().await.unwrap();
    db.migrate().await.unwrap();
    let (a, b) = tokio::join!(db.migrate(), db.migrate());
    a.unwrap();
    b.unwrap();
    assert_eq!(
        identity_snapshot(&db).await,
        snapshot,
        "historical identity and projection bytes stay unchanged"
    );
    assert_eq!(
        db.authenticate(&identity.secret)
            .await
            .unwrap()
            .unwrap()
            .0
            .id,
        identity.organization
    );
    let ownership = db.business_ownership().await.unwrap();
    assert!(ownership.business.initialized_at.is_none());
    assert_eq!(ownership.business.registration_mode, "invite");
    assert_eq!(
        (
            ownership.migration.customers,
            ownership.migration.channels,
            ownership.migration.plans
        ),
        (1, 1, 1)
    );
    let customer = db
        .customer_profile(ownership.business.id, identity.organization)
        .await
        .unwrap();
    assert_eq!(customer.tenant_id, identity.tenant);
    assert_eq!(customer.external_id, identity.organization.to_string());
    assert!(matches!(
        db.customer_profile(Uuid::new_v4(), identity.organization)
            .await,
        Err(WalletError::NotFound(_))
    ));
    let staff: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.business_staff")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(staff, 0);
    assert!(
        sqlx::query("INSERT INTO oxsum.businesses DEFAULT VALUES")
            .execute(db.pool())
            .await
            .is_err()
    );
    assert!(
        sqlx::query("UPDATE oxsum.business_migrations SET customers=0")
            .execute(db.pool())
            .await
            .is_err()
    );
    for table in ["channels", "subscription_plans"] {
        let mapped: Uuid = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT business_id FROM oxsum.{table} WHERE name='legacy'"
        )))
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(mapped, ownership.business.id);
    }
    // Current financial history starts only after current accounting exists.
    let tenants = Tenants::new(db.pool().clone());
    let wallet = tenants.get(&identity.tenant).await.unwrap();
    wallet
        .top_up("fresh-funding", 5_000_000, DAY)
        .await
        .unwrap();
    wallet
        .hold("fresh-request", "", 1_000_000, DAY)
        .await
        .unwrap();
    let receipt = wallet
        .settle("fresh-request", "", 700_000, DAY)
        .await
        .unwrap();
    let key = signing_key([4; 32]).unwrap();
    let bundle = wallet
        .receipt_proof(receipt.entry_id, Some(&key))
        .await
        .unwrap()
        .unwrap();
    assert!(
        verify_bundle(
            &serde_json::to_string(&bundle).unwrap(),
            &receipt.content_hash
        )
        .unwrap()
    );
    let head = wallet.signed_head(&key).await.unwrap().note;
    let start = Instant::now();
    sqlx::query("INSERT INTO oxsum.organizations(organization_id,tenant_id,name,kind) SELECT id,replace(id::text,'-',''),'capacity-'||n,'personal' FROM (SELECT gen_random_uuid() id,n FROM generate_series(1,1000) n) s").execute(db.pool()).await.unwrap();
    let preview = db.business_migration_preview().await.unwrap();
    assert!(preview.already_mapped);
    assert_eq!(preview.customers, 1001);
    assert_eq!(preview.ledger_schemas, 0);
    let mapped: i64 =
        sqlx::query_scalar("SELECT count(*) FROM oxsum.customer_profiles WHERE business_id=$1")
            .bind(ownership.business.id)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(mapped, 1001);
    assert!(Arc::ptr_eq(
        &tenants.get(&identity.tenant).await.unwrap(),
        &wallet
    ));
    assert_eq!(wallet.signed_head(&key).await.unwrap().note, head);
    assert_eq!(wallet.available().await.unwrap(), 4_300_000);
    assert_eq!(
        db.business_ownership().await.unwrap().migration.customers,
        1
    );
    eprintln!(
        "1,000 customer identity mapping smoke: {:?}; no customer schemas",
        start.elapsed()
    );
}
