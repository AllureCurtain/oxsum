//! Terms for solana.
use super::chain::{ChainLookup, SanctionsScreen};
use super::pricing::{
    AssetTerms, DEFAULT_INTENT_TTL_SECS, PriceOracle, SolanaCluster, SolanaPricing,
};
use uuid::Uuid;

/// The rail's deployment: everything `verify` needs to decide whether a
/// transaction honors an intent, and everything `open_solana_deposit` needs
/// to write the intent's `meta`. Mirrors `SolanaConfig` in integrations so
/// core stays free of the HTTP type — the server hands the verifier one
/// already built from the environment.
///
/// `assets` is the whitelist `OXSUM_SOLANA_ASSETS` declares, in display
/// order; the flat `spl_token_mint`/`asset_decimals`/`rate_micro` fields
/// mirror the default asset's terms so an older caller (and an intent whose
/// `meta` predates the whitelist) keeps working — `terms_for_asset` is the
/// lookup a new caller takes.
#[derive(Clone)]
pub struct SolanaTerms {
    /// The deposit address every intent pays (`OXSUM_SOLANA_PAY_TO`) — one
    /// vault receives every asset; an SPL top-up lands in its ATA for the
    /// intent's mint.
    pub pay_to: String,
    /// The cluster the rail pays on (issue #1181) — what the `open` intent
    /// response answers so the wallet sends on the same network the rail's
    /// RPC pool verifies against. `MainnetBeta` by default; the config
    /// layer fills the validated figure, never a guessed one.
    pub cluster: SolanaCluster,
    /// The default asset's SPL mint — `None` when the default is native SOL.
    /// Kept for intents opened before the whitelist existed; new code reads
    /// [`SolanaTerms::terms_for_asset`].
    pub spl_token_mint: Option<String>,
    /// The default asset's base units per whole asset. `rate_micro` is per
    /// `10^asset_decimals` units — the conversion is mint-aware so a
    /// 6-decimal mint does not misprice by 1000× the way a fixed-1e9 SOL
    /// scale would.
    pub asset_decimals: u32,
    /// The default asset's locked rate: minor-credits per whole asset
    /// (`OXSUM_SOLANA_RATE_MICRO` for a volatile default,
    /// [`USD_PEGGED_RATE_MICRO`] for a pegged one).
    pub rate_micro: i64,
    /// The whitelist of payable assets (`OXSUM_SOLANA_ASSETS`, order =
    /// display order). `sol` and `usdc` are always present; `usdt` arrives
    /// with issue #1152. Never empty — `sol` alone is the floor.
    pub assets: Vec<AssetTerms>,
    /// The asset an open request that names no `asset` resolves —
    /// `OXSUM_SOLANA_DEFAULT_ASSET`, or the whitelist's first entry.
    /// `usdc` is the recommended mainnet default: its rate is fixed, so an
    /// intent that did not pick a side cannot be under-priced by SOL's drift.
    pub default_asset: String,
    /// Seconds a `pending` intent stays payable before the poll expires it.
    pub intent_ttl_secs: i64,
    /// The smallest `amount_minor` an intent may open for
    /// (`OXSUM_SOLANA_MIN_MINOR`, default 1).
    pub min_amount_minor: i64,
    /// The largest `amount_minor` an intent may open for
    /// (`OXSUM_SOLANA_MAX_MINOR`, default `i64::MAX` — unbounded).
    pub max_amount_minor: i64,
    /// The most intents one organization may open per minute
    /// (`OXSUM_SOLANA_OPENS_PER_MINUTE`, default 0 — unbounded). A bound
    /// against intent spam, applied per organization.
    pub opens_per_minute: i64,
}

impl SolanaTerms {
    /// The default TTL when a deployment does not state one.
    #[must_use]
    pub fn ttl(&self) -> i64 {
        if self.intent_ttl_secs > 0 {
            self.intent_ttl_secs
        } else {
            DEFAULT_INTENT_TTL_SECS
        }
    }

    /// The asset an open request named — `None` resolves the deployment's
    /// `default_asset` (never user input, so always resolvable); an unknown
    /// key resolves `None` so the route answers 400 rather than silently
    /// pricing a whitelist miss under the default.
    #[must_use]
    pub fn terms_for_asset(&self, key: Option<&str>) -> Option<AssetTerms> {
        let key = key.unwrap_or(&self.default_asset);
        self.assets.iter().find(|asset| asset.key == key).cloned()
    }

    /// Whether `mint` is a mint the whitelist accepts — the defensive half of
    /// verify: a locked intent `meta.splToken` naming a mint no configured
    /// asset carries is refused (issue #1140). `None` — native SOL — is
    /// always acceptable.
    #[must_use]
    pub fn mint_accepted(&self, mint: Option<&str>) -> bool {
        match mint {
            None => true,
            Some(mint) => self
                .assets
                .iter()
                .any(|asset| asset.spl_token_mint.as_deref() == Some(mint)),
        }
    }

    /// Builds the deployment terms around the whitelist — the constructor the
    /// config layer and tests share. `default_asset` falls back to the first
    /// entry when empty; the flat fields mirror the resolved default asset so
    /// pre-whitelist intents keep verifying under them.
    ///
    /// # Panics
    ///
    /// `assets` must not be empty — a rail with nothing payable is a config
    /// error `solana_of` refuses before this is ever built; tests build a
    /// one-asset `sol` whitelist for the legacy shape.
    #[must_use]
    pub fn new(
        pay_to: String,
        mut assets: Vec<AssetTerms>,
        mut default_asset: String,
        intent_ttl_secs: i64,
        min_amount_minor: i64,
        max_amount_minor: i64,
        opens_per_minute: i64,
    ) -> Self {
        assert!(!assets.is_empty(), "a solana rail needs at least one asset");
        if default_asset.is_empty() {
            default_asset = assets[0].key.clone();
        }
        let default = assets
            .iter()
            .find(|asset| asset.key == default_asset)
            .unwrap_or_else(|| {
                panic!("OXSUM_SOLANA_DEFAULT_ASSET {default_asset:?} is not in OXSUM_SOLANA_ASSETS")
            })
            .clone();
        Self {
            pay_to,
            cluster: SolanaCluster::MainnetBeta,
            spl_token_mint: default.spl_token_mint.clone(),
            asset_decimals: default.asset_decimals,
            rate_micro: default.rate_micro,
            assets: {
                assets.shrink_to_fit();
                assets
            },
            default_asset,
            intent_ttl_secs,
            min_amount_minor,
            max_amount_minor,
            opens_per_minute,
        }
    }

    /// Sets the cluster the rail pays on (issue #1181). `SolanaTerms::new`
    /// defaults to `MainnetBeta` — the production posture a devnet
    /// deployment overrides explicitly, never implicitly from a hint the
    /// config layer could not validate.
    #[must_use]
    pub fn with_cluster(mut self, cluster: SolanaCluster) -> Self {
        self.cluster = cluster;
        self
    }
}

/// What a `pending` solana deposit looks up by its `payment_ref`/`reference`.
/// `(deposit_id, organization_id, amount_minor)` — everything `credit_solana_
/// deposit` needs to resume the walk.
pub(super) type PendingIntent = (Uuid, Uuid, i64);

/// The rail's verifier: knows how to locate and validate a transfer on the
/// configured RPC endpoint against the deployment's terms. The actual RPC
/// client lives in `crates/integrations::solana` — this struct wraps whatever
/// `ChainLookup` the server built (the real client, or a test's stub), so
/// core never speaks JSON-RPC itself.
///
/// `SolanaTerms` is bundled in so `open`/`credit`/`poll` read their criteria
/// from one place rather than threading `pay_to`/`rate_micro` through every
/// call.
#[derive(Clone)]
pub struct SolanaRailVerifier {
    /// The chain lookup the verifier delegates `find_reference` /
    /// `validate_transfer` to.
    pub(super) chain: std::sync::Arc<dyn ChainLookup>,
    /// The deployment's acceptance criteria.
    pub(super) terms: SolanaTerms,
    /// How a volatile (`sol`) intent prices its `rate_micro` at open (issue
    /// #1139) — the static devnet stand-in or the oracle policy. A pegged
    /// intent never consults it.
    pub(super) pricing: SolanaPricing,
    /// The price oracle the open path samples for a `sol` intent; `None`
    /// under `SolanaPricing::Static` and whenever no oracle was bound — a
    /// `sol` open then refuses rather than falling back (issue #1139).
    pub(super) oracle: Option<std::sync::Arc<dyn PriceOracle>>,
    /// The sanctions screen the credit path runs on the located transfer's
    /// debited funding parties (issues #1144, #1178). `None` — the default —
    /// screens nothing: a deployment that never enabled
    /// `OXSUM_SOLANA_SANCTIONS_*` credits exactly as before.
    pub(super) sanctions: Option<std::sync::Arc<dyn SanctionsScreen>>,
}

impl std::fmt::Debug for SolanaRailVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SolanaRailVerifier")
            .field("pay_to", &self.terms.pay_to)
            .field("default_asset", &self.terms.default_asset)
            .field("pricing", &self.pricing)
            .field(
                "assets",
                &self
                    .terms
                    .assets
                    .iter()
                    .map(|asset| asset.key.as_str())
                    .collect::<Vec<_>>(),
            )
            .field("sanctions", &self.sanctions.is_some())
            .finish_non_exhaustive()
    }
}
