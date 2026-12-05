//! A03/A07: adding business routing ownership does not rewrite sealed keys/prices.
use oxsum_core::{Db, SecretKey};
use sqlx::Executor;
#[tokio::test]
async fn old_provider_identities_sealed_credentials_and_prices_survive_upgrade() {
    let Some(url) = oxsum_testkit::suite_db_url("provider_upgrade") else {
        return;
    };
    let db = Db::connect(&url, 5).await.unwrap();
    db.pool().execute("CREATE SCHEMA oxsum; CREATE TABLE oxsum._migrations(version text PRIMARY KEY,name text NOT NULL,applied_at timestamptz NOT NULL DEFAULT now())").await.unwrap();
    let mut files = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations"))
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect::<Vec<_>>();
    files.sort();
    for file in files {
        let version = file.file_stem().unwrap().to_str().unwrap();
        if version >= "0078" {
            continue;
        }
        let mut tx = db.pool().begin().await.unwrap();
        tx.execute("SET LOCAL search_path = ''").await.unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(std::fs::read_to_string(&file).unwrap()))
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("INSERT INTO oxsum._migrations(version,name) VALUES($1,$1)")
            .bind(version)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    let key = SecretKey::from_bytes([5; 32]);
    db.set_channel(
        "legacy",
        "https://provider.example/v1",
        "legacy-key-with-secret",
        "openai",
        &key,
    )
    .await
    .unwrap();
    // Seed the historical schema using its own columns; the current writer
    // deliberately requires the latest migration (including media terms).
    for model in ["legacy-a", "legacy-b"] {
        sqlx::query("INSERT INTO oxsum.channel_prices (channel_id,model,version,input_price_per_million,output_price_per_million,max_output_tokens,weight) SELECT channel_id,$1,1,1,2,100,100 FROM oxsum.channels WHERE name='legacy'")
            .bind(model).execute(db.pool()).await.unwrap();
    }
    db.create_alias("legacy", "legacy-alias", "legacy-a")
        .await
        .unwrap();
    db.set_fallbacks("legacy-a", &["legacy-b".into()])
        .await
        .unwrap();
    let id = db.channel_id_named("legacy").await.unwrap().unwrap();
    let before: Vec<(uuid::Uuid, String)> = sqlx::query_as(
        "SELECT credential_id,api_key_sealed FROM oxsum.channel_credentials WHERE channel_id=$1",
    )
    .bind(id)
    .fetch_all(db.pool())
    .await
    .unwrap();
    let prices: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT to_jsonb(p) FROM oxsum.channel_prices p WHERE channel_id=$1 ORDER BY model,version",
    )
    .bind(id)
    .fetch_all(db.pool())
    .await
    .unwrap();
    db.migrate().await.unwrap();
    db.migrate().await.unwrap();
    assert_eq!(db.channel_id_named("legacy").await.unwrap().unwrap(), id);
    let after: Vec<(uuid::Uuid, String)> = sqlx::query_as(
        "SELECT credential_id,api_key_sealed FROM oxsum.channel_credentials WHERE channel_id=$1",
    )
    .bind(id)
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(before, after);
    let upgraded: Vec<serde_json::Value> = sqlx::query_scalar("SELECT to_jsonb(p)-'media_terms' FROM oxsum.channel_prices p WHERE channel_id=$1 ORDER BY model,version")
        .bind(id).fetch_all(db.pool()).await.unwrap();
    assert_eq!(prices, upgraded);
    let snapshot = db.servings("legacy-a", &key).await.unwrap();
    assert_eq!(
        db.fallbacks_for("legacy-a").await.unwrap(),
        vec!["legacy-b"]
    );
    let matches:bool=sqlx::query_scalar("SELECT business_id=oxsum.default_business_id() FROM oxsum.model_fallbacks WHERE model='legacy-a'").fetch_one(db.pool()).await.unwrap();
    assert!(matches);
    assert_eq!(snapshot[0].credentials[0].api_key, "legacy-key-with-secret");
    assert_eq!(snapshot[0].version, 1);
    assert_eq!(
        db.resolve_alias("legacy-alias").await.unwrap(),
        Some(("legacy".into(), "legacy-a".into()))
    );
}
