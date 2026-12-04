//! Catalog for channels.

use super::prices;
use super::secrets::SecretKey;
use super::types::{CatalogModel, Serving};
use crate::db::Db;
use crate::error::WalletError;
use sqlx::Row;
use uuid::Uuid;

// SECTION catalog
impl Db {
    /// What a request for this model may relay to and be charged by: every
    /// channel's current version of it, with the credentials opened.
    ///
    /// A model may be served by several channels (issue #168): the gateway
    /// walks the routes in [`route_order`], so this answers every candidate.
    /// The caller holds the plaintext credentials for the length of one
    /// request and the database never holds them at all.
    ///
    /// # Errors
    ///
    /// [`WalletError::Misconfigured`] when a stored credential does not open under `key`, which is
    /// a deployment that lost the key it wrote with rather than a caller's mistake.
    pub async fn servings(
        &self,
        model: &str,
        key: &SecretKey,
    ) -> Result<Vec<Serving>, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(tx.connection())
            .await?;
        Self::servings_in(tx.connection(), model, key, None).await
    }
    pub(super) async fn servings_in(
        connection: &mut sqlx::PgConnection,
        model: &str,
        key: &SecretKey,
        access: Option<&crate::ServingAccess>,
    ) -> Result<Vec<Serving>, WalletError> {
        let rows = sqlx::query(
            "SELECT c.channel_id, c.name, c.base_url, c.protocol, c.settings, c.updated_at, p.version, p.weight, \
                    p.input_price_per_million, p.output_price_per_million, p.max_output_tokens, \
                    p.cache_read_price_per_million, p.cache_write_5m_price_per_million, \
                    p.cache_write_1h_price_per_million, p.reasoning_price_per_million, \
                    p.cost_per_request, p.mode, p.upstream_prices, p.media_terms, p.rules \
             FROM (SELECT p.*, row_number() OVER (PARTITION BY channel_id ORDER BY version DESC) \
                       AS rank \
                   FROM oxsum.channel_prices p WHERE p.model = $1) p \
             JOIN oxsum.channels c USING (channel_id) \
             WHERE rank = 1 \
             ORDER BY c.name",
        )
        .bind(model)
        .fetch_all(&mut *connection)
        .await?;
        let mut servings = Vec::with_capacity(rows.len());
        for row in &rows {
            let channel_id: Uuid = row.try_get("channel_id")?;
            if access.is_some_and(|scope| !scope.allows_channel(channel_id)) {
                continue;
            }
            servings.push(Serving {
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
                price: prices::price_from_row(row)?,
            });
        }
        Ok(servings)
    }

    /// The prices a request for this model may be billed at — channel, protocol,
    /// version and routing weight per route — without opening any credential.
    ///
    /// The estimate endpoint and any caller pricing a shape read this; only the
    /// gateway's relay needs the credentials `servings` opens. Empty when
    /// nothing serves the model.
    pub async fn routes(&self, model: &str) -> Result<Vec<CatalogModel>, WalletError> {
        let rows = sqlx::query(
            "SELECT c.name, c.protocol, p.model, p.version, p.weight, \
                    p.input_price_per_million, p.output_price_per_million, p.max_output_tokens, \
                    p.cache_read_price_per_million, p.cache_write_5m_price_per_million, \
                    p.cache_write_1h_price_per_million, p.reasoning_price_per_million, \
                    p.cost_per_request, p.mode, p.upstream_prices, p.media_terms, p.rules, p.created_at \
             FROM (SELECT p.*, row_number() OVER (PARTITION BY channel_id ORDER BY version DESC) \
                       AS rank \
                   FROM oxsum.channel_prices p WHERE p.model = $1) p \
             JOIN oxsum.channels c USING (channel_id) \
             WHERE rank = 1 \
             ORDER BY p.weight DESC, c.name",
        )
        .bind(model)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(prices::catalog_from_row).collect()
    }

    /// The caller's permitted direct and alias routes, without selecting credentials.
    /// Alias resolution and price selection share one SQL snapshot. The public
    /// alias's own price wins; otherwise its target supplies the price.
    pub async fn catalog_for_access(
        &self,
        access: &crate::ServingAccess,
    ) -> Result<Vec<CatalogModel>, WalletError> {
        let rows = sqlx::query(
            "WITH latest AS (SELECT DISTINCT ON (channel_id,model) * \
                 FROM oxsum.channel_prices ORDER BY channel_id,model,version DESC), \
             names AS ( \
                 SELECT p.channel_id,p.model AS public_model,p.model AS price_model, \
                     NULL::text AS upstream_model FROM latest p \
                 WHERE NOT EXISTS(SELECT 1 FROM oxsum.model_aliases a WHERE a.alias=p.model) \
                 UNION ALL \
                 SELECT a.channel_id,a.alias, \
                     CASE WHEN EXISTS(SELECT 1 FROM latest p WHERE p.channel_id=a.channel_id \
                         AND p.model=a.alias) THEN a.alias ELSE a.upstream_model END, \
                     a.upstream_model FROM oxsum.model_aliases a) \
             SELECT c.name,c.protocol,n.public_model AS model,n.upstream_model,p.version,p.weight, \
                 p.input_price_per_million,p.output_price_per_million,p.max_output_tokens, \
                 p.cache_read_price_per_million,p.cache_write_5m_price_per_million, \
                 p.cache_write_1h_price_per_million,p.reasoning_price_per_million, \
                 p.cost_per_request,p.mode,p.upstream_prices,p.media_terms,p.rules,p.created_at \
             FROM names n JOIN latest p ON p.channel_id=n.channel_id AND p.model=n.price_model \
             JOIN oxsum.channels c ON c.channel_id=n.channel_id \
             WHERE c.business_id=$1 AND c.channel_id=ANY($2) \
             ORDER BY n.public_model,p.weight DESC,c.name",
        )
        .bind(access.business_id)
        .bind(access.channel_ids())
        .fetch_all(self.pool())
        .await?;
        let mut catalog = Vec::new();
        for row in rows {
            let model: String = row.try_get("model")?;
            let upstream: Option<String> = row.try_get("upstream_model")?;
            if access.allows_path(&model, upstream.as_deref())
                && !(row.try_get::<String, _>("protocol")? == crate::TASKS && upstream.is_some())
            {
                catalog.push(prices::catalog_from_row(&row)?);
            }
        }
        Ok(catalog)
    }

    /// Every model's current price version per route across all channels — the
    /// public catalog `/api/v1/pricing` answers. A model served by several
    /// channels lists one row per channel (issue #168). Credentials never
    /// leave this layer: the query does not select them.
    pub async fn catalog(&self) -> Result<Vec<CatalogModel>, WalletError> {
        let rows = sqlx::query(
            "SELECT c.name, c.protocol, p.model, p.version, p.weight, \
                    p.input_price_per_million, p.output_price_per_million, p.max_output_tokens, \
                    p.cache_read_price_per_million, p.cache_write_5m_price_per_million, \
                    p.cache_write_1h_price_per_million, p.reasoning_price_per_million, \
                    p.cost_per_request, p.mode, p.upstream_prices, p.media_terms, p.rules, p.created_at \
             FROM (SELECT p.*, row_number() OVER (PARTITION BY channel_id, model \
                       ORDER BY version DESC) AS rank \
                   FROM oxsum.channel_prices p) p \
             JOIN oxsum.channels c USING (channel_id) \
             WHERE rank = 1 \
             ORDER BY p.model, p.weight DESC, c.name",
        )
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(prices::catalog_from_row).collect()
    }

    /// The models with a current price, for `/v1/models`.
    pub async fn served_models(&self) -> Result<Vec<String>, WalletError> {
        let rows =
            sqlx::query_scalar("SELECT DISTINCT model FROM oxsum.channel_prices ORDER BY model")
                .fetch_all(self.pool())
                .await?;
        Ok(rows)
    }
}
