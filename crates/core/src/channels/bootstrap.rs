//! Bootstrap for channels.
use super::secrets::{LAST4, SEED_LOCK, SecretKey};
use super::types::ProbeChannel;
use super::{secrets, validation};

use crate::adapters::OPENAI;
use crate::billing::{Price, PriceBook};
use crate::db::Db;
use crate::error::WalletError;
use sqlx::Row;
use std::collections::BTreeMap;
use uuid::Uuid;

// SECTION bootstrap
impl Db {
    /// Whether any channel is configured.
    pub async fn has_channels(&self) -> Result<bool, WalletError> {
        let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM oxsum.channels)")
            .fetch_one(self.pool())
            .await?;
        Ok(exists)
    }

    /// One channel's id by name — `None` for a channel that does not exist.
    /// The group admin surface names channels by id, so the tests and the
    /// operator read it here.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn channel_id_named(&self, channel: &str) -> Result<Option<Uuid>, WalletError> {
        sqlx::query_scalar("SELECT channel_id FROM oxsum.channels WHERE name = $1")
            .bind(channel)
            .fetch_optional(self.pool())
            .await
            .map_err(WalletError::from)
    }

    /// Opens every stored credential once, so a deployment whose key does not match its channels
    /// says so at startup instead of answering a request with a 500.
    ///
    /// # Errors
    ///
    /// [`WalletError::Misconfigured`], naming the channel whose credential would not open.
    pub async fn check_sealed_keys(&self, key: &SecretKey) -> Result<(), WalletError> {
        let rows = sqlx::query(
            "SELECT c.name, cr.api_key_sealed FROM oxsum.channel_credentials cr \
             JOIN oxsum.channels c USING (channel_id) ORDER BY c.name, cr.position",
        )
        .fetch_all(self.pool())
        .await?;
        for row in &rows {
            let name: String = row.try_get("name")?;
            let sealed: String = row.try_get("api_key_sealed")?;
            key.open(&sealed).map_err(|error| {
                WalletError::Misconfigured(format!("channel {name:?}: {error}"))
            })?;
        }
        Ok(())
    }

    /// Every channel's probe coordinates — name, protocol, base URL and a
    /// still-sealed credential — for the `SYNC_UPSTREAM_PRICES` job (issue
    /// #222). The probe speaks for the channel, so it borrows the pool's
    /// first-positioned active credential; the caller opens it under
    /// [`SecretKey`] only to send it as the `Authorization` header, and it
    /// never leaves the job. A channel with no active credential still lists
    /// with `None` — the probe then records an `auth` outcome rather than
    /// skipping the channel silently.
    pub async fn probe_channels(&self) -> Result<Vec<ProbeChannel>, WalletError> {
        let rows = sqlx::query(
            "SELECT c.name, c.protocol, c.base_url, c.settings, \
                    (SELECT cr.api_key_sealed FROM oxsum.channel_credentials cr \
                     WHERE cr.channel_id = c.channel_id AND cr.status = 'active' \
                     ORDER BY cr.position, cr.created_at LIMIT 1) AS api_key_sealed \
             FROM oxsum.channels c ORDER BY c.name",
        )
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|row| {
                Ok(ProbeChannel {
                    name: row.try_get("name")?,
                    protocol: row.try_get("protocol")?,
                    base_url: row.try_get("base_url")?,
                    destination_policy: crate::ProviderDestinationPolicy::from_settings(
                        &row.try_get::<serde_json::Value, _>("settings")?,
                    )?,
                    api_key_sealed: row.try_get("api_key_sealed")?,
                })
            })
            .collect()
    }

    /// Seeds one channel and its prices from a [`PriceBook`], once, if the database has no channels.
    ///
    /// Returns whether it seeded anything. This is the deployment's *first* channel: the environment
    /// describes it so that a fresh database has something to serve, and a database that already has
    /// channels is left alone — configuration outlives the environment it started in.
    ///
    /// # Errors
    ///
    /// As [`Db::set_channel`] and [`Db::append_price`].
    pub async fn seed_channel(
        &self,
        book: &PriceBook,
        base_url: &str,
        api_key: &str,
        key: &SecretKey,
    ) -> Result<bool, WalletError> {
        self.seed_channel_as(book, base_url, api_key, OPENAI, key)
            .await
    }

    /// [`seed_channel`](Self::seed_channel) under a named protocol (issue
    /// #494): the demo world seeds a `gemini` channel the same way it seeds
    /// the `openai` one, so a fresh deployment exercises the third adapter.
    ///
    /// # Errors
    ///
    /// As [`Db::seed_channel`], plus [`WalletError::InvalidInput`] for a
    /// protocol name this build does not know.
    pub async fn seed_channel_as(
        &self,
        book: &PriceBook,
        base_url: &str,
        api_key: &str,
        protocol: &str,
        key: &SecretKey,
    ) -> Result<bool, WalletError> {
        self.seed_channel_as_policy(book, base_url, api_key, protocol, key, None)
            .await
    }

    /// [`seed_channel_as`](Self::seed_channel_as) with an egress destination
    /// policy for the connection, or `None` for the default public-network
    /// policy. The channel name is the idempotency key: a second call for the
    /// same channel returns `false` without writing.
    ///
    /// # Errors
    ///
    /// As [`Db::seed_channel_as`], plus [`WalletError::Misconfigured`] when
    /// `policy` refuses `base_url`.
    pub async fn seed_channel_as_policy(
        &self,
        book: &PriceBook,
        base_url: &str,
        api_key: &str,
        protocol: &str,
        key: &SecretKey,
        policy: Option<&crate::ProviderDestinationPolicy>,
    ) -> Result<bool, WalletError> {
        if let Some(policy) = policy {
            policy.endpoint(base_url)?;
        }
        crate::adapters::known_protocol(protocol)?;
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        secrets::lock_configuration(tx.connection()).await?;
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(SEED_LOCK)
            .execute(tx.connection())
            .await?;
        // The idempotency check is per channel: the demo world now carries
        // more than one, and each is seeded exactly once (issue #494).
        let name = validation::channel_name(book.channel())?;
        let existing: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM oxsum.channels WHERE name = $1)")
                .bind(name)
                .fetch_one(tx.connection())
                .await?;
        if existing {
            tx.rollback().await?;
            return Ok(false);
        }
        let channel_id = Uuid::new_v4();
        let base_url = validation::base_url_of(base_url)?;
        let api_key = validation::credential_text(api_key)?;
        sqlx::query(
            "INSERT INTO oxsum.channels \
             (channel_id, name, base_url, protocol) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(channel_id)
        .bind(name)
        .bind(base_url)
        .bind(protocol)
        .execute(tx.connection())
        .await?;
        // The seed's one credential joins the pool like any other: the same
        // sealed shape, position 1, so the channel serves from its first
        // request rather than starting empty.
        if let Some(policy) = policy {
            sqlx::query("UPDATE oxsum.channels SET settings=jsonb_set(settings,'{destinationPolicy}',$2,true) WHERE channel_id=$1")
                .bind(channel_id).bind(serde_json::json!(policy)).execute(tx.connection()).await?;
        }
        sqlx::query(
            "INSERT INTO oxsum.channel_credentials \
                 (credential_id, channel_id, api_key_sealed, api_key_last4, position) \
             VALUES ($1, $2, $3, $4, 1)",
        )
        .bind(Uuid::new_v4())
        .bind(channel_id)
        .bind(key.seal(api_key)?)
        .bind(validation::last_chars(api_key, LAST4))
        .execute(tx.connection())
        .await?;
        let models: BTreeMap<&str, &Price> = book.models().collect();
        for (index, (model, price)) in models.iter().enumerate() {
            price.validate().map_err(WalletError::InvalidInput)?;
            sqlx::query(
                "INSERT INTO oxsum.channel_prices \
                     (channel_id, model, version, input_price_per_million, output_price_per_million, \
                      max_output_tokens, cache_read_price_per_million, \
                      cache_write_5m_price_per_million, cache_write_1h_price_per_million, \
                      reasoning_price_per_million, cost_per_request, mode, upstream_prices, rules, media_terms) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
            )
            .bind(channel_id)
            .bind(validation::model_name(model)?)
            .bind(i32::try_from(index).unwrap_or(i32::MAX) + 1)
            .bind(price.input_price_per_million)
            .bind(price.output_price_per_million)
            .bind(price.max_output_tokens)
            .bind(price.cache_read_price_per_million)
            .bind(price.cache_write_5m_price_per_million)
            .bind(price.cache_write_1h_price_per_million)
            .bind(price.reasoning_price_per_million)
            .bind(price.cost_per_request)
            .bind(price.mode.as_str())
            .bind(
                price
                    .upstream
                    .as_ref()
                    .map(serde_json::to_value)
                    .transpose()
                    .map_err(|error| {
                        WalletError::InvalidInput(format!("upstream prices: {error}"))
                    })?,
            )
            .bind(if price.rules.is_empty() {
                None
            } else {
                Some(serde_json::to_value(&price.rules).map_err(|error| {
                    WalletError::InvalidInput(format!("price rules: {error}"))
                })?)
            })
            .bind(price.media.as_ref().map(serde_json::to_value).transpose().map_err(crate::error::invalid)?)
            .execute(tx.connection())
            .await?;
        }
        tx.commit().await?;
        Ok(true)
    }
}
