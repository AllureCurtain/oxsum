//! Types for config.
use oxsum_core::PriceBook;
use std::str::FromStr;

/// Whether this deployment lets people register themselves.
///
/// product.md: `invite` is the default, because a public instance should not let whoever
/// arrives first create an account; `open` is what a demo or a private instance wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signup {
    /// Registration is invitation-only — the default, so a public instance does
    /// not let whoever arrives first create an account.
    Invite,
    /// Anyone may register — the demo or private-instance shape.
    Open,
}

impl Signup {
    /// Parses `OXSUM_SIGNUP`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        raw.parse()
    }
}

impl FromStr for Signup {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "invite" => Ok(Self::Invite),
            "open" => Ok(Self::Open),
            other => Err(format!(
                "OXSUM_SIGNUP must be invite or open, got {other:?}"
            )),
        }
    }
}

/// Which backend `requestsPerMinute` counts inside (issue #498). `memory` — the
/// default — is the in-process `SlidingWindow` a single binary needs; `postgres`
/// counts the window in `oxsum.rate_windows`, so a deployment running more than
/// one instance behind a load balancer shares the count instead of
/// double-admitting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RateLimitBackend {
    /// The in-process `SlidingWindow` — the single-binary default.
    #[default]
    Memory,
    /// `PostgresRateLimiter` over `oxsum.rate_windows` — the shared backend a
    /// multi-instance deployment picks, on the database it already runs.
    Postgres,
}

impl RateLimitBackend {
    /// Parses `OXSUM_RATE_LIMIT_BACKEND`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        raw.parse()
    }
}

impl FromStr for RateLimitBackend {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "memory" => Ok(Self::Memory),
            "postgres" => Ok(Self::Postgres),
            other => Err(format!(
                "OXSUM_RATE_LIMIT_BACKEND must be memory or postgres, got {other:?}"
            )),
        }
    }
}

/// The first upstream channel a deployment starts with, and what its models cost.
///
/// In v1 one model maps to exactly one channel (product.md), so a deployment has exactly one of
/// these. It is the *bootstrap*: [`crate::app`] writes it into `oxsum.channels` when the database has
/// no channels yet, and after that the rows are the configuration (docs/decisions.md, "channels and
/// versioned prices"). A deployment can therefore describe its first channel here and change its
/// prices over the admin API, without ever editing the environment again.
#[derive(Clone)]
pub struct Gateway {
    base_url: String,
    api_key: String,
    book: PriceBook,
    destination_policy: oxsum_core::ProviderDestinationPolicy,
}
impl std::fmt::Debug for Gateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Gateway([provider credentials redacted])")
    }
}

impl Gateway {
    /// A channel described in code, which is what the tests build.
    #[must_use]
    pub fn new(base_url: &str, api_key: &str, book: PriceBook) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_owned(),
            api_key: api_key.to_owned(),
            book,
            destination_policy: Default::default(),
        }
    }

    /// Reads the bootstrap channel from the environment.
    ///
    /// `None` means the environment describes no channel, which is a valid way to run the wallet and
    /// also what a deployment does after it has configured channels over the admin API: the three
    /// variables are all absent and nothing is seeded.
    ///
    /// # Errors
    ///
    /// Refuses a half-configured channel, an address that is not an http(s) URL, and a model list
    /// [`PriceBook::from_json`] refuses. The server does not start rather than serve prices it
    /// would have had to guess.
    pub fn from_env() -> Result<Option<Self>, String> {
        let base_url = var("OXSUM_UPSTREAM_BASE_URL");
        let api_key = var("OXSUM_UPSTREAM_API_KEY");
        let models = var("OXSUM_MODELS");
        let parts = [
            (base_url.is_some(), "OXSUM_UPSTREAM_BASE_URL"),
            (api_key.is_some(), "OXSUM_UPSTREAM_API_KEY"),
            (models.is_some(), "OXSUM_MODELS"),
        ];
        if parts.iter().all(|(present, _)| !present) {
            return Ok(None);
        }
        if let Some((_, missing)) = parts.iter().find(|(present, _)| !present) {
            return Err(format!(
                "{missing} is not set: a gateway channel needs OXSUM_UPSTREAM_BASE_URL, \
                 OXSUM_UPSTREAM_API_KEY and OXSUM_MODELS together, or none of them"
            ));
        }
        let (base_url, api_key, models) = (
            base_url.unwrap_or_default(),
            api_key.unwrap_or_default(),
            models.unwrap_or_default(),
        );
        let url = reqwest::Url::parse(&base_url)
            .map_err(|error| format!("OXSUM_UPSTREAM_BASE_URL is not a URL: {error}"))?;
        if url.scheme() != "http" && url.scheme() != "https" {
            return Err(format!(
                "OXSUM_UPSTREAM_BASE_URL must be http or https, got {:?}",
                url.scheme()
            ));
        }
        let channel = var("OXSUM_UPSTREAM_NAME").unwrap_or_else(|| "upstream".to_owned());
        let book = PriceBook::from_json(&channel, &models)?;
        let policy = var("OXSUM_UPSTREAM_DESTINATION_POLICY")
            .map(|raw| {
                serde_json::from_str::<oxsum_core::ProviderDestinationPolicy>(&raw).map_err(|_| {
                    "OXSUM_UPSTREAM_DESTINATION_POLICY must be a provider network policy".to_owned()
                })
            })
            .transpose()?
            .unwrap_or_default();
        policy.endpoint(&base_url).map_err(|_| {
            "OXSUM_UPSTREAM_BASE_URL is not permitted by OXSUM_UPSTREAM_DESTINATION_POLICY"
                .to_owned()
        })?;
        let mut gateway = Self::new(&base_url, &api_key, book);
        gateway.destination_policy = policy;
        Ok(Some(gateway))
    }

    /// The provider network policy the channel's requests must satisfy, from
    /// `OXSUM_UPSTREAM_DESTINATION_POLICY`. Every request the gateway builds for
    /// this channel is checked against it before it is sent.
    pub fn destination_policy(&self) -> &oxsum_core::ProviderDestinationPolicy {
        &self.destination_policy
    }

    /// The channel's base URL, without a trailing slash. `/chat/completions` is appended to it.
    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// The upstream credential, sent as `Authorization: Bearer …`.
    #[must_use]
    pub fn api_key(&self) -> &str {
        &self.api_key
    }

    /// The models this channel serves, with their prices.
    #[must_use]
    pub fn book(&self) -> &PriceBook {
        &self.book
    }
}

/// One pinned witness key — what a `cosignature/v1` signature line under
/// `witness_url` must verify against (issue #259).
///
/// The pinset is the deployment's own claim about which keys are real: serving
/// it on the checkpoint endpoint lets a reader run the check without trusting
/// the server's verdict, while a verifier that distrusts the deployment can
/// substitute its own pinset — the same choice `GET /api/v1/log/key` already
/// offers for the operator's key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WitnessKey {
    /// The witness endpoint this pin applies to, as `OXSUM_WITNESS_URLS` names it.
    pub witness_url: String,
    /// The name the witness's cosignature lines carry (`— <name> <blob>`).
    pub key_name: String,
    /// The Ed25519 verifying key, hex.
    pub public_key: String,
    /// The cosignature selector — `SHA-256(name || '\n' || 0x04 || public)`'s
    /// first four bytes, hex. Validated against `key_name` + `public_key` at
    /// boot, so a misconfigured pin refuses to start rather than answering
    /// `BadSignature` forever.
    pub key_hash: String,
}

/// One trust root `OXSUM_WITNESS_TRUST` pins: a foreign log's origin and the
/// starting head this witness vouches forward from (issue #260).
///
/// The root is the out-of-band act — the head the operator independently
/// confirms the foreign log stands at before the first `/add-checkpoint`
/// arrives. A submission for an origin with no root is refused: there is no
/// trust-on-first-use, because a witness that accepts whatever arrives first
/// has already been made to forget a fork.
///
/// Pinning `size: 0` is the deliberate onboarding case: a witness holding a
/// size-0 root takes the first non-empty head it is offered on trust — every
/// log extends the empty tree, so there is nothing to prove — and vouches
/// forward from there. That is TOFU by explicit operator choice, which is how
/// a brand-new log is enrolled; pinning a real head is the stronger act for a
/// log whose history is already out there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WitnessTrust {
    /// The log's origin, as the note's first line carries it
    /// (`oxsum/ledgers/<tenant>` for an oxsum log, anything for a foreign one).
    pub origin: String,
    /// The starting tree size.
    pub size: u64,
    /// The starting head root, base64 — exactly as the note body carries it.
    pub root: String,
}

/// The deployment's own tlog-witness, opted into by `OXSUM_WITNESS_SIGNING_KEY`
/// (issue #260): the key it cosigns under, the name its signature lines carry,
/// and the trust roots `OXSUM_WITNESS_TRUST` seeds.
#[derive(Debug, Clone)]
pub struct WitnessServe {
    /// 32 bytes: the Ed25519 seed the witness's cosignatures are drawn from.
    pub seed: [u8; 32],
    /// The name the cosignature lines carry (`— <name> <blob>`), default
    /// `oxsum/witness`.
    pub key_name: String,
    /// The trust roots, one per foreign log this witness vouches for.
    pub trust: Vec<WitnessTrust>,
}

/// Public seller identity defaults, superseded by the owner-managed profile.
pub type Branding = oxsum_core::PublicBusinessProfile;

/// An environment variable that counts as unset when it is absent or blank.
pub(super) fn var(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}
