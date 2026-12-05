//! Management for channels.

use super::secrets::{LAST4, MAX_WEIGHT, SecretKey};
use super::types::{Channel, ModelPrice};
use super::{prices, secrets, validation};

use crate::billing::Price;
use crate::cache::SETTINGS_KEY;
use crate::db::Db;
use crate::error::WalletError;
use sqlx::Row;
use uuid::Uuid;

impl Db {
    /// Creates a channel, or replaces the connection of one that already exists.
    ///
    /// The prices are not touched: a connection moves, a price history stays where it is.
    ///
    /// # Errors
    ///
    /// Refuses a name, an address or a credential that could not be used, and a name another
    /// channel already has with a different address only in the sense that this *is* that channel.
    pub async fn set_channel(
        &self,
        name: &str,
        base_url: &str,
        api_key: &str,
        protocol: &str,
        key: &SecretKey,
    ) -> Result<(), WalletError> {
        self.set_channel_pool(name, base_url, Some(&[api_key.to_owned()]), protocol, key)
            .await
    }

    /// [`set_channel`](Self::set_channel)'s pool form (issue #444): `api_keys`
    /// is the channel's credential pool — `Some` replaces it wholesale (a
    /// connection change re-credentials the channel, and a key that is no
    /// longer configured should not serve), `None` leaves the stored pool
    /// alone at the same destination/protocol. Repointing requires newly
    /// supplied keys and resets internal permission and billing credentials.
    ///
    /// # Errors
    ///
    /// As [`set_channel`](Self::set_channel), plus a `Some` of an empty pool:
    /// a channel with no key cannot serve.
    pub async fn set_channel_pool(
        &self,
        name: &str,
        base_url: &str,
        api_keys: Option<&[String]>,
        protocol: &str,
        key: &SecretKey,
    ) -> Result<(), WalletError> {
        self.set_channel_pool_policy(name, base_url, api_keys, protocol, key, None)
            .await
    }

    /// Deployment recovery entry point with explicit internal destination
    /// approval. Omitting policy never carries permission to a new endpoint.
    #[allow(clippy::too_many_arguments)]
    pub async fn set_channel_pool_policy(
        &self,
        name: &str,
        base_url: &str,
        api_keys: Option<&[String]>,
        protocol: &str,
        key: &SecretKey,
        policy: Option<&crate::ProviderDestinationPolicy>,
    ) -> Result<(), WalletError> {
        self.set_channel_pool_cloud(name, base_url, api_keys, protocol, key, policy, None)
            .await
    }

    /// Deployment/admin entry point supporting optional destination policy and cloud routing parameters.
    #[allow(clippy::too_many_arguments)]
    pub async fn set_channel_pool_cloud(
        &self,
        name: &str,
        base_url: &str,
        api_keys: Option<&[String]>,
        protocol: &str,
        key: &SecretKey,
        policy: Option<&crate::ProviderDestinationPolicy>,
        cloud_provider: Option<&super::CloudProviderConfig>,
    ) -> Result<(), WalletError> {
        let name = validation::channel_name(name)?;
        let base_url = validation::base_url_of(base_url)?;
        if let Some(policy) = policy {
            policy.endpoint(&base_url)?;
        }
        if let Some(keys) = api_keys {
            if keys.is_empty() {
                return Err(WalletError::InvalidInput(
                    "a channel needs at least one api key".into(),
                ));
            }
            for api_key in keys {
                validation::credential_text(api_key)?;
            }
        }
        crate::adapters::known_protocol(protocol)?;
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        secrets::lock_configuration(tx.connection()).await?;
        let old: Option<(String, String, serde_json::Value)> = sqlx::query_as(
            "SELECT base_url,protocol,settings FROM oxsum.channels WHERE name=$1 FOR UPDATE",
        )
        .bind(name)
        .fetch_optional(tx.connection())
        .await?;
        let changed = old
            .as_ref()
            .is_some_and(|(base, p, _)| base != &base_url || p != protocol);
        if changed && api_keys.is_none() {
            return Err(WalletError::InvalidInput(
                "a destination or protocol change requires freshly supplied apiKeys".into(),
            ));
        }
        let existing_cloud = match &old {
            Some((_, p, settings)) if !changed && p == protocol => {
                super::CloudProviderConfig::from_settings(settings, protocol)?
            }
            _ => None,
        };
        let effective_cloud = cloud_provider.cloned().or(existing_cloud);
        super::CloudProviderConfig::validate_optional(effective_cloud.as_ref(), protocol)?;
        let channel_id: Uuid = sqlx::query_scalar(
            "INSERT INTO oxsum.channels \
             (channel_id, name, base_url, protocol) \
             VALUES ($1, $2, $3, $4) \
             ON CONFLICT (name) DO UPDATE SET \
                 base_url = EXCLUDED.base_url, \
                 protocol = EXCLUDED.protocol, \
                 updated_at = now() \
             RETURNING channel_id",
        )
        .bind(Uuid::new_v4())
        .bind(name)
        .bind(&base_url)
        .bind(protocol)
        .fetch_one(tx.connection())
        .await?;
        if changed {
            sqlx::query("UPDATE oxsum.channels SET settings=settings-'destinationPolicy'-'cloudProvider',bill_key_sealed=NULL,bill_key_last4=NULL WHERE channel_id=$1")
                .bind(channel_id).execute(tx.connection()).await?;
        }
        if let Some(policy) = policy {
            sqlx::query("UPDATE oxsum.channels SET settings=jsonb_set(settings,'{destinationPolicy}',$2,true) WHERE channel_id=$1")
                .bind(channel_id).bind(serde_json::json!(policy)).execute(tx.connection()).await?;
        }
        if let Some(cloud) = effective_cloud.filter(|c| !c.is_empty()) {
            sqlx::query("UPDATE oxsum.channels SET settings=jsonb_set(settings,'{cloudProvider}',$2,true) WHERE channel_id=$1")
                .bind(channel_id).bind(serde_json::json!(cloud)).execute(tx.connection()).await?;
        } else {
            sqlx::query(
                "UPDATE oxsum.channels SET settings=settings-'cloudProvider' WHERE channel_id=$1",
            )
            .bind(channel_id)
            .execute(tx.connection())
            .await?;
        }
        if let Some(keys) = api_keys {
            sqlx::query("DELETE FROM oxsum.channel_credentials WHERE channel_id = $1")
                .bind(channel_id)
                .execute(tx.connection())
                .await?;
            for (index, api_key) in keys.iter().enumerate() {
                sqlx::query(
                    "INSERT INTO oxsum.channel_credentials \
                         (credential_id, channel_id, api_key_sealed, api_key_last4, position) \
                     VALUES ($1, $2, $3, $4, $5)",
                )
                .bind(Uuid::new_v4())
                .bind(channel_id)
                .bind(key.seal(api_key.trim())?)
                .bind(validation::last_chars(api_key.trim(), LAST4))
                .bind(i32::try_from(index + 1).unwrap_or(i32::MAX))
                .execute(tx.connection())
                .await?;
            }
        }
        // A channel that ends this call with no credentials cannot serve: a
        // `None` pool only keeps what was already there, so an empty remainder
        // means a `set` promised a route it cannot honour. Refuse rather than
        // leave the row — the transaction rolls the channel upsert back too.
        let remaining: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM oxsum.channel_credentials WHERE channel_id = $1)",
        )
        .bind(channel_id)
        .fetch_one(tx.connection())
        .await?;
        if !remaining {
            tx.rollback().await?;
            return Err(WalletError::InvalidInput(format!(
                "channel {name:?} would have no credentials to serve with"
            )));
        }
        tx.commit().await?;
        Ok(())
    }

    /// Sets a channel's admin billing credential (issue #283): the key the
    /// `upstream-bill-sync` pass reads the provider's cost API under. Sealed
    /// beside `api_key_sealed` and deliberately separate — a metering key
    /// serves the relay, a billing key reads the org's bill, and conflating
    /// them hands every relay the power to bill-read. `None` clears it.
    ///
    /// # Errors
    ///
    /// Refuses an unknown channel and a storage failure, in [`WalletError`].
    pub async fn set_bill_key(
        &self,
        channel: &str,
        bill_key: Option<&str>,
        key: &SecretKey,
    ) -> Result<(), WalletError> {
        let (sealed, last4) = match bill_key {
            Some(bill_key) => {
                let bill_key = validation::credential_text(bill_key)?;
                (
                    Some(key.seal(bill_key)?),
                    Some(validation::last_chars(bill_key, LAST4)),
                )
            }
            None => (None, None),
        };
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        secrets::lock_configuration(tx.connection()).await?;
        let touched = sqlx::query(
            "UPDATE oxsum.channels SET bill_key_sealed = $2, bill_key_last4 = $3, \
             updated_at = now() WHERE name = $1",
        )
        .bind(channel)
        .bind(sealed)
        .bind(last4)
        .execute(tx.connection())
        .await?
        .rows_affected();
        if touched == 0 {
            return Err(WalletError::NotFound(format!("channel {channel:?}")));
        }
        tx.commit().await?;
        Ok(())
    }

    /// Writes or clears a channel's `semanticCache` settings key (issue #497):
    /// `Some(policy)` stores the object under `settings.semanticCache`,
    /// `None` removes the key — and a settings blob that held only it returns
    /// to `{}`. The policy is validated at read time by
    /// [`crate::CachePolicy::of`]; the write only insists on an object, so a
    /// key the reader would refuse never lands — `Misconfigured` is the same
    /// refusal either way, raised here rather than at the gateway.
    ///
    /// # Errors
    ///
    /// [`WalletError::Misconfigured`] when `policy` is not an object or fails
    /// `CachePolicy::of`'s shape; [`WalletError::NotFound`] on an unknown
    /// channel; storage failures surface as [`WalletError`].
    pub async fn set_semantic_cache(
        &self,
        channel: &str,
        policy: Option<&serde_json::Value>,
    ) -> Result<(), WalletError> {
        if let Some(policy) = policy {
            crate::CachePolicy::of(Some(&serde_json::json!({
                SETTINGS_KEY: policy
            })))?;
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        secrets::lock_configuration(tx.connection()).await?;
        let touched = match policy {
            Some(policy) => {
                sqlx::query(
                    "UPDATE oxsum.channels \
                     SET settings = jsonb_set(settings, '{semanticCache}', $2, true), \
                         updated_at = now() \
                     WHERE name = $1",
                )
                .bind(channel)
                .bind(policy)
                .execute(tx.connection())
                .await?
            }
            None => {
                sqlx::query(
                    "UPDATE oxsum.channels \
                     SET settings = settings - 'semanticCache', updated_at = now() \
                     WHERE name = $1",
                )
                .bind(channel)
                .execute(tx.connection())
                .await?
            }
        };
        if touched.rows_affected() == 0 {
            return Err(WalletError::NotFound(format!("channel {channel:?}")));
        }
        tx.commit().await?;
        Ok(())
    }

    /// Appends a price version for one of a channel's models, and returns the version it wrote.
    ///
    /// Versions are allocated per `(channel, model)` under the channel's own row lock, so two
    /// concurrent price changes produce two versions rather than one collision. A model may be
    /// priced on several channels (issue #168): each route's `weight` is the relative preference
    /// for leading a request, and a weight change alone is a price append like any other, so the
    /// settlement names the routing in force by the same version that priced it.
    ///
    /// # Errors
    ///
    /// Refuses an unknown channel, an unusable model name or price, and a weight outside
    /// 1..=[`MAX_WEIGHT`].
    pub async fn append_price(
        &self,
        channel: &str,
        model: &str,
        price: Price,
        weight: i64,
    ) -> Result<i64, WalletError> {
        let model = validation::model_name(model)?;
        price.validate().map_err(WalletError::InvalidInput)?;
        if !(1..=MAX_WEIGHT).contains(&weight) {
            return Err(WalletError::InvalidInput(format!(
                "weight must be 1 to {MAX_WEIGHT}"
            )));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        secrets::lock_configuration(tx.connection()).await?;
        let channel_id: Uuid =
            sqlx::query_scalar("SELECT channel_id FROM oxsum.channels WHERE name = $1 FOR UPDATE")
                .bind(channel)
                .fetch_optional(tx.connection())
                .await?
                .ok_or_else(|| {
                    WalletError::InvalidInput(format!("no channel named {channel:?}"))
                })?;
        let version =
            prices::append_price_in(tx.connection(), channel_id, model, &price, weight).await?;
        tx.commit().await?;
        Ok(version)
    }

    /// Every channel with the current version of each of its models, oldest first.
    pub async fn channels(&self) -> Result<Vec<Channel>, WalletError> {
        let rows = sqlx::query(
            "SELECT channel_id, name, base_url, bill_key_last4, \
                    created_at, protocol, settings \
             FROM oxsum.channels ORDER BY created_at, name",
        )
        .fetch_all(self.pool())
        .await?;
        let mut channels = Vec::with_capacity(rows.len());
        for row in &rows {
            let channel_id: Uuid = row.try_get("channel_id")?;
            let name: String = row.try_get("name")?;
            channels.push(Channel {
                id: channel_id,
                credentials: self.channel_credentials(&name).await?.unwrap_or_default(),
                name,
                base_url: row.try_get("base_url")?,
                protocol: row.try_get("protocol")?,
                bill_key_last4: row.try_get("bill_key_last4")?,
                settings: row.try_get("settings")?,
                created_at: row.try_get("created_at")?,
                models: prices::current_prices(self, channel_id).await?,
            });
        }
        Ok(channels)
    }

    /// Every version of every model of one channel, newest first. `None`: no such channel.
    ///
    /// This is what makes the previous version readable rather than merely retained.
    pub async fn channel_prices(
        &self,
        channel: &str,
    ) -> Result<Option<Vec<ModelPrice>>, WalletError> {
        let Some(channel_id): Option<Uuid> =
            sqlx::query_scalar("SELECT channel_id FROM oxsum.channels WHERE name = $1")
                .bind(channel)
                .fetch_optional(self.pool())
                .await?
        else {
            return Ok(None);
        };
        Ok(Some(prices::prices_of(self, channel_id, None).await?))
    }
}
