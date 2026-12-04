//! Transactional reads and deployment-only protection policy writes.

use sqlx::Row;
use uuid::Uuid;

use super::{GatewayConfigPolicy, GatewayConfigSnapshot, GatewayFallback, GatewayRoute};
use crate::{Db, WalletError};

impl Db {
    /// Read channels, aliases, credentials, routing and limits from one committed snapshot.
    /// No accounting runtime or customer data is needed to compile deployment configuration.
    pub async fn gateway_config_snapshot(&self) -> Result<GatewayConfigSnapshot, WalletError> {
        let mut tx = self.pool().begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await?;
        let business_id: Uuid =
            sqlx::query_scalar("SELECT business_id FROM oxsum.businesses WHERE singleton")
                .fetch_one(&mut *tx)
                .await?;
        let rows = sqlx::query(
            "WITH latest AS (SELECT DISTINCT ON (channel_id,model) * \
                FROM oxsum.channel_prices ORDER BY channel_id,model,version DESC), \
             names AS ( \
                SELECT p.channel_id,p.model AS public_model,p.model AS upstream_model, \
                    p.model AS price_model FROM latest p \
                WHERE NOT EXISTS(SELECT 1 FROM oxsum.model_aliases a WHERE a.alias=p.model) \
                UNION ALL SELECT a.channel_id,a.alias,a.upstream_model, \
                    CASE WHEN EXISTS(SELECT 1 FROM latest p WHERE p.channel_id=a.channel_id \
                        AND p.model=a.alias) THEN a.alias ELSE a.upstream_model END \
                FROM oxsum.model_aliases a) \
             SELECT c.channel_id,c.protocol,c.base_url,c.settings,n.public_model, \
                n.upstream_model,p.weight,cr.api_key_sealed,cr.credential_id \
             FROM names n JOIN latest p ON p.channel_id=n.channel_id AND p.model=n.price_model \
             JOIN oxsum.channels c ON c.channel_id=n.channel_id \
             JOIN LATERAL (SELECT api_key_sealed,credential_id FROM oxsum.channel_credentials \
                WHERE channel_id=c.channel_id AND status='active' \
                AND (cooldown_until IS NULL OR cooldown_until<=CURRENT_TIMESTAMP) \
                ORDER BY position,credential_id) cr ON true \
             WHERE c.business_id=$1 AND c.protocol IN ('openai','anthropic','gemini','bedrock','vertex','azure') \
             ORDER BY n.public_model,c.channel_id,n.upstream_model",
        )
        .bind(business_id)
        .fetch_all(&mut *tx)
        .await?;
        let routes = rows
            .iter()
            .map(|row| {
                Ok(GatewayRoute {
                    public_model: row.try_get("public_model")?,
                    upstream_model: row.try_get("upstream_model")?,
                    channel_id: row.try_get("channel_id")?,
                    credential_id: row.try_get("credential_id")?,
                    protocol: row.try_get("protocol")?,
                    base_url: row.try_get("base_url")?,
                    api_key_sealed: row.try_get("api_key_sealed")?,
                    settings: row.try_get("settings")?,
                    weight: u32::try_from(row.try_get::<i32, _>("weight")?).map_err(|_| {
                        WalletError::InvalidInput("invalid gateway route weight".into())
                    })?,
                })
            })
            .collect::<Result<Vec<_>, WalletError>>()?;
        let fallbacks = sqlx::query(
            "SELECT model,fallback_model FROM oxsum.model_fallbacks \
             WHERE business_id=$1 ORDER BY model,position",
        )
        .bind(business_id)
        .fetch_all(&mut *tx)
        .await?
        .iter()
        .map(|row| {
            Ok(GatewayFallback {
                model: row.try_get("model")?,
                fallback_model: row.try_get("fallback_model")?,
            })
        })
        .collect::<Result<Vec<_>, WalletError>>()?;
        let policy = sqlx::query(
            "SELECT consecutive_failures,eviction_seconds,requests_per_minute,tokens_per_minute \
             FROM oxsum.gateway_config_policy WHERE business_id=$1",
        )
        .bind(business_id)
        .fetch_optional(&mut *tx)
        .await?;
        let policy = if let Some(row) = policy {
            let limit = |name| -> Result<Option<u32>, WalletError> {
                row.try_get::<Option<i64>, _>(name)?
                    .map(|n| {
                        u32::try_from(n)
                            .map_err(|_| WalletError::InvalidInput("invalid gateway limit".into()))
                    })
                    .transpose()
            };
            GatewayConfigPolicy {
                consecutive_failures: row.try_get::<i32, _>("consecutive_failures")? as u32,
                eviction_seconds: row.try_get::<i32, _>("eviction_seconds")? as u32,
                requests_per_minute: limit("requests_per_minute")?,
                tokens_per_minute: limit("tokens_per_minute")?,
            }
        } else {
            GatewayConfigPolicy::default()
        };
        policy.validate()?;
        tx.commit().await?;
        Ok(GatewayConfigSnapshot {
            business_id,
            routes,
            fallbacks,
            policy,
        })
    }

    /// Set deployment protection limits. This internal method exposes no customer API.
    /// Phase 3 will add authorized operator governance; deployments may use reviewed SQL.
    pub async fn set_gateway_config_policy(
        &self,
        policy: &GatewayConfigPolicy,
    ) -> Result<(), WalletError> {
        policy.validate()?;
        sqlx::query(
            "INSERT INTO oxsum.gateway_config_policy \
             (consecutive_failures,eviction_seconds,requests_per_minute,tokens_per_minute) \
             VALUES($1,$2,$3,$4) ON CONFLICT(business_id) DO UPDATE SET \
             consecutive_failures=EXCLUDED.consecutive_failures,eviction_seconds=EXCLUDED.eviction_seconds, \
             requests_per_minute=EXCLUDED.requests_per_minute,tokens_per_minute=EXCLUDED.tokens_per_minute",
        ).bind(policy.consecutive_failures as i32).bind(policy.eviction_seconds as i32)
            .bind(policy.requests_per_minute.map(i64::from)).bind(policy.tokens_per_minute.map(i64::from))
            .execute(self.pool()).await?;
        Ok(())
    }
}
