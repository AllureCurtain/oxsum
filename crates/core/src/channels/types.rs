//! Types for channels.
use crate::billing::Price;
use crate::pools::{ChannelCredential, PoolCredential};
use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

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
