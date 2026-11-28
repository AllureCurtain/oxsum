//! Provision once through domain APIs; clone the closed template per repetition.
use super::support::{self, Result, Settings};
use oxsum_core::{
    BillingPolicyAccept, BillingPolicyPublish, BusinessSetupRegistrationRequest,
    BusinessSetupTokenRequest, Db, KeyConstraints, Price, SecretKey, SessionContext,
    SessionContextRequest, SetupAuthority, Tenants,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

#[derive(Clone, Deserialize, Serialize)]
pub struct Credential {
    pub id: Uuid,
    pub secret: String,
}
#[derive(Clone, Deserialize, Serialize)]
pub struct Account {
    pub id: Uuid,
    pub tenant: String,
    pub keys: Vec<Credential>,
}

pub async fn create_database(name: &str, template: Option<&str>) -> Result<()> {
    support::validate_database(name)?;
    let pool = sqlx::PgPool::connect(&support::database_url("postgres")?).await?;
    let query = if let Some(template) = template {
        support::validate_database(template)?;
        format!("CREATE DATABASE \"{name}\" TEMPLATE \"{template}\"")
    } else {
        format!("CREATE DATABASE \"{name}\"")
    };
    sqlx::query(&query).execute(&pool).await?;
    pool.close().await;
    Ok(())
}
pub async fn drop_database(name: &str) -> Result<()> {
    support::validate_database(name)?;
    let pool = sqlx::PgPool::connect(&support::database_url("postgres")?).await?;
    // Refuse an active database; never use FORCE on a colleague's measurement.
    sqlx::query(&format!("DROP DATABASE \"{name}\""))
        .execute(&pool)
        .await?;
    pool.close().await;
    Ok(())
}
pub async fn seed(cfg: &Settings) -> Result<()> {
    create_database(&cfg.template, None).await?;
    let db = Db::connect(&support::database_url(&cfg.template)?, cfg.pool).await?;
    db.migrate().await?;
    let token = db
        .mint_business_setup(
            SetupAuthority::Deployment,
            &BusinessSetupTokenRequest {
                idempotency_key: "baseline-owner".into(),
                owner_email: "baseline@example.test".into(),
            },
        )
        .await?;
    let owner = db
        .register_business_owner(&BusinessSetupRegistrationRequest {
            token: token.token.ok_or("setup token absent")?,
            business_name: "Baseline fixture".into(),
            email: "baseline@example.test".into(),
            password: "isolated baseline password".into(),
        })
        .await?
        .registration
        .ok_or("registration absent")?;
    let session = db
        .login(&owner.user.email, "isolated baseline password")
        .await?
        .into_session();
    db.switch_session_context(
        &session.token,
        &SessionContextRequest {
            idempotency_key: "baseline-business".into(),
            context: SessionContext::Business,
            organization_id: None,
        },
    )
    .await?;
    let policy = if cfg.profile == "reported" {
        Some(
            db.publish_billing_policy(
                &session.token,
                &BillingPolicyPublish {
                    idempotency_key: "baseline-policy".into(),
                    expected_version: 0,
                    implementation: "provider-reported-text-v2".into(),
                    evidence_window_secs: 900,
                    reason: "Explicit synthetic baseline acceptance".into(),
                },
            )
            .await?,
        )
    } else {
        None
    };
    let secret = SecretKey::from_bytes(support::SECRET);
    db.set_channel_pool_policy(
        "baseline",
        &format!("http://127.0.0.1:{}/v1", cfg.mock_port),
        Some(&["local-synthetic-provider-key".into()]),
        "openai",
        &secret,
        Some(&oxsum_core::ProviderDestinationPolicy {
            network: oxsum_core::ProviderNetwork::Internal,
            allowed_ips: vec![std::net::Ipv4Addr::LOCALHOST.into()],
        }),
    )
    .await?;
    let price: Price = serde_json::from_value(
        json!({"inputPricePerMillion":1_000_000,"outputPricePerMillion":1_000_000,
        "maxOutputTokens":64}),
    )?;
    db.append_price("baseline", support::MODEL, price, 100)
        .await?;
    db.set_tier("baseline", Some(100_000), Some(vec![support::MODEL.into()]))
        .await?;
    let tenants = Tenants::new(db.pool().clone());
    let mut accounts = Vec::with_capacity(cfg.customers);
    for index in 0..cfg.customers {
        let org = if index == 0 {
            owner.organization.clone()
        } else {
            db.create_team_organization(owner.user.id, &format!("Baseline {index}"))
                .await?
        };
        db.set_organization_tier(org.id, Some("baseline")).await?;
        let wallet = tenants.get(&org.tenant_id).await?;
        wallet
            .top_up(
                "baseline-opening",
                support::FUNDING,
                time::OffsetDateTime::now_utc().date(),
            )
            .await?;
        let mut keys = Vec::with_capacity(cfg.keys_each);
        for key_index in 0..cfg.keys_each {
            let constraints = KeyConstraints {
                spend_limit_minor: Some(support::FUNDING),
                model_allowlist: Some(vec![support::MODEL.into()]),
                requests_per_minute: Some(100_000),
                max_concurrent_holds: Some(2048),
                tokens_per_minute: Some(100_000_000),
                ..KeyConstraints::default()
            };
            if index == 0 && key_index == 0 {
                db.update_key_constraints(
                    org.id,
                    owner.api_key.key.id,
                    oxsum_core::KeyScope::All,
                    constraints,
                )
                .await?;
                keys.push(Credential {
                    id: owner.api_key.key.id,
                    secret: owner.api_key.secret.clone(),
                });
            } else {
                let key = db
                    .create_key(
                        org.id,
                        Some(format!("baseline-{key_index}")),
                        None,
                        Some(owner.user.id),
                        constraints,
                    )
                    .await?;
                keys.push(Credential {
                    id: key.key.id,
                    secret: key.secret,
                });
            }
        }
        if let Some(policy) = &policy {
            db.switch_session_context(
                &session.token,
                &SessionContextRequest {
                    idempotency_key: format!("baseline-customer-{index}"),
                    context: SessionContext::Customer,
                    organization_id: Some(org.id),
                },
            )
            .await?;
            let current = db.customer_billing_policy(&session.token).await?;
            db.accept_billing_policy(
                &session.token,
                &BillingPolicyAccept {
                    expected_organization_id: org.id,
                    idempotency_key: format!("baseline-accept-{index}"),
                    version: policy.version,
                    digest: policy.digest.clone(),
                    expected_acceptance_id: current.acceptance.map(|a| a.id),
                },
            )
            .await?;
        }
        accounts.push(Account {
            id: org.id,
            tenant: org.tenant_id,
            keys,
        });
        if (index + 1) % 100 == 0 {
            eprintln!("seeded {} / {} customers", index + 1, cfg.customers);
        }
    }
    support::write_json(&cfg.credentials, &accounts)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cfg.credentials, std::fs::Permissions::from_mode(0o600))?;
    }
    let settings:Vec<serde_json::Value>=sqlx::query_scalar("SELECT jsonb_build_object('name',name,'setting',setting,'unit',unit,'source',source) FROM pg_settings ORDER BY name").fetch_all(db.pool()).await?;
    support::write_json(&cfg.output.join("database-settings.json"), &settings)?;
    db.pool().close().await;
    Ok(())
}
