//! Channels and their prices: what a gateway request relays to, and what it is charged by.
//!
//! A channel is an OpenAI-compatible upstream plus the models it serves. Every model carries a price
//! per million tokens and an output ceiling, and every price change appends a version instead of
//! overwriting one — the table is append-only, and a trigger enforces it. A request resolves the
//! version in force *when it starts* and carries it to the settlement, so a price change lands on
//! later requests only: a turn already in flight and a bill already written keep the version they
//! were priced by (docs/product.md, "Channels and prices").
//!
//! The upstream credential is stored sealed with AES-256-GCM under `OXSUM_SECRET_KEY`
//! ([`SecretKey`]): the database holds a nonce and a ciphertext, never the key, and a dump of
//! `oxsum.channels` cannot call upstream.

use std::collections::{BTreeMap, HashSet};
use std::str::FromStr;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use rand::RngExt as _;
use serde::Serialize;
use sqlx::{PgPool, Row};
use time::OffsetDateTime;
use url::Url;
use uuid::Uuid;

use crate::adapters::OPENAI;
use crate::billing::{BillingMode, Price, PriceBook};
use crate::cache::SETTINGS_KEY;
use crate::db::Db;
use crate::error::WalletError;
use crate::pools::{ChannelCredential, PoolCredential};
use crate::routing::RouteStats;

/// The longest a channel name may be; it appears in the admin URL path.
const MAX_NAME: usize = 40;
/// The longest a model name may be.
const MAX_MODEL: usize = 200;
/// AES-256-GCM: a 32-byte key, a 12-byte nonce, and a 16-byte tag inside the ciphertext.
const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 12;
/// How much of an upstream key stays readable, so a list can recognize one. product.md,
/// "Channels and prices". `pub(crate)`: the pool's credential rows bound it the same.
pub(crate) const LAST4: usize = 4;

/// The largest routing weight a `(channel, model)` version may carry — a
/// relative preference, so the bound keeps one route from drowning every other
/// in an unrepresentable ratio.
pub const MAX_WEIGHT: i64 = 1000;

/// Serialises the one-time seeding of a channel across processes, so two servers starting against an
/// empty database do not both insert the bootstrap channel.
const SEED_LOCK: i64 = i64::from_be_bytes(*b"oxsumchn");

/// Shared by business writes and deployment recovery. Independent of business
/// migrations so historical upgrade fixtures and bootstrap keep working.
pub(crate) async fn lock_configuration(
    connection: &mut sqlx::PgConnection,
) -> Result<(), WalletError> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(i64::from_be_bytes(*b"oxsprcfg"))
        .execute(connection)
        .await?;
    Ok(())
}

/// The key that seals upstream credentials at rest.
///
/// It is deployment configuration, not data: the database holds what this key sealed, and a
/// deployment that loses it cannot open its own channels. Losing it is therefore a hard failure at
/// startup rather than a request-time surprise (`Db::check_sealed_keys`).
#[derive(Clone)]
pub struct SecretKey([u8; KEY_BYTES]);

impl SecretKey {
    /// Reads `OXSUM_SECRET_KEY`: 32 bytes, base64.
    ///
    /// # Errors
    ///
    /// Names the variable and what is wrong with it, so a deployment that mistyped it can fix it
    /// without reading the source.
    pub fn parse(text: &str) -> Result<Self, String> {
        text.parse()
    }

    /// A key from raw bytes: what a test builds, and what a deployment that would rather generate
    /// its own can pass.
    #[must_use]
    pub fn from_bytes(bytes: [u8; KEY_BYTES]) -> Self {
        Self(bytes)
    }

    /// Seals a secret into the stored form: base64 of `nonce || ciphertext`.
    ///
    /// A fresh random nonce per value, so sealing the same credential twice produces two different
    /// records — the nonce is not a secret, but reusing one under one key is how AES-GCM breaks.
    /// `pub` because webhook signing secrets get the same protection.
    pub fn seal(&self, plaintext: &str) -> Result<String, WalletError> {
        let cipher = Aes256Gcm::new(&Key::<Aes256Gcm>::from(self.0));
        let mut nonce_bytes = [0u8; NONCE_BYTES];
        rand::rng().fill(&mut nonce_bytes);
        let nonce = Nonce::from(nonce_bytes);
        let sealed = cipher.encrypt(&nonce, plaintext.as_bytes()).map_err(|_| {
            WalletError::Misconfigured("sealing an upstream credential failed".into())
        })?;
        let mut record = nonce_bytes.to_vec();
        record.extend_from_slice(&sealed);
        Ok(BASE64.encode(record))
    }

    /// Keyed request fingerprint for replay, without retaining secret plaintext.
    pub(crate) fn request_fingerprint(&self, request: &[u8]) -> Result<String, WalletError> {
        use hmac::{Hmac, KeyInit as HmacKeyInit, Mac};
        use sha2::Sha256;
        let mut mac = <Hmac<Sha256> as HmacKeyInit>::new_from_slice(&self.0)
            .map_err(|_| WalletError::Misconfigured("invalid fingerprint key".into()))?;
        mac.update(b"oxsum/provider-configuration/v1\0");
        mac.update(request);
        Ok(BASE64.encode(mac.finalize().into_bytes()))
    }

    /// Versioned keyed digest of private cache context. Only the digest is stored;
    /// the keyed construction also prevents offline guessing of private prompts.
    pub(crate) fn cache_fingerprint(&self, context: &[u8]) -> Result<String, WalletError> {
        use hmac::{Hmac, KeyInit as HmacKeyInit, Mac};
        use sha2::Sha256;
        let mut mac = <Hmac<Sha256> as HmacKeyInit>::new_from_slice(&self.0)
            .map_err(|_| WalletError::Misconfigured("invalid cache fingerprint key".into()))?;
        mac.update(b"oxsum/response-cache/v2\0");
        mac.update(context);
        Ok(format!("v2:{}", BASE64.encode(mac.finalize().into_bytes())))
    }

    /// Opens what [`seal`](Self::seal) wrote.
    ///
    /// AES-GCM authenticates as well as it encrypts, so a record sealed under another key, or
    /// changed since it was written, fails here rather than turning into a plausible wrong
    /// credential.
    pub fn open(&self, sealed: &str) -> Result<String, WalletError> {
        let record = BASE64.decode(sealed.trim()).map_err(|error| {
            WalletError::Misconfigured(format!(
                "a stored upstream credential is not base64: {error}"
            ))
        })?;
        if record.len() <= NONCE_BYTES {
            return Err(WalletError::Misconfigured(
                "a stored upstream credential is too short to hold a nonce".into(),
            ));
        }
        let (nonce_bytes, ciphertext) = record.split_at(NONCE_BYTES);
        let cipher = Aes256Gcm::new(&Key::<Aes256Gcm>::from(self.0));
        let nonce = Nonce::try_from(nonce_bytes).map_err(|_| {
            WalletError::Misconfigured(
                "a stored upstream credential has an unreadable nonce".into(),
            )
        })?;
        let opened = cipher.decrypt(&nonce, ciphertext).map_err(|_| {
            WalletError::Misconfigured(
                "a stored upstream credential does not open with OXSUM_SECRET_KEY".into(),
            )
        })?;
        String::from_utf8(opened).map_err(|_| {
            WalletError::Misconfigured("a stored upstream credential is not text".into())
        })
    }
}

impl FromStr for SecretKey {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let trimmed = text.trim();
        let bytes = BASE64
            .decode(trimmed)
            .map_err(|error| format!("OXSUM_SECRET_KEY is not base64: {error}"))?;
        let key: [u8; KEY_BYTES] = bytes.try_into().map_err(|bytes: Vec<u8>| {
            format!(
                "OXSUM_SECRET_KEY must decode to {KEY_BYTES} bytes, got {}",
                bytes.len()
            )
        })?;
        Ok(Self(key))
    }
}

impl std::fmt::Debug for SecretKey {
    /// Never the key itself, only that there is one.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretKey(…)")
    }
}

/// A channel as the admin API presents it: the connection, its credential pool
/// with no key readable past the last four, and what it serves now.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    /// The channel's identifier.
    pub id: Uuid,
    /// The channel's name, unique across the deployment.
    pub name: String,
    /// The upstream base URL requests are relayed to.
    pub base_url: String,
    /// The upstream protocol the channel speaks: the name the usage-adapter registry
    /// resolves (issue #104).
    pub protocol: String,
    /// The channel's credential pool (issue #444): one entry per upstream key,
    /// ordered by `position`, each showing only its last four plus the health
    /// state the pick reads. An empty pool is a channel that cannot serve —
    /// `set_channel` never leaves one, but a direct table edit could.
    pub credentials: Vec<ChannelCredential>,
    /// The last four of the admin billing credential (issue #283), `None` when
    /// the channel carries none — the read-back an operator uses to confirm a
    /// billing key is attached without ever seeing it.
    pub bill_key_last4: Option<String>,
    /// The channel's free-form settings blob (issue #497): what the reader
    /// shows of `semanticCache` and any future channel-scoped knobs. Whole
    /// object, never secrets — keys live under their own columns.
    pub settings: serde_json::Value,
    /// When the channel was created.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// One entry per model, at its current version.
    pub models: Vec<ModelPrice>,
}

/// One model's current price version as the public catalog answers it: the channel
/// and protocol it is sold through, and the whole price the version carries —
/// everything `GET /api/v1/pricing` shows, nothing it withholds. The credential is
/// not a column this row selects.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModel {
    /// The channel the model is sold through.
    pub channel: String,
    /// The upstream protocol the model answers on: `openai`, `anthropic` or
    /// `gemini`.
    pub protocol: String,
    /// The public model name callers request.
    pub model: String,
    /// The current price version; a settlement names the version that priced it.
    pub version: i64,
    /// The route's relative preference for leading a request (issue #168).
    pub weight: i64,
    /// The whole price this version carries, flattened into the record.
    #[serde(flatten)]
    pub price: Price,
    /// When this version was written.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// One model's price, and the version it came from.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPrice {
    /// The public model name.
    pub model: String,
    /// The price version this record carries.
    pub version: i64,
    /// The route's relative preference for leading a request — versioned with
    /// the price, so the settlement names the routing in force by the same
    /// version that priced it (issue #168).
    pub weight: i64,
    /// The whole price this version carries, flattened into the record: the
    /// base set plus the mode and any conditional rules.
    #[serde(flatten)]
    pub price: Price,
    /// When this version was written, which is the closest thing a price has to a creation time.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

impl ModelPrice {
    /// The price this record carries.
    #[must_use]
    pub fn price(&self) -> Price {
        self.price.clone()
    }
}

/// A channel's probe coordinates for `SYNC_UPSTREAM_PRICES` (issue #222): the
/// catalog endpoint to call and a credential to send it, still sealed. The
/// job opens `api_key_sealed` only to build the `Authorization` header.
#[derive(Clone)]
pub struct ProbeChannel {
    /// The channel's name.
    pub name: String,
    /// The upstream protocol the channel speaks.
    pub protocol: String,
    /// The egress policy the probe connection must satisfy.
    pub destination_policy: crate::ProviderDestinationPolicy,
    /// The base URL `{baseUrl}/api/v1/pricing` is appended to.
    pub base_url: String,
    /// The pool's first active credential, still sealed under
    /// `OXSUM_SECRET_KEY` (issue #444); `None` when the pool has none to lend.
    pub api_key_sealed: Option<String>,
}

/// What one request relays to and is charged by, resolved once when the request starts.
#[derive(Clone)]
pub struct Serving {
    /// The upstream model pinned by this channel's alias, if any.
    pub upstream_model: Option<String>,
    /// The channel's name.
    pub channel: String,
    /// The channel's id, the key the conversation-affinity map sticks under.
    pub channel_id: Uuid,
    /// The upstream base URL requests are relayed to.
    pub base_url: String,
    /// The upstream protocol, resolved into a usage adapter when the turn starts.
    pub protocol: String,
    /// The channel's healthy credentials — `active`, past any cool-down — held
    /// opened for this request only, in the pool's stored order
    /// (`position` asc). [`crate::pools::order`] re-ranks them for the actual
    /// attempts: the conversation's sticky hit leads, then least-recently-used.
    /// Empty when every credential sits out — a serving the gateway can still
    /// route to but cannot call, which is an upstream failure like any other.
    pub credentials: Vec<PoolCredential>,
    /// The channel's `settings` blob, for [`crate::CachePolicy::of`] — carried
    /// so a route check needs no second read.
    pub settings: serde_json::Value,
    /// Connection/settings generation read in the same snapshot as credentials.
    pub configuration_updated_at: OffsetDateTime,
    /// Keyed fingerprint of every configured credential, including disabled ones.
    /// Health timestamps are excluded; secret ciphertext never leaves core.
    pub credential_configuration: String,
    /// The price version this request is billed at, which the settlement records.
    pub version: i64,
    /// The route's relative preference for leading a request (issue #168).
    pub weight: i64,
    /// The price this route bills the request at.
    pub price: Price,
}

impl std::fmt::Debug for ProbeChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProbeChannel")
            .field("name", &self.name)
            .field("protocol", &self.protocol)
            .field("base_url", &"[redacted]")
            .field(
                "api_key_sealed",
                &self.api_key_sealed.as_ref().map(|_| "[redacted]"),
            )
            .finish()
    }
}
impl std::fmt::Debug for Serving {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Serving")
            .field("channel", &self.channel)
            .field("channel_id", &self.channel_id)
            .field("base_url", &"[redacted]")
            .field("protocol", &self.protocol)
            .field("credentials", &self.credentials)
            .field("version", &self.version)
            .field("weight", &self.weight)
            .finish_non_exhaustive()
    }
}

/// A public model name that resolves to one channel's upstream model (issue
/// #286): the alias is what a caller asks for and what its bill names; the
/// upstream model is what the channel's upstream is told.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelAlias {
    /// The public name callers write; one mapping per channel in the owning Business.
    pub alias: String,
    /// The channel that serves the alias.
    pub channel: String,
    /// The upstream model name the channel relays.
    pub upstream_model: String,
    /// When the alias was claimed.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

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
        let name = channel_name(name)?;
        let base_url = base_url_of(base_url)?;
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
                credential_text(api_key)?;
            }
        }
        crate::adapters::known_protocol(protocol)?;
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        lock_configuration(tx.connection()).await?;
        let old: Option<(String, String)> =
            sqlx::query_as("SELECT base_url,protocol FROM oxsum.channels WHERE name=$1 FOR UPDATE")
                .bind(name)
                .fetch_optional(tx.connection())
                .await?;
        let changed = old
            .as_ref()
            .is_some_and(|(base, p)| base != &base_url || p != protocol);
        if changed && api_keys.is_none() {
            return Err(WalletError::InvalidInput(
                "a destination or protocol change requires freshly supplied apiKeys".into(),
            ));
        }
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
            sqlx::query("UPDATE oxsum.channels SET settings=settings-'destinationPolicy',bill_key_sealed=NULL,bill_key_last4=NULL WHERE channel_id=$1")
                .bind(channel_id).execute(tx.connection()).await?;
        }
        if let Some(policy) = policy {
            sqlx::query("UPDATE oxsum.channels SET settings=jsonb_set(settings,'{destinationPolicy}',$2,true) WHERE channel_id=$1")
                .bind(channel_id).bind(serde_json::json!(policy)).execute(tx.connection()).await?;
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
                .bind(last_chars(api_key.trim(), LAST4))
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
                let bill_key = credential_text(bill_key)?;
                (Some(key.seal(bill_key)?), Some(last_chars(bill_key, LAST4)))
            }
            None => (None, None),
        };
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        lock_configuration(tx.connection()).await?;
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
        lock_configuration(tx.connection()).await?;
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
        let model = model_name(model)?;
        price.validate().map_err(WalletError::InvalidInput)?;
        if !(1..=MAX_WEIGHT).contains(&weight) {
            return Err(WalletError::InvalidInput(format!(
                "weight must be 1 to {MAX_WEIGHT}"
            )));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        lock_configuration(tx.connection()).await?;
        let channel_id: Uuid =
            sqlx::query_scalar("SELECT channel_id FROM oxsum.channels WHERE name = $1 FOR UPDATE")
                .bind(channel)
                .fetch_optional(tx.connection())
                .await?
                .ok_or_else(|| {
                    WalletError::InvalidInput(format!("no channel named {channel:?}"))
                })?;
        let version = append_price_in(tx.connection(), channel_id, model, &price, weight).await?;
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
                models: current_prices(self, channel_id).await?,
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
        Ok(Some(prices_of(self, channel_id, None).await?))
    }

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
    async fn servings_in(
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
                price: price_from_row(row)?,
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
        rows.iter().map(catalog_from_row).collect()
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
                catalog.push(catalog_from_row(&row)?);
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
        rows.iter().map(catalog_from_row).collect()
    }

    /// The models with a current price, for `/v1/models`.
    pub async fn served_models(&self) -> Result<Vec<String>, WalletError> {
        let rows =
            sqlx::query_scalar("SELECT DISTINCT model FROM oxsum.channel_prices ORDER BY model")
                .fetch_all(self.pool())
                .await?;
        Ok(rows)
    }

    // ── model fallbacks (issue #500) ──────────────────────────────────────────

    /// The chain of models a request for `model` may serve under when its own
    /// channels all fail, in try order — `fallback_model` at each `position`.
    /// Empty for a model with no chain.
    pub async fn fallbacks_for(&self, model: &str) -> Result<Vec<String>, WalletError> {
        let rows = sqlx::query_scalar(
            "SELECT fallback_model FROM oxsum.model_fallbacks \
             WHERE model = $1 ORDER BY position",
        )
        .bind(model)
        .fetch_all(self.pool())
        .await?;
        Ok(rows)
    }

    /// Replaces one model's whole fallback chain atomically — config, not
    /// ledger, so `DELETE` + re-insert is the write, never an append. Every
    /// name must resolve to a model with a current price: a chain naming an
    /// unserved model would dead-end a request that already failed once, so
    /// the write refuses before it lands (the same name-must-resolve rule the
    /// guardrail bindings keep). A cycle — the requested model appearing inside
    /// its own chain — is refused the same way: the loop it would build serves
    /// nobody. Position is assigned by order, so an empty list clears.
    ///
    /// # Errors
    ///
    /// `WalletError::InvalidInput` when a name is unserved or the chain names
    /// the model itself; storage failures surface as `WalletError`.
    pub async fn set_fallbacks(
        &self,
        model: &str,
        fallbacks: &[String],
    ) -> Result<(), WalletError> {
        let served: HashSet<String> = self.served_models().await?.into_iter().collect();
        let aliased: HashSet<String> = sqlx::query_scalar("SELECT alias FROM oxsum.model_aliases")
            .fetch_all(self.pool())
            .await?
            .into_iter()
            .collect();
        // A name resolves if it is a priced model or a registered alias — an
        // alias resolves to a channel's upstream model, so it is servable by
        // definition even without a price row of its own.
        let resolves = |name: &str| served.contains(name) || aliased.contains(name);
        if !resolves(model) {
            return Err(WalletError::InvalidInput(format!(
                "model {model:?} is not served"
            )));
        }
        for name in fallbacks {
            if name == model {
                return Err(WalletError::InvalidInput(format!(
                    "model {model:?} cannot fall back to itself"
                )));
            }
            if !resolves(name) {
                return Err(WalletError::InvalidInput(format!(
                    "fallback model {name:?} is not served"
                )));
            }
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        lock_configuration(tx.connection()).await?;
        sqlx::query("DELETE FROM oxsum.model_fallbacks WHERE model = $1")
            .bind(model)
            .execute(tx.connection())
            .await?;
        for (position, fallback) in fallbacks.iter().enumerate() {
            sqlx::query(
                "INSERT INTO oxsum.model_fallbacks (model, position, fallback_model) \
                 VALUES ($1, $2, $3)",
            )
            .bind(model)
            .bind(position as i32)
            .bind(fallback)
            .execute(tx.connection())
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Removes a model's fallback chain, answering whether it had one.
    pub async fn clear_fallbacks(&self, model: &str) -> Result<bool, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        lock_configuration(tx.connection()).await?;
        let result = sqlx::query("DELETE FROM oxsum.model_fallbacks WHERE model = $1")
            .bind(model)
            .execute(tx.connection())
            .await?;
        tx.commit().await?;
        Ok(result.rows_affected() > 0)
    }

    // ── model aliases (issue #286) ────────────────────────────────────────────

    /// Claims a public alias for one of a channel's upstream models.
    ///
    /// A Business may map one public name to different targets on its channels.
    /// Duplicate mappings, cross-Business claims and direct-name collisions fail.
    ///
    /// # Errors
    ///
    /// [`WalletError::InvalidInput`] for an unknown channel or a name the model
    /// rules refuse; [`WalletError::Conflict`] when the name is already taken.
    pub async fn create_alias(
        &self,
        channel: &str,
        alias: &str,
        upstream_model: &str,
    ) -> Result<ModelAlias, WalletError> {
        let channel = channel_name(channel)?;
        let alias = model_name(alias)?;
        let upstream_model = model_name(upstream_model)?;
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        lock_configuration(tx.connection()).await?;
        let channel_id: Uuid =
            sqlx::query_scalar("SELECT channel_id FROM oxsum.channels WHERE name = $1")
                .bind(channel)
                .fetch_optional(tx.connection())
                .await?
                .ok_or_else(|| {
                    WalletError::InvalidInput(format!("no channel named {channel:?}"))
                })?;
        Self::check_alias_available(tx.connection(), channel_id, alias).await?;
        let row = sqlx::query(
            "INSERT INTO oxsum.model_aliases (alias, channel_id, upstream_model) \
             VALUES ($1, $2, $3) \
             RETURNING alias, upstream_model, created_at",
        )
        .bind(alias)
        .bind(channel_id)
        .bind(upstream_model)
        .fetch_one(tx.connection())
        .await?;
        tx.commit().await?;
        Ok(ModelAlias {
            alias: row.try_get("alias")?,
            channel: channel.to_owned(),
            upstream_model: row.try_get("upstream_model")?,
            created_at: row.try_get("created_at")?,
        })
    }

    /// One channel's aliases, oldest first. `None`: no such channel.
    pub async fn list_aliases(
        &self,
        channel: &str,
    ) -> Result<Option<Vec<ModelAlias>>, WalletError> {
        let Some(channel_id): Option<Uuid> =
            sqlx::query_scalar("SELECT channel_id FROM oxsum.channels WHERE name = $1")
                .bind(channel)
                .fetch_optional(self.pool())
                .await?
        else {
            return Ok(None);
        };
        let rows = sqlx::query(
            "SELECT alias, upstream_model, created_at FROM oxsum.model_aliases \
             WHERE channel_id = $1 ORDER BY created_at, alias",
        )
        .bind(channel_id)
        .fetch_all(self.pool())
        .await?;
        Ok(Some(
            rows.iter()
                .map(|row| {
                    Ok(ModelAlias {
                        alias: row.try_get("alias")?,
                        channel: channel.to_owned(),
                        upstream_model: row.try_get("upstream_model")?,
                        created_at: row.try_get("created_at")?,
                    })
                })
                .collect::<Result<Vec<_>, WalletError>>()?,
        ))
    }

    /// Drops one of a channel's aliases; `false` when the name is not this
    /// channel's to drop — unknown to it, or claimed by another channel.
    ///
    /// Aliases are mutable routing configuration, not ledger data: a delete is
    /// a hard delete, and bills already written still name the alias the caller
    /// used.
    pub async fn delete_alias(&self, channel: &str, alias: &str) -> Result<bool, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        lock_configuration(tx.connection()).await?;
        let dropped = sqlx::query(
            "DELETE FROM oxsum.model_aliases a USING oxsum.channels c \
             WHERE a.alias = $1 AND a.channel_id = c.channel_id AND c.name = $2",
        )
        .bind(alias)
        .bind(channel)
        .execute(tx.connection())
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(dropped > 0)
    }

    /// Returns the alphabetically first channel mapping for legacy inspection.
    /// Use [`servings_named`](Self::servings_named) for routing and permissions.
    pub async fn resolve_alias(
        &self,
        model: &str,
    ) -> Result<Option<(String, String)>, WalletError> {
        let row = sqlx::query(
            "SELECT c.name, a.upstream_model FROM oxsum.model_aliases a \
             JOIN oxsum.channels c USING (channel_id) WHERE a.alias = $1 ORDER BY c.name LIMIT 1",
        )
        .bind(model)
        .fetch_optional(self.pool())
        .await?;
        row.map(|row| {
            Ok((
                row.try_get::<String, _>("name")?,
                row.try_get::<String, _>("upstream_model")?,
            ))
        })
        .transpose()
    }

    /// Every alias with its channel, for `GET /v1/models` — aliases are served
    /// names, listed beside the direct models even when nothing prices them yet.
    pub async fn all_aliases(&self) -> Result<Vec<ModelAlias>, WalletError> {
        let rows = sqlx::query(
            "SELECT a.alias, c.name AS channel, a.upstream_model, a.created_at \
             FROM oxsum.model_aliases a JOIN oxsum.channels c USING (channel_id) \
             ORDER BY a.alias",
        )
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|row| {
                Ok(ModelAlias {
                    alias: row.try_get("alias")?,
                    channel: row.try_get("channel")?,
                    upstream_model: row.try_get("upstream_model")?,
                    created_at: row.try_get("created_at")?,
                })
            })
            .collect()
    }

    /// The channel's healthy credentials opened for one request: `active` and
    /// past any cool-down, each sealed record unsealed under `key` — the pool
    /// the gateway's pick walks. Empty when every credential sits out.
    async fn open_pool(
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

    async fn servings_named_with_access(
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
    async fn serving_on(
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
                    price: price_from_row(&row)?,
                }))
            }
            None => Ok(None),
        }
    }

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
        lock_configuration(tx.connection()).await?;
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(SEED_LOCK)
            .execute(tx.connection())
            .await?;
        // The idempotency check is per channel: the demo world now carries
        // more than one, and each is seeded exactly once (issue #494).
        let name = channel_name(book.channel())?;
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
        let base_url = base_url_of(base_url)?;
        let api_key = credential_text(api_key)?;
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
        .bind(last_chars(api_key, LAST4))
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
            .bind(model_name(model)?)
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

/// The order a request's candidate routes are tried in (issue #168): the first
/// attempt is a weighted pick — `roll` scaled into the summed weights walks
/// the candidates in name order — and the remainder follow in descending
/// weight, so a failed attempt falls over to the next-most-preferred route.
/// Cost-aware within an equivalent weight tier (issue #438): the pick chooses
/// a *weight*, and the tier that weight lands in is represented by its cheapest
/// route — two channels equally preferred never let the dearer one lead, so
/// among the routes that could answer, the cheapest leads and the rest fall
/// back to failover position ordered by weight then price. `roll` is a
/// parameter rather than drawn here so a test can walk the whole range; the
/// gateway passes a uniform `0.0 <= roll < 1.0`.
#[must_use]
pub fn route_order(servings: Vec<Serving>, roll: f64) -> Vec<Serving> {
    // No health signal: identical to the historical pick — every serving at its
    // configured weight.
    route_order_stats(servings, roll, None)
}

/// [`route_order`] with observed upstream health folded in (issue #499): each
/// serving leads at its *effective* weight — `weight` scaled by what the
/// channel has done lately, from [`crate::RouteStats`]. A channel dropped on
/// error rate contributes `0` and is skipped outright; a slow-but-alive one
/// counts as a fraction of its weight; a healthy one counts full. `None` is
/// the no-signal pick — the historical behavior, kept so the gateway's caller
/// can pass `db.route_stats()` and a test an empty store.
#[must_use]
pub fn route_order_stats(
    servings: Vec<Serving>,
    roll: f64,
    stats: Option<&crate::RouteStats>,
) -> Vec<Serving> {
    let mut ordered = servings;
    ordered.sort_by(|a, b| a.channel.cmp(&b.channel));
    if ordered.len() > 1 {
        // The fleet's healthy baseline is read once: the figure a slow channel
        // is scaled against. With no stats or no samples it is the cold-start
        // constant, and every serving counts its full weight — today's pick.
        let healthy_ttft = stats.map_or(RouteStats::DEFAULT_TTFT_MS, |s| s.healthy_ttft_ms());
        // Effective weight replaces the configured weight throughout the pick —
        // both the summed-weight roll and the failover ordering — so a dropped
        // channel leads nothing and ranks last.
        let effective = |serving: &Serving| -> i64 {
            stats.map_or(serving.weight, |s| {
                s.effective_weight(&serving.channel, serving.weight, healthy_ttft)
            })
        };
        let total: i64 = ordered.iter().map(&effective).sum();
        let mut mark = (roll.clamp(0.0, 1.0 - f64::EPSILON) * total.max(1) as f64) as i64;
        let landed = ordered
            .iter()
            .position(|serving| {
                mark -= effective(serving);
                mark < 0
            })
            .unwrap_or(0);
        // The roll picks a weight tier, not a channel: within the tier it
        // landed on, the cheapest route leads — the others are the same pick
        // as far as weight is concerned, and letting the dearer lead would
        // spend more for an identical preference. The tier compares configured
        // weights: two channels at the same configured weight but different
        // observed health are the same *preference* tier — the cheaper one
        // still leads it.
        let tier_weight = ordered[landed].weight;
        let leader = ordered
            .iter()
            .enumerate()
            .filter(|(_, serving)| serving.weight == tier_weight)
            .min_by(|(_, a), (_, b)| {
                a.price
                    .input_price_per_million
                    .cmp(&b.price.input_price_per_million)
                    .then_with(|| a.channel.cmp(&b.channel))
            })
            .map(|(index, _)| index)
            .unwrap_or(landed);
        ordered.swap(0, leader);
        ordered[1..].sort_by(|a, b| {
            effective(b)
                .cmp(&effective(a))
                .then_with(|| {
                    a.price
                        .input_price_per_million
                        .cmp(&b.price.input_price_per_million)
                })
                .then_with(|| a.channel.cmp(&b.channel))
        });
    }
    ordered
}

/// The current version of every model of one channel.
async fn current_prices(db: &Db, channel_id: Uuid) -> Result<Vec<ModelPrice>, WalletError> {
    prices_of(db, channel_id, Some(1)).await
}

/// The `event`-mode price a metering call resolves: `channel`'s price for
/// `code` — exactly `pinned` when a hold pinned a version, the latest
/// event-mode version otherwise (issue #172). Versions of other modes do not
/// count: a code's event price is only the rows written for metering.
///
/// # Errors
///
/// [`WalletError::Misconfigured`] on a stored row this build cannot read;
/// storage failures surface as [`WalletError`].
pub(crate) async fn event_price(
    connection: &mut sqlx::PgConnection,
    business: Uuid,
    channel: &str,
    code: &str,
    pinned: Option<i64>,
) -> Result<Option<ModelPrice>, WalletError> {
    let row = sqlx::query(
        "SELECT p.model, p.version, p.weight, p.input_price_per_million, \
                p.output_price_per_million, p.max_output_tokens, \
                p.cache_read_price_per_million, p.cache_write_5m_price_per_million, \
                p.cache_write_1h_price_per_million, p.reasoning_price_per_million, \
                p.cost_per_request, p.mode, p.upstream_prices, p.media_terms, p.rules, p.created_at \
         FROM oxsum.channel_prices p JOIN oxsum.channels c USING (channel_id) \
         WHERE c.name = $1 AND p.model = $2 AND p.mode = 'event' AND c.business_id = $4 \
           AND ($3::int IS NULL OR p.version = $3) \
         ORDER BY p.version DESC LIMIT 1",
    )
    .bind(channel)
    .bind(code)
    .bind(pinned.map(|v| v as i32))
    .bind(business)
    .fetch_optional(connection)
    .await?;
    row.map(|row| {
        Ok(ModelPrice {
            model: row.try_get("model")?,
            version: i64::from(row.try_get::<i32, _>("version")?),
            weight: i64::from(row.try_get::<i32, _>("weight")?),
            price: price_from_row(&row)?,
            created_at: row.try_get("created_at")?,
        })
    })
    .transpose()
}

/// One `(channel, model)` price row — `version`'s exact row, or the latest when
/// `version` is `None`: what `GET /api/v1/log/price-head` signs (issue #204).
///
/// `mode` is no filter here: a bill names the version it priced under regardless
/// of the billing mode it was, so the checkpoint must be able to reach any of
/// them.
///
/// # Errors
///
/// [`WalletError::Misconfigured`] on a stored row this build cannot read;
/// storage failures surface as [`WalletError`].
pub async fn price_row(
    pool: &PgPool,
    channel: &str,
    model: &str,
    version: Option<i64>,
) -> Result<Option<ModelPrice>, WalletError> {
    let row = sqlx::query(
        "SELECT p.model, p.version, p.weight, p.input_price_per_million, \
                p.output_price_per_million, p.max_output_tokens, \
                p.cache_read_price_per_million, p.cache_write_5m_price_per_million, \
                p.cache_write_1h_price_per_million, p.reasoning_price_per_million, \
                p.cost_per_request, p.mode, p.upstream_prices, p.media_terms, p.rules, p.created_at \
         FROM oxsum.channel_prices p JOIN oxsum.channels c USING (channel_id) \
         WHERE c.name = $1 AND p.model = $2 \
           AND ($3::int IS NULL OR p.version = $3) \
         ORDER BY p.version DESC LIMIT 1",
    )
    .bind(channel)
    .bind(model)
    .bind(version.map(|v| v as i32))
    .fetch_optional(pool)
    .await?;
    row.map(|row| {
        Ok(ModelPrice {
            model: row.try_get("model")?,
            version: i64::from(row.try_get::<i32, _>("version")?),
            weight: i64::from(row.try_get::<i32, _>("weight")?),
            price: price_from_row(&row)?,
            created_at: row.try_get("created_at")?,
        })
    })
    .transpose()
}

/// Shared append inside an already authorized, channel-locked transaction.
pub(crate) async fn append_price_in(
    connection: &mut sqlx::PgConnection,
    channel_id: Uuid,
    model: &str,
    price: &Price,
    weight: i64,
) -> Result<i64, WalletError> {
    let version: i32 = sqlx::query_scalar(
        "INSERT INTO oxsum.channel_prices \
                 (channel_id, model, version, input_price_per_million, output_price_per_million, \
                  max_output_tokens, cache_read_price_per_million, \
                  cache_write_5m_price_per_million, cache_write_1h_price_per_million, \
                  reasoning_price_per_million, cost_per_request, mode, upstream_prices, rules, \
                  weight, media_terms) \
             SELECT $1, $2, COALESCE(max(version), 0) + 1, $3, $4, $5, $6, $7, $8, $9, $10, $11, \
                    $12, $13, $14, $15 \
             FROM oxsum.channel_prices WHERE channel_id = $1 AND model = $2 \
             RETURNING version",
    )
    .bind(channel_id)
    .bind(model)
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
            .map_err(|error| WalletError::InvalidInput(format!("upstream prices: {error}")))?,
    )
    .bind(if price.rules.is_empty() {
        None
    } else {
        Some(
            serde_json::to_value(&price.rules)
                .map_err(|error| WalletError::InvalidInput(format!("price rules: {error}")))?,
        )
    })
    .bind(weight)
    .bind(
        price
            .media
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(crate::error::invalid)?,
    )
    .fetch_one(&mut *connection)
    .await?;
    Ok(i64::from(version))
}

/// One version per model (`latest`), or all of them.
async fn prices_of(
    db: &Db,
    channel_id: Uuid,
    latest: Option<i32>,
) -> Result<Vec<ModelPrice>, WalletError> {
    prices_in(&mut *db.pool().acquire().await?, channel_id, latest).await
}
pub(crate) async fn prices_in(
    connection: &mut sqlx::PgConnection,
    channel_id: Uuid,
    latest: Option<i32>,
) -> Result<Vec<ModelPrice>, WalletError> {
    let rows = sqlx::query(
        "SELECT model, version, weight, input_price_per_million, output_price_per_million, \
                max_output_tokens, cache_read_price_per_million, \
                cache_write_5m_price_per_million, cache_write_1h_price_per_million, \
                reasoning_price_per_million, cost_per_request, mode, upstream_prices, media_terms, rules, \
                created_at \
         FROM (SELECT p.*, row_number() OVER (PARTITION BY model ORDER BY version DESC) AS rank \
               FROM oxsum.channel_prices p WHERE p.channel_id = $1) ranked \
         WHERE $2::int IS NULL OR rank <= $2 \
         ORDER BY model, version DESC",
    )
    .bind(channel_id)
    .bind(latest)
    .fetch_all(connection)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(ModelPrice {
                model: row.try_get("model")?,
                version: i64::from(row.try_get::<i32, _>("version")?),
                weight: i64::from(row.try_get::<i32, _>("weight")?),
                price: price_from_row(row)?,
                created_at: row.try_get("created_at")?,
            })
        })
        .collect()
}

/// The price a `channel_prices` row carries, columns and JSONB slots together.
///
/// A stored `mode` this build cannot name, or rules that do not deserialize,
/// are configuration the gateway cannot price — [`WalletError::Misconfigured`]
/// rather than a bill computed on a guess.
pub(crate) fn price_from_row(row: &sqlx::postgres::PgRow) -> Result<Price, WalletError> {
    let mode: String = row.try_get("mode")?;
    let rules: Option<serde_json::Value> = row.try_get("rules")?;
    let upstream: Option<serde_json::Value> = row.try_get("upstream_prices")?;
    let price = Price {
        input_price_per_million: row.try_get("input_price_per_million")?,
        output_price_per_million: row.try_get("output_price_per_million")?,
        max_output_tokens: row.try_get("max_output_tokens")?,
        cache_read_price_per_million: row.try_get("cache_read_price_per_million")?,
        cache_write_5m_price_per_million: row.try_get("cache_write_5m_price_per_million")?,
        cache_write_1h_price_per_million: row.try_get("cache_write_1h_price_per_million")?,
        reasoning_price_per_million: row.try_get("reasoning_price_per_million")?,
        cost_per_request: row.try_get("cost_per_request")?,
        upstream: upstream
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| {
                WalletError::Misconfigured(format!("stored upstream prices: {error}"))
            })?,
        media: row
            .try_get::<Option<serde_json::Value>, _>("media_terms")?
            .map(serde_json::from_value)
            .transpose()
            .map_err(crate::error::invalid)?,
        mode: BillingMode::parse(&mode).ok_or_else(|| {
            WalletError::Misconfigured(format!("a stored price has unknown mode {mode:?}"))
        })?,
        rules: rules
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| WalletError::Misconfigured(format!("stored price rules: {error}")))?
            .unwrap_or_default(),
    };
    Ok(price)
}

/// A `channel_prices`-join-`channels` row as the catalog answers it.
fn catalog_from_row(row: &sqlx::postgres::PgRow) -> Result<CatalogModel, WalletError> {
    Ok(CatalogModel {
        channel: row.try_get("name")?,
        protocol: row.try_get("protocol")?,
        model: row.try_get("model")?,
        version: i64::from(row.try_get::<i32, _>("version")?),
        weight: i64::from(row.try_get::<i32, _>("weight")?),
        price: price_from_row(row)?,
        created_at: row.try_get("created_at")?,
    })
}

/// A channel name: what the admin URL path can carry.
pub(crate) fn channel_name(name: &str) -> Result<&str, WalletError> {
    let name = name.trim();
    if name.is_empty() || name.len() > MAX_NAME {
        return Err(WalletError::InvalidInput(format!(
            "name must be 1 to {MAX_NAME} characters"
        )));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        return Err(WalletError::InvalidInput(
            "name may use letters, digits, dashes, underscores and dots".into(),
        ));
    }
    Ok(name)
}

/// A model name, which upstream has to accept back.
pub(crate) fn model_name(model: &str) -> Result<&str, WalletError> {
    let model = model.trim();
    if model.is_empty() || model.len() > MAX_MODEL {
        return Err(WalletError::InvalidInput(format!(
            "model must be 1 to {MAX_MODEL} characters"
        )));
    }
    if model.chars().any(|c| c.is_control()) {
        return Err(WalletError::InvalidInput(
            "model may not contain control characters".into(),
        ));
    }
    Ok(model)
}

/// The channel's address, without a trailing slash: the gateway appends `/chat/completions`.
pub(crate) fn base_url_of(base_url: &str) -> Result<String, WalletError> {
    let url = Url::parse(base_url.trim())
        .map_err(|error| WalletError::InvalidInput(format!("baseUrl is not a URL: {error}")))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(WalletError::InvalidInput(format!(
            "baseUrl must be http or https, got {:?}",
            url.scheme()
        )));
    }
    if url.host_str().is_none() {
        return Err(WalletError::InvalidInput("baseUrl must name a host".into()));
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

/// The upstream credential: present, and worth sealing. `pub(crate)` because
/// the pool's credential writes validate by the same rule.
pub(crate) fn credential_text(api_key: &str) -> Result<&str, WalletError> {
    let api_key = api_key.trim();
    if api_key.is_empty() {
        return Err(WalletError::InvalidInput("apiKey must not be empty".into()));
    }
    Ok(api_key)
}

/// The last `count` characters of a secret, or all of it when it is shorter.
/// `pub(crate)`: the pool's credential rows keep the same readable tail.
pub(crate) fn last_chars(secret: &str, count: usize) -> String {
    let chars: Vec<char> = secret.chars().collect();
    let start = chars.len().saturating_sub(count);
    chars[start..].iter().collect()
}

#[cfg(test)]
mod tests {
    // The tests may unwrap: a panic here is a failing test, which is what a test is for.
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::{SecretKey, last_chars};

    fn key(byte: u8) -> SecretKey {
        SecretKey::from_bytes([byte; 32])
    }

    #[test]
    fn a_secret_round_trips_and_a_wrong_key_does_not() {
        let sealed = key(7).seal("sk-upstream-secret").unwrap();
        assert_eq!(key(7).open(&sealed).unwrap(), "sk-upstream-secret");
        // Another key, and a record changed after it was written: AES-GCM authenticates, so both
        // are refusals rather than plausible wrong credentials.
        assert!(key(8).open(&sealed).is_err());
        let mut tampered = sealed.clone();
        tampered.pop();
        tampered.push(if sealed.ends_with('A') { 'B' } else { 'A' });
        assert!(key(7).open(&tampered).is_err());
    }

    #[test]
    fn sealing_twice_produces_two_records() {
        let first = key(7).seal("sk-upstream-secret").unwrap();
        let second = key(7).seal("sk-upstream-secret").unwrap();
        assert_ne!(first, second, "a fresh nonce per value");
    }

    #[test]
    fn a_key_parses_from_base64_and_nothing_else() {
        let text = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [3u8; 32]);
        assert_eq!(
            SecretKey::parse(&text)
                .unwrap()
                .open(&key(3).seal("x").unwrap())
                .unwrap(),
            "x"
        );
        assert!(SecretKey::parse("not base64!").is_err());
        assert!(SecretKey::parse("c2hvcnQ=").is_err());
    }

    #[test]
    fn only_the_tail_of_a_secret_is_kept_readable() {
        assert_eq!(last_chars("sk-12345678", 4), "5678");
        assert_eq!(last_chars("ab", 4), "ab");
        assert_eq!(last_chars("", 4), "");
    }

    #[test]
    fn the_debug_form_never_carries_the_key() {
        assert_eq!(format!("{:?}", key(9)), "SecretKey(…)");
    }
}
