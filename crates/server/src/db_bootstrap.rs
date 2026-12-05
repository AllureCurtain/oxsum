//! Explicit deployment commands, separate from the DML-only serving lifecycle.

use oxsum_core::Db;
use reqwest::Url;

type Error = Box<dyn std::error::Error>;

/// Prefer the restricted login whenever a command uses runtime data access.
pub(crate) fn runtime_database_url() -> Result<String, Error> {
    match std::env::var("OXSUM_RUNTIME_DATABASE_URL")
        .ok()
        .filter(|value| !value.is_empty())
    {
        Some(url) => Ok(url),
        None => Ok(super::required_env("DATABASE_URL")?),
    }
}

/// Handle deployment commands before constructing providers or serving workers.
pub(crate) async fn run(args: &[String]) -> Result<bool, Error> {
    match args.first().map(String::as_str) {
        Some("--migrate-only") => {
            if args.len() > 2
                || args
                    .get(1)
                    .is_some_and(|arg| arg != "--provision-runtime-role")
            {
                return Err("usage: oxsum --migrate-only [--provision-runtime-role]".into());
            }
            let role = if args.len() == 2 {
                Some(RuntimeRole::from_env()?)
            } else {
                None
            };
            let db =
                Db::connect(&super::required_env("DATABASE_URL")?, super::pool_size()?).await?;
            db.migrate().await?;
            if let Some(role) = role {
                role.provision(&db).await?;
            }
            println!("schema migrated to {}", Db::latest_schema_version());
            Ok(true)
        }
        Some("setup-link") => {
            let email = match args {
                [_, flag, email] if flag == "--email" => email.clone(),
                [_] => super::required_env("OXSUM_OWNER_EMAIL")?,
                _ => return Err("usage: oxsum setup-link [--email owner@example.com]".into()),
            };
            let origin = public_url()?;
            let db = Db::connect(&runtime_database_url()?, super::pool_size()?).await?;
            if db.applied_schema_version().await?.as_deref() != Some(Db::latest_schema_version()) {
                return Err("database schema is not current; run --migrate-only first".into());
            }
            print_link(&db, &email, &origin, false).await?;
            Ok(true)
        }
        _ if args.iter().any(|arg| arg == "--provision-runtime-role") => {
            Err("--provision-runtime-role is only permitted with --migrate-only".into())
        }
        _ => Ok(false),
    }
}

struct RuntimeRole {
    name: String,
    password: String,
}

impl RuntimeRole {
    fn from_env() -> Result<Self, Error> {
        let name =
            std::env::var("OXSUM_RUNTIME_DB_USER").unwrap_or_else(|_| "oxsum_runtime".into());
        if !valid_identifier(&name) {
            return Err("OXSUM_RUNTIME_DB_USER must match [a-z_][a-z0-9_]{0,62}".into());
        }
        let password = super::required_env("OXSUM_RUNTIME_DB_PASSWORD")?;
        if password.is_empty() || password.contains('\0') {
            return Err("OXSUM_RUNTIME_DB_PASSWORD must be nonempty without NUL bytes".into());
        }
        Ok(Self { name, password })
    }

    async fn provision(&self, db: &Db) -> Result<(), Error> {
        let mut tx = db.pool().begin().await?;
        // Serialize provisioning within this deployment database.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("oxsum:runtime-role:{}", self.name))
            .execute(&mut *tx)
            .await?;
        sqlx::query("SELECT set_config('oxsum.grant_runtime_role', $1, true), set_config('oxsum.runtime_password', $2, true)")
            .bind(&self.name).bind(&self.password).execute(&mut *tx).await?;
        // Values are bound above; only PostgreSQL format(%I/%L) emits DDL.
        // Refuse to repurpose a privileged login or the migration owner.
        sqlx::raw_sql("DO $$ DECLARE role_name text := current_setting('oxsum.grant_runtime_role'); BEGIN
            IF role_name = current_user OR EXISTS (SELECT 1 FROM pg_roles WHERE rolname=role_name AND
                (rolsuper OR rolcreatedb OR rolcreaterole OR rolbypassrls OR rolreplication)) THEN
                RAISE EXCEPTION 'refusing to repurpose a privileged runtime role';
            END IF;
            IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname=role_name) THEN
                EXECUTE format('CREATE ROLE %I', role_name);
            END IF;
            EXECUTE format('ALTER ROLE %I LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOBYPASSRLS NOREPLICATION PASSWORD %L',
                role_name, current_setting('oxsum.runtime_password'));
        END $$;")
            .execute(&mut *tx).await?;
        let grants = include_str!("../../../scripts/accounting-runtime-role.sql");
        let start = grants.find("DO $$").ok_or("missing runtime grant policy")?;
        let end = grants
            .find("RESET oxsum.grant_runtime_role;")
            .ok_or("missing runtime grant boundary")?;
        sqlx::raw_sql(&grants[start..end]).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
}

fn valid_identifier(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name.bytes().enumerate().all(|(index, byte)| {
            byte == b'_' || byte.is_ascii_lowercase() || (index > 0 && byte.is_ascii_digit())
        })
}

fn public_url() -> Result<Url, Error> {
    let url = Url::parse(&super::required_env("OXSUM_PUBLIC_URL")?)?;
    if !matches!(url.scheme(), "https" | "http")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err("OXSUM_PUBLIC_URL must be an http(s) origin without credentials, path, query or fragment".into());
    }
    Ok(url)
}

async fn print_link(db: &Db, email: &str, origin: &Url, automatic: bool) -> Result<(), Error> {
    if let Some(invitation) = db.mint_business_setup_link(email, automatic).await?
        && let Some(token) = invitation.token
    {
        let mut link = origin.join("app/setup")?;
        link.set_fragment(Some(&format!("token={token}")));
        println!("Owner setup link (single use, expires in 15 minutes): {link}");
        println!("Use the invited email address and explicitly accept ownership in the browser.");
    }
    Ok(())
}

/// Emit the first setup invitation once, using explicit deployment email intent.
pub(crate) async fn auto_setup_link(db: &Db) -> Result<(), Error> {
    match std::env::var("OXSUM_AUTO_SETUP_LINK").as_deref() {
        Ok("false" | "0") => return Ok(()),
        Ok("true" | "1") | Err(_) => {}
        _ => return Err("OXSUM_AUTO_SETUP_LINK must be true, false, 1 or 0".into()),
    }
    if let Ok(email) = std::env::var("OXSUM_OWNER_EMAIL")
        && !email.is_empty()
    {
        print_link(db, &email, &public_url()?, true).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_identifiers_are_strict() {
        for name in ["oxsum_runtime", "_runtime", "r1", &"a".repeat(63)] {
            assert!(valid_identifier(name));
        }
        for name in [
            "",
            "1role",
            "Role",
            "a-b",
            "role;DROP",
            "é",
            &"a".repeat(64),
        ] {
            assert!(!valid_identifier(name));
        }
    }
}
