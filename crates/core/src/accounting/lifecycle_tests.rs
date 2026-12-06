//! Real runtime credentials, fresh-target restore and startup refusal contracts.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;

use sqlx::postgres::PgPoolOptions;
use time::macros::date;
use uuid::Uuid;

use super::{Accounting, AccountingScope, FinancialOp};
use crate::{Db, Tenants, Wallet, financial_evidence};

// CI service containers have generated IDs, while local Compose has a stable name.
fn test_container() -> String {
    std::env::var("OXSUM_CALA_TEST_CONTAINER").unwrap_or_else(|_| "oxsum-postgres-1".into())
}

async fn head(db: &Db, tenant: &str) -> doubleentry::TreeHead {
    let mut connection = db.pool().acquire().await.unwrap();
    let scope = AccountingScope::for_tenant_in(&mut connection, tenant)
        .await
        .unwrap();
    financial_evidence::head_on(&mut connection, scope)
        .await
        .unwrap()
}

async fn foreign_event_is_absent(db: &Db, tenant: &str, event: doubleentry::EntryId) {
    let mut connection = db.pool().acquire().await.unwrap();
    let scope = AccountingScope::for_tenant_in(&mut connection, tenant)
        .await
        .unwrap();
    assert!(
        Accounting::event_in(&mut connection, scope, *event.as_uuid())
            .await
            .unwrap()
            .is_none()
    );
}

// Lifecycle tests mutate global readiness/schema or snapshot a whole database.
// Each needs its own database even when cargo test shares one process.
async fn world(slug: &str) -> Option<(Db, String)> {
    let url = oxsum_testkit::suite_db_url(slug)?;
    let db = Db::connect(&url, 8).await.unwrap();
    db.migrate().await.unwrap();
    Some((db, url))
}

async fn customer(db: &Db) -> String {
    let id = Uuid::new_v4();
    let tenant = id.simple().to_string();
    sqlx::query("INSERT INTO oxsum.organizations(organization_id,name,tenant_id,kind) VALUES($1,'Runtime fixture',$2,'personal')")
        .bind(id).bind(&tenant).execute(db.pool()).await.unwrap();
    tenant
}

async fn catalog_object_counts(db: &Db) -> serde_json::Value {
    sqlx::query_scalar(
        "SELECT jsonb_build_object(\
            'schemas', (SELECT count(*) FROM pg_namespace WHERE nspname NOT LIKE 'pg_%' AND nspname <> 'information_schema'),\
            'relations', (SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname NOT LIKE 'pg_%' AND n.nspname <> 'information_schema' AND c.relkind IN ('r','p','i','S','v','m','f')) ,\
            'triggers', (SELECT count(*) FROM pg_trigger t JOIN pg_class c ON c.oid=t.tgrelid JOIN pg_namespace n ON n.oid=c.relnamespace WHERE NOT t.tgisinternal AND n.nspname NOT LIKE 'pg_%' AND n.nspname <> 'information_schema'),\
            'policies', (SELECT count(*) FROM pg_policy p JOIN pg_class c ON c.oid=p.polrelid JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname NOT LIKE 'pg_%' AND n.nspname <> 'information_schema'),\
            'partitions', (SELECT count(*) FROM pg_inherits i JOIN pg_class c ON c.oid=i.inhrelid JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname NOT LIKE 'pg_%' AND n.nspname <> 'information_schema'),\
            'routines', (SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname NOT LIKE 'pg_%' AND n.nspname <> 'information_schema')\
        )",
    )
    .fetch_one(db.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn runtime_role_provisions_posts_reads_and_jobs_without_ddl() {
    let Some((owner, url)) = world("cala_runtime_role").await else {
        return;
    };
    let role = format!("cala_runtime_{}", Uuid::new_v4().simple());
    let password = Uuid::new_v4().simple().to_string();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("CREATE ROLE {role} LOGIN PASSWORD '{password}' NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOBYPASSRLS")))
        .execute(owner.pool()).await.unwrap();
    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(owner.pool())
        .await
        .unwrap();
    let mut command = Command::new("docker")
        .args([
            "exec",
            "-i",
            &test_container(),
            "psql",
            "-X",
            "-U",
            "postgres",
            "-d",
            &database,
            "-v",
            &format!("runtime_role={role}"),
            "-f",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    command
        .stdin
        .take()
        .unwrap()
        .write_all(include_bytes!(
            "../../../../scripts/accounting-runtime-role.sql"
        ))
        .unwrap();
    let result = command.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let options: sqlx::postgres::PgConnectOptions = url.parse().unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(3)
        .connect_with(
            options
                .username(&role)
                .password(&password)
                .application_name(&role),
        )
        .await
        .unwrap();
    let runtime = Db::from_pool(pool.clone());
    runtime.start_accounting().await.unwrap();
    let current: String = sqlx::query_scalar("SELECT current_user")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(current, role);
    for statement in [
        "CREATE TABLE public.forbidden_fixture(id integer)",
        "CREATE SCHEMA forbidden_fixture",
        "UPDATE oxsum.accounting_runtime SET readiness='closed'",
        "DELETE FROM public.cala_tx_templates",
    ] {
        assert!(
            sqlx::raw_sql(sqlx::AssertSqlSafe(statement.to_owned()))
                .execute(&pool)
                .await
                .is_err(),
            "{statement}"
        );
    }
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_class WHERE relnamespace IN ('public'::regnamespace,'oxsum'::regnamespace)").fetch_one(&pool).await.unwrap();
    let tenants = Tenants::for_database(&runtime);
    let first = customer(&runtime).await;
    let second = customer(&runtime).await;
    let a = tenants.get(&first).await.unwrap();
    let b = tenants.get(&second).await.unwrap();
    a.top_up("fund", 100, date!(2026 - 10 - 01)).await.unwrap();
    b.top_up("fund", 200, date!(2026 - 10 - 01)).await.unwrap();
    a.hold("reserve", "hold", 80, date!(2026 - 10 - 01))
        .await
        .unwrap();
    a.settle("reserve", "settled fixture", 30, date!(2026 - 10 - 01))
        .await
        .unwrap();
    assert_eq!(a.available().await.unwrap(), 70);
    assert_eq!(b.available().await.unwrap(), 200);
    foreign_event_is_absent(&runtime, &second, a.event_id_for("fund")).await;
    let seal = a.close_month(date!(2026 - 10 - 01)).await.unwrap();
    a.period_export("2026-10")
        .await
        .unwrap()
        .unwrap()
        .verify(&seal.ledger, &head(&runtime, &first).await)
        .unwrap();
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_class WHERE relnamespace IN ('public'::regnamespace,'oxsum'::regnamespace)").fetch_one(&pool).await.unwrap();
    assert_eq!(
        before, after,
        "customer provisioning must not create database objects"
    );
    let wrong_users: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_stat_activity WHERE application_name=$1 AND usename<>$1",
    )
    .bind(&role)
    .fetch_one(owner.pool())
    .await
    .unwrap();
    assert_eq!(wrong_users, 0, "job pool must use the same runtime login");
    runtime.stop_accounting().await.unwrap();
    drop((a, b, tenants, runtime));
    tokio::time::timeout(Duration::from_secs(5), pool.close())
        .await
        .unwrap();
    // Keep the isolated role/database with the other experiment evidence.
}

#[tokio::test]
async fn one_thousand_customer_wallets_share_database_objects() {
    let Some(url) = oxsum_testkit::suite_db_url("cala_shared_storage") else {
        return;
    };
    let db = Db::connect(&url, 8).await.unwrap();
    db.migrate().await.unwrap();
    let tenants = Tenants::for_database(&db);
    let mut tenant_ids = Vec::with_capacity(1_000);
    let mut expected_catalog = None;

    for customer_count in 1..=1_000 {
        let tenant = customer(&db).await;
        let wallet = tenants.get(&tenant).await.unwrap();
        wallet
            .top_up("structural-funding", 1, date!(2026 - 11 - 01))
            .await
            .unwrap();
        drop(wallet);
        tenant_ids.push(tenant);

        if [10, 100, 1_000].contains(&customer_count) {
            let catalog = catalog_object_counts(&db).await;
            eprintln!("shared storage at {customer_count} customers: {catalog}");
            if let Some(expected) = &expected_catalog {
                assert_eq!(
                    &catalog, expected,
                    "database objects must stay constant after {customer_count} customers"
                );
            } else {
                expected_catalog = Some(catalog.clone());
            }

            let mapped_customers: i64 = sqlx::query_scalar(
                "SELECT count(DISTINCT a.customer_id) \
                 FROM oxsum.accounting_accounts a \
                 JOIN oxsum.organizations o ON o.organization_id=a.customer_id \
                 WHERE o.tenant_id = ANY($1)",
            )
            .bind(&tenant_ids)
            .fetch_one(db.pool())
            .await
            .unwrap();
            assert_eq!(
                mapped_customers, customer_count as i64,
                "all customers must have rows in the shared account mapping table"
            );
        }
    }
}

#[tokio::test]
async fn incompatible_startup_fails_before_listeners_or_jobs() {
    let Some((db, _url)) = world("cala_incompatible_startup").await else {
        return;
    };
    sqlx::query("UPDATE oxsum.accounting_runtime SET readiness='closed'")
        .execute(db.pool())
        .await
        .unwrap();
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM public.jobs")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert!(db.start_accounting().await.is_err());
    assert_eq!(
        before,
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM public.jobs")
            .fetch_one(db.pool())
            .await
            .unwrap()
    );
    sqlx::query("UPDATE oxsum.accounting_runtime SET readiness='ready'")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::raw_sql("CREATE SCHEMA ledger_incompatible_fixture")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(db.start_accounting().await.is_err());
    assert!(db.migrate().await.is_err());
    assert_eq!(
        before,
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM public.jobs")
            .fetch_one(db.pool())
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn restore_preserves_actual_balances_sources_pending_holds_and_proof_roots() {
    let Some((db, url)) = world("cala_restore_source").await else {
        return;
    };
    let tenant = customer(&db).await;
    let wallet = Wallet::open(db.pool().clone(), &tenant).await.unwrap();
    wallet
        .top_up("original-funding", 100, date!(2026 - 10 - 01))
        .await
        .unwrap();
    wallet
        .hold("settled-hold", "first", 80, date!(2026 - 10 - 01))
        .await
        .unwrap();
    wallet
        .settle("settled-hold", "first closure", 30, date!(2026 - 10 - 01))
        .await
        .unwrap();
    wallet.close_month(date!(2026 - 10 - 01)).await.unwrap();
    wallet
        .hold(
            "pending-hold",
            "retained reservation",
            20,
            date!(2026 - 11 - 01),
        )
        .await
        .unwrap();
    let organization = Uuid::parse_str(&tenant).unwrap();
    let (pending_operation, _) = db
        .insert_operation(&crate::NewOperation {
            operation_id: Uuid::new_v4(),
            organization_id: organization,
            key_id: None,
            surface: "chat".into(),
            fingerprint: format!("restore:{}", Uuid::new_v4()),
            bound_minor: 20,
            model: "restore-model".into(),
            channel: Some("restore-channel".into()),
            customer_id: None,
            terms_version: Some(1),
        })
        .await
        .unwrap();
    db.bind_hold(
        pending_operation.operation_id,
        "pending-hold",
        "restore-worker",
    )
    .await
    .unwrap();
    db.note_open_hold(&crate::OpenHold {
        hold_key: "pending-hold".into(),
        tenant_id: tenant.clone(),
        request_id: pending_operation.operation_id.to_string(),
        model: "restore-model".into(),
        channel: "restore-channel".into(),
        price_version: 1,
        input_price: 1_000_000,
        output_price: 0,
        freeze_minor: 20,
        key_id: None,
        mandate_id: None,
        end_user: None,
        service_tier: None,
        tags: Default::default(),
        sweep_attempts: 0,
        last_error: None,
        dead_at: None,
    })
    .await
    .unwrap();
    let original_head = head(&db, &tenant).await;
    let export =
        serde_json::to_vec(&wallet.period_export("2026-10").await.unwrap().unwrap()).unwrap();
    let source: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(db.pool())
        .await
        .unwrap();
    let target = format!("oxsum_cala_restore_{}", Uuid::new_v4().simple());
    let folder = std::env::var_os("OXSUM_CALA_RESTORE_EVIDENCE_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("oxsum-cala-restore-evidence"));
    std::fs::create_dir_all(&folder).unwrap();
    let backup_directory = folder.join(&target);
    let result = Command::new("python3")
        .arg(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../scripts/backup_restore.py"),
        )
        .args([
            "drill",
            "--container",
            &test_container(),
            "--database",
            &source,
        ])
        .arg(&backup_directory)
        .arg(&target)
        .env_remove("DATABASE_URL")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let manifest_path = std::fs::read_dir(&backup_directory)
        .unwrap()
        .map(|file| file.unwrap().path())
        .find(|path| path.to_string_lossy().ends_with(".manifest.json"))
        .unwrap();
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(manifest_path).unwrap()).unwrap();
    assert_eq!(manifest["formatVersion"], 3);
    assert_eq!(manifest["counts"]["ledgerSchemas"], 0);
    assert!(
        manifest["accounting"]["evidenceRootsSha256"]
            .as_str()
            .is_some()
    );
    let mut restored_url: url::Url = url.parse().unwrap();
    restored_url.set_path(&target);
    let restored = Db::connect(restored_url.as_str(), 6).await.unwrap();
    restored.start_accounting().await.unwrap();
    let copy = Wallet::open_existing(restored.pool().clone(), &tenant)
        .await
        .unwrap();
    assert_eq!(head(&restored, &tenant).await, original_head);
    assert_eq!(copy.available().await.unwrap(), 50);
    assert_eq!(copy.reserved().await.unwrap(), 20);
    assert_eq!(
        serde_json::to_vec(&copy.period_export("2026-10").await.unwrap().unwrap()).unwrap(),
        export
    );
    assert!(
        !copy
            .top_up("original-funding", 100, date!(2026 - 10 - 01))
            .await
            .unwrap()
            .is_new
    );
    assert_eq!(
        restored
            .operation(organization, pending_operation.operation_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        crate::OperationState::Leased
    );
    assert!(restored.open_hold("pending-hold").await.unwrap().is_some());
    let mut closure = FinancialOp::for_customer(restored.pool(), organization)
        .await
        .unwrap();
    copy.settle_in(
        &mut closure,
        "pending-hold",
        "recovered closure",
        10,
        date!(2026 - 11 - 01),
    )
    .await
    .unwrap();
    assert_eq!(
        restored
            .settle_operation_in(
                &mut closure,
                pending_operation.operation_id,
                "restore-worker",
                crate::OperationState::Succeeded,
                10,
                "usage"
            )
            .await
            .unwrap(),
        crate::OperationSettle::Settled
    );
    restored
        .clear_open_hold_in(&mut closure, "pending-hold")
        .await
        .unwrap();
    closure.commit().await.unwrap();
    assert_eq!(
        restored
            .operation(organization, pending_operation.operation_id)
            .await
            .unwrap()
            .unwrap()
            .charged_minor,
        Some(10)
    );
    assert!(restored.open_hold("pending-hold").await.unwrap().is_none());
    assert_eq!(
        db.operation(organization, pending_operation.operation_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        crate::OperationState::Leased
    );
    assert!(db.open_hold("pending-hold").await.unwrap().is_some());
    assert_eq!(copy.available().await.unwrap(), 60);
    assert_eq!(copy.reserved().await.unwrap(), 0);
    assert_eq!(
        wallet.reserved().await.unwrap(),
        20,
        "restore does not alter original history"
    );
    std::fs::write(folder.join(format!("{target}.json")),serde_json::to_vec_pretty(&serde_json::json!({
        "sourceDatabase":source,"targetDatabase":target,"retained":true,"head":original_head,
        "sourceAvailable":50,"sourceReserved":20,"restoredAfterClosure":60,"proofExportIdentical":true,"operationClosureRestored":true,
    })).unwrap()).unwrap();
    restored.stop_accounting().await.unwrap();
}

#[tokio::test]
async fn cold_customer_open_does_not_block_another_customer_registry_lookup() {
    let Some((db, _)) = world("cala_registry_lookup").await else {
        return;
    };
    db.start_accounting().await.unwrap();
    let first = customer(&db).await;
    let second = customer(&db).await;
    let tenants = Tenants::for_database(&db);
    let mut blocker = FinancialOp::begin(db.pool()).await.unwrap();
    let scope = AccountingScope::for_tenant_in(blocker.connection(), &first)
        .await
        .unwrap();
    blocker.lock_customer(scope).await.unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(blocker.connection())
        .await
        .unwrap();
    let registry = tenants.clone();
    let blocked_tenant = first.clone();
    let opening = tokio::spawn(async move { registry.get(&blocked_tenant).await });
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let waiting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)))")
                .bind(pid).fetch_one(db.pool()).await.unwrap();
            if waiting { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    let other = tokio::time::timeout(Duration::from_secs(2), tenants.get(&second))
        .await
        .unwrap()
        .unwrap();
    other
        .top_up("independent", 100, date!(2026 - 10 - 01))
        .await
        .unwrap();
    assert_eq!(other.available().await.unwrap(), 100);
    assert!(!opening.is_finished());
    blocker.rollback().await.unwrap();
    let opened = opening.await.unwrap().unwrap();
    assert!(std::sync::Arc::ptr_eq(
        &opened,
        &tenants.get(&first).await.unwrap()
    ));
    db.stop_accounting().await.unwrap();
}

#[tokio::test]
async fn actual_cala_bill_exports_for_the_packed_offline_consumer() {
    let Some((db, _)) = world("cala_packed_consumer").await else {
        return;
    };
    let tenant = customer(&db).await;
    let wallet = Wallet::open(db.pool().clone(), &tenant).await.unwrap();
    let legacy: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../examples/verify-consumer/fixtures/settlement-bundle.json"
    ))
    .unwrap();
    let price_row: serde_json::Value =
        serde_json::from_str(legacy["price"]["row"].as_str().unwrap()).unwrap();
    db.set_channel(
        "mock",
        "http://127.0.0.1:9/unused",
        "fixture",
        "openai",
        &crate::SecretKey::from_bytes([11; 32]),
    )
    .await
    .unwrap();
    db.append_price(
        "mock",
        "mock-a",
        serde_json::from_value(price_row["price"].clone()).unwrap(),
        100,
    )
    .await
    .unwrap();
    let key = crate::heads::signing_key([42; 32]).unwrap();
    let on = date!(2026 - 10 - 01);
    wallet.top_up("opening", 10_000, on).await.unwrap();
    let held = wallet.signed_head(&key).await.unwrap();
    wallet
        .hold("consumer-hold", "fixture bound", 3000, on)
        .await
        .unwrap();
    let receipt = wallet
        .settle(
            "consumer-hold",
            legacy["entry"]["description"].as_str().unwrap(),
            316,
            on,
        )
        .await
        .unwrap();
    let bundle = wallet
        .receipt_proof(receipt.entry_id, Some(&key))
        .await
        .unwrap()
        .unwrap();
    let bytes = serde_json::to_string(&bundle).unwrap();
    assert!(oxsum_verify::verify_bundle(&bytes, &receipt.content_hash).unwrap());
    let signed = wallet.signed_head(&key).await.unwrap();
    let consistency = wallet.consistency(held.head.size, &key).await.unwrap();
    if let Some(folder) = std::env::var_os("OXSUM_CALA_CONSUMER_FIXTURE_DIR") {
        let folder = std::path::PathBuf::from(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let publication = serde_json::json!({"keyName":signed.key.name,"publicKey":hex(&signed.key.public_key),"keyHash":hex(&signed.key.key_hash)});
        for (name, value) in [
            (
                "manifest.json",
                serde_json::json!({"entryId":receipt.entry_id,"contentHash":receipt.content_hash,
                "origin":signed.origin,"headSize":signed.head.size,"headRoot":signed.head.root,"priceVersion":1,"organizationId":tenant}),
            ),
            (
                "settlement-bundle.json",
                serde_json::to_value(&bundle).unwrap(),
            ),
            ("operator-key.json", publication.clone()),
            (
                "signed-head.json",
                serde_json::json!({"note":signed.note,"origin":signed.origin,"size":signed.head.size,"root":signed.head.root,
                "keyName":publication["keyName"],"publicKey":publication["publicKey"],"keyHash":publication["keyHash"]}),
            ),
            ("held-head.json", serde_json::to_value(held.head).unwrap()),
            (
                "consistency.json",
                serde_json::json!({"note":consistency.signed.note,"oldHead":consistency.old_head,"head":consistency.signed.head,
                "keyName":publication["keyName"],"publicKey":publication["publicKey"],"keyHash":publication["keyHash"],
                "proof":{"oldSize":consistency.proof.old_size,"newSize":consistency.proof.new_size,"path":consistency.proof.path}}),
            ),
            ("checkpoint.json", serde_json::json!({"data":null})),
        ] {
            let mut out = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(folder.join(name))
                .unwrap();
            out.write_all(&serde_json::to_vec_pretty(&value).unwrap())
                .unwrap();
        }
    }
    db.record_usage(&crate::UsageRow {
        request_id: "consumer-evidence-source".into(),
        tenant_id: tenant.clone(),
        key_id: None,
        mandate_id: None,
        model: "mock-a".into(),
        channel: "mock".into(),
        price_version: 1,
        kind: crate::SettlementKind::Usage,
        entry_id: *receipt.entry_id.as_uuid(),
        status: "settled".into(),
        failure_reason: None,
        usage: crate::UsageRecord::tokens(116, 100).unwrap(),
        counts: crate::CountsProvenance::Provider {
            input: 116,
            output: 100,
        },
        charged_minor: 316,
        freeze_minor: 3000,
        upstream_cost_minor: None,
        cost_basis: crate::CostBasis::Missing,
        upstream_attempts: 1,
    })
    .await
    .unwrap();
    let organization = Uuid::parse_str(&tenant).unwrap();
    let exported = db
        .mint_period_evidence(&wallet, organization, &tenant, on, on, false, Some(&key))
        .await
        .unwrap();
    let bytes = db
        .evidence_bundle_json(exported.bundle_id)
        .await
        .unwrap()
        .unwrap();
    let public_hex = hex(&signed.key.public_key);
    let key_hash = hex(&signed.key.key_hash);
    let published = oxsum_verify::PublishedKey::new(&signed.key.name, &public_hex, &key_hash);
    oxsum_verify::verify_evidence_bundle(
        &String::from_utf8(bytes.clone()).unwrap(),
        &signed.origin,
        &organization.to_string(),
        Some(&published),
    )
    .unwrap();
    if let Some(folder) = std::env::var_os("OXSUM_CALA_EVIDENCE_FIXTURE_DIR") {
        let folder = std::path::PathBuf::from(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let manifest = serde_json::json!({"bundleId":exported.bundle_id,"organizationId":organization,"origin":signed.origin});
        let public = serde_json::json!({"keyName":signed.key.name,"publicKey":hex(&signed.key.public_key),"keyHash":hex(&signed.key.key_hash)});
        for (name, data) in [
            ("evidence-bundle.json", bytes),
            (
                "evidence-manifest.json",
                serde_json::to_vec_pretty(&manifest).unwrap(),
            ),
            (
                "evidence-operator-key.json",
                serde_json::to_vec_pretty(&public).unwrap(),
            ),
        ] {
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(folder.join(name))
                .unwrap()
                .write_all(&data)
                .unwrap();
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
