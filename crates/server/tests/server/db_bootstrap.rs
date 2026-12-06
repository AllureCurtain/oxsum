//! Actual deployment CLI privilege and initial-owner contracts.

use std::process::{Command, Output};

use oxsum_core::{BusinessSetupRegistrationRequest, Db};
use reqwest::Url;
use sqlx::Row;
use uuid::Uuid;

#[path = "../support/binary.rs"]
mod binary;

fn command(database: &str) -> Command {
    let mut command = binary::oxsum();
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("DATABASE_URL", database)
        .current_dir(std::env::temp_dir());
    command
}

fn success(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn migration_provisions_only_restricted_runtime_access() {
    let database = oxsum_testkit::suite_db!();
    let role = format!("oxsum_runtime_test_{}", Uuid::new_v4().simple());
    // Quotes and backslashes exercise server-side SQL literal quoting.
    let password = "private'fixture\\password";
    for _ in 0..2 {
        let output = command(&database)
            .args(["--migrate-only", "--provision-runtime-role"])
            .env("OXSUM_RUNTIME_DB_USER", &role)
            .env("OXSUM_RUNTIME_DB_PASSWORD", password)
            .output()
            .unwrap();
        success(&output);
        assert!(!String::from_utf8_lossy(&output.stdout).contains(password));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(password));
    }
    let owner = Db::connect(&database, 5).await.unwrap();
    let row = sqlx::query("SELECT rolsuper,rolcreatedb,rolcreaterole,rolinherit,rolbypassrls,rolreplication FROM pg_roles WHERE rolname=$1")
        .bind(&role).fetch_one(owner.pool()).await.unwrap();
    for flag in [
        "rolsuper",
        "rolcreatedb",
        "rolcreaterole",
        "rolinherit",
        "rolbypassrls",
        "rolreplication",
    ] {
        assert!(!row.get::<bool, _>(flag));
    }
    let mut runtime_url = Url::parse(&database).unwrap();
    runtime_url.set_username(&role).unwrap();
    runtime_url.set_password(Some(password)).unwrap();
    let runtime = Db::connect(runtime_url.as_str(), 5).await.unwrap();
    runtime.start_accounting().await.unwrap();
    let mut transaction = runtime.pool().begin().await.unwrap();
    sqlx::query("UPDATE oxsum.businesses SET name='Runtime fixture' WHERE singleton")
        .execute(&mut *transaction)
        .await
        .unwrap();
    for table in [
        "oxsum.jobs",
        "oxsum.payment_outbox",
        "public.cala_accounts",
        "public.cala_entries",
    ] {
        for privilege in ["SELECT", "INSERT", "UPDATE", "DELETE"] {
            let allowed: bool =
                sqlx::query_scalar("SELECT has_table_privilege(current_user,$1,$2)")
                    .bind(table)
                    .bind(privilege)
                    .fetch_one(&mut *transaction)
                    .await
                    .unwrap();
            assert!(allowed, "{table}: {privilege}");
        }
    }
    transaction.rollback().await.unwrap();
    for statement in [
        "CREATE TABLE public.runtime_forbidden(id integer)",
        "CREATE TABLE oxsum.runtime_forbidden(id integer)",
        "CREATE SCHEMA runtime_forbidden",
        "UPDATE oxsum.accounting_runtime SET readiness='closed'",
        "DELETE FROM public.cala_tx_templates",
    ] {
        assert!(
            sqlx::raw_sql(sqlx::AssertSqlSafe(statement.to_owned()))
                .execute(runtime.pool())
                .await
                .is_err()
        );
    }
    let refused = command(&database)
        .arg("--provision-runtime-role")
        .output()
        .unwrap();
    assert!(!refused.status.success());
    let refused = command(&database)
        .args(["--migrate-only", "--provision-runtime-role"])
        .env("OXSUM_RUNTIME_DB_USER", "bad;role")
        .env("OXSUM_RUNTIME_DB_PASSWORD", password)
        .output()
        .unwrap();
    assert!(!refused.status.success());
    runtime.stop_accounting().await.unwrap();
    let pool = runtime.pool().clone();
    drop(runtime);
    tokio::time::timeout(std::time::Duration::from_secs(5), pool.close())
        .await
        .unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP OWNED BY {role}; DROP ROLE {role}"
    )))
    .execute(owner.pool())
    .await
    .unwrap();
}

#[tokio::test]
async fn cli_setup_is_email_bound_fifteen_minutes_and_single_use() {
    let Some(database) = oxsum_testkit::suite_db_url("cli_setup_link") else {
        return;
    };
    success(&command(&database).arg("--migrate-only").output().unwrap());
    let output = command(&database)
        .args(["setup-link", "--email", "owner@example.com"])
        .env("OXSUM_PUBLIC_URL", "https://wallet.example.com")
        .output()
        .unwrap();
    success(&output);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let token = stdout
        .split("#token=")
        .nth(1)
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .to_owned();
    assert!(stdout.contains("https://wallet.example.com/app/setup#token=oxsetup-"));
    let db = Db::connect(&database, 5).await.unwrap();
    db.start_accounting().await.unwrap();
    let seconds: i64 = sqlx::query_scalar("SELECT extract(epoch from (expires_at-created_at))::bigint FROM oxsum.business_setup_tokens")
        .fetch_one(db.pool()).await.unwrap();
    assert_eq!(seconds, 900);
    let request = BusinessSetupRegistrationRequest {
        token,
        business_name: "CLI test business".into(),
        email: "other@example.com".into(),
        password: "Long private test password 123".into(),
    };
    assert!(db.register_business_owner(&request).await.is_err());
    let request = BusinessSetupRegistrationRequest {
        email: "owner@example.com".into(),
        ..request
    };
    db.register_business_owner(&request).await.unwrap();
    assert!(db.register_business_owner(&request).await.is_err());
    assert!(
        db.mint_business_setup_link("owner@example.com", true)
            .await
            .unwrap()
            .is_none()
    );
    let again = command(&database)
        .args(["setup-link", "--email", "owner@example.com"])
        .env("OXSUM_PUBLIC_URL", "https://wallet.example.com")
        .output()
        .unwrap();
    assert!(!again.status.success());
}

#[tokio::test]
async fn automatic_setup_issuance_survives_restarts_and_expiry() {
    let Some(database) = oxsum_testkit::suite_db_url("auto_setup_link") else {
        return;
    };
    let db = Db::connect(&database, 5).await.unwrap();
    db.migrate().await.unwrap();
    let first = db
        .mint_business_setup_link("owner@example.com", true)
        .await
        .unwrap()
        .unwrap();
    assert!(first.token.is_some());
    assert!(
        db.mint_business_setup_link("other@example.com", true)
            .await
            .unwrap()
            .is_none()
    );
    sqlx::query("UPDATE oxsum.business_setup_tokens SET expires_at=now()-interval '1 second'")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(
        db.mint_business_setup_link("owner@example.com", true)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        db.mint_business_setup_link("owner@example.com", false)
            .await
            .unwrap()
            .unwrap()
            .token
            .is_some()
    );
}

#[test]
fn public_origin_does_not_enable_mail_but_partial_mail_is_rejected() {
    let mut check = command("postgres://unused:unused@127.0.0.1/unused");
    check
        .arg("--check-config")
        .env("OXSUM_PUBLIC_URL", "https://wallet.example.com");
    success(&check.output().unwrap());
    let output = check
        .env("OXSUM_SMTP_URL", "smtp://127.0.0.1:1025")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("OXSUM_MAIL_FROM"));
}
