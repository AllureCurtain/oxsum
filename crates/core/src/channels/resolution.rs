//! Resolution for channels.

use super::prices;
use super::secrets::SecretKey;
use super::types::Serving;
use crate::db::Db;
use crate::error::WalletError;
use crate::pools::PoolCredential;
use sqlx::Row;
use uuid::Uuid;

// SECTION resolution
impl Db {
    /// The channel's healthy credentials opened for one request: `active` and
    /// past any cool-down, each sealed record unsealed under `key` — the pool
    /// the gateway's pick walks. Empty when every credential sits out.
    pub(super) async fn open_pool(
        connection: &mut sqlx::PgConnection,
        channel_id: Uuid,
        key: &SecretKey,
    ) -> Result<Vec<PoolCredential>, WalletError> {
        crate::pools::healthy_credentials(connection, channel_id)
            .await?
            .into_iter()
            .map(|(credential_id, sealed, position, last_used_at)| {
                Ok(PoolCredential {
                    credential_id,
                    api_key: key.open(&sealed)?,
                    position,
                    last_used_at,
                })
            })
            .collect()
    }

    /// Resolve a public model to its permitted channels, pinning each alias target
    /// on its Serving. Each channel's alias price wins over its target price.
    /// The second tuple element preserves the legacy single-mapping summary;
    /// multiple mappings return None and callers must inspect each route.
    ///
    /// # Errors
    ///
    /// As [`servings`](Self::servings).
    pub async fn servings_named(
        &self,
        model: &str,
        key: &SecretKey,
    ) -> Result<(Vec<Serving>, Option<String>), WalletError> {
        self.servings_named_with_access(model, key, None).await
    }

    /// Resolve an admitted customer's route without opening excluded credentials.
    pub async fn servings_named_for_access(
        &self,
        model: &str,
        key: &SecretKey,
        access: &crate::ServingAccess,
    ) -> Result<(Vec<Serving>, Option<String>), WalletError> {
        self.servings_named_with_access(model, key, Some(access))
            .await
    }

    pub(super) async fn servings_named_with_access(
        &self,
        model: &str,
        key: &SecretKey,
        access: Option<&crate::ServingAccess>,
    ) -> Result<(Vec<Serving>, Option<String>), WalletError> {
        if access.is_some_and(|scope| !scope.allows_model(model)) {
            return Ok((Vec::new(), None));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(tx.connection())
            .await?;
        let aliases: Vec<(Uuid, String, String)> = sqlx::query_as("SELECT c.channel_id,c.name,a.upstream_model FROM oxsum.model_aliases a JOIN oxsum.channels c USING(channel_id) WHERE a.alias=$1 ORDER BY c.name")
            .bind(model).fetch_all(tx.connection()).await?;
        if aliases.is_empty() {
            return Ok((
                Self::servings_in(tx.connection(), model, key, access).await?,
                None,
            ));
        }
        // The legacy summary is meaningful only for a single mapping. Routing
        // always uses the target attached to each Serving.
        let summary = (aliases.len() == 1).then(|| aliases[0].2.clone());
        let mut routes = Vec::new();
        for (channel_id, channel, upstream_model) in aliases {
            if access.is_some_and(|scope| {
                !scope.allows_path(model, Some(&upstream_model))
                    || !scope.allows_channel(channel_id)
            }) {
                continue;
            }
            let serving = match Self::serving_on(tx.connection(), &channel, model, key).await? {
                Some(serving) => Some(serving),
                None => Self::serving_on(tx.connection(), &channel, &upstream_model, key).await?,
            };
            if let Some(mut serving) = serving {
                serving.upstream_model = Some(upstream_model);
                routes.push(serving);
            }
        }
        Ok((routes, summary))
    }

    /// Serialize callers with the configuration lock before checking a new mapping.
    pub(crate) async fn check_alias_available(
        connection: &mut sqlx::PgConnection,
        channel: Uuid,
        alias: &str,
    ) -> Result<(), WalletError> {
        let claimed: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM oxsum.model_aliases a JOIN oxsum.channels owner ON owner.channel_id=a.channel_id JOIN oxsum.channels target ON target.channel_id=$2 WHERE a.alias=$1 AND (a.channel_id=$2 OR owner.business_id IS DISTINCT FROM target.business_id)) OR EXISTS(SELECT 1 FROM oxsum.channel_prices p WHERE p.model=$1 AND p.channel_id<>$2 AND NOT EXISTS(SELECT 1 FROM oxsum.model_aliases a WHERE a.alias=$1 AND a.channel_id=p.channel_id))")
            .bind(alias).bind(channel).fetch_one(connection).await?;
        if claimed {
            return Err(WalletError::Conflict(
                "alias name is already claimed by this channel, another Business or a direct model"
                    .into(),
            ));
        }
        Ok(())
    }

    /// One channel's current price for one name, as a [`Serving`] — the
    /// alias-path half of [`servings_named`](Self::servings_named): the route is
    /// pinned, the name is whichever price the alias rule resolved to.
    pub(super) async fn serving_on(
        connection: &mut sqlx::PgConnection,
        channel: &str,
        model: &str,
        key: &SecretKey,
    ) -> Result<Option<Serving>, WalletError> {
        let row = sqlx::query(
            "SELECT c.channel_id, c.name, c.base_url, c.protocol, c.settings, c.updated_at, p.version, p.weight, \
                    p.input_price_per_million, p.output_price_per_million, p.max_output_tokens, \
                    p.cache_read_price_per_million, p.cache_write_5m_price_per_million, \
                    p.cache_write_1h_price_per_million, p.reasoning_price_per_million, \
                    p.cost_per_request, p.mode, p.upstream_prices, p.media_terms, p.rules \
             FROM (SELECT p.*, row_number() OVER (ORDER BY version DESC) AS rank \
                   FROM oxsum.channel_prices p \
                   JOIN oxsum.channels c0 USING (channel_id) \
                   WHERE c0.name = $1 AND p.model = $2) p \
             JOIN oxsum.channels c ON c.name = $1 AND c.channel_id = p.channel_id \
             WHERE rank = 1",
        )
        .bind(channel)
        .bind(model)
        .fetch_optional(&mut *connection)
        .await?;
        match row {
            Some(row) => {
                let channel_id: Uuid = row.try_get("channel_id")?;
                Ok(Some(Serving {
                    channel: row.try_get("name")?,
                    channel_id,
                    upstream_model: None,
                    base_url: row.try_get("base_url")?,
                    protocol: row.try_get("protocol")?,
                    credentials: Self::open_pool(connection, channel_id, key).await?,
                    credential_configuration: Self::pool_fingerprint(connection, channel_id, key)
                        .await?,
                    settings: row.try_get("settings")?,
                    configuration_updated_at: row.try_get("updated_at")?,
                    version: i64::from(row.try_get::<i32, _>("version")?),
                    weight: i64::from(row.try_get::<i32, _>("weight")?),
                    price: prices::price_from_row(&row)?,
                }))
            }
            None => Ok(None),
        }
    }
}
