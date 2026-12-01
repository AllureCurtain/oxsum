//! The Solana deposit rail (issue #1117): a top-up paid in native SOL or a
//! whitelisted SPL token to the deployment's deposit address, credited once
//! the transfer is found and validated on-chain. Issue #1140 widened the rail
//! from one configured asset to a mint whitelist: `sol` and `usdc` are always
//! available, the customer picks one at intent-open, and the intent's `meta`
//! locks that asset's mint, decimals and rate.
//!
//! The flow follows the Solana Pay recipe: `POST /api/v1/topups/solana` opens
//! a `pending` deposit whose `meta` carries a unique `reference` account — a
//! throwaway address that only marks this intent — and the amount of SOL (or
//! SPL token, in its own minor units) the payment must deliver. The caller
//! pays it from any wallet; the rail then either polls `pending` deposits on
//! a periodic pass or answers `POST /api/v1/topups/solana/confirm` with the
//! caller-supplied signature, and each path runs the same verify: locate the
//! transaction that references the intent (`getSignaturesForAddress`), then
//! prove it honors the terms (`getTransaction` — recipient, amount, mint and
//! the `reference` marker itself).
//!
//! The `payment_ref` anchors on the `reference` address, so one intent opens
//! one deposit ever; the located transaction's signature lands in
//! `facilitator_tx_hash` and keys the ledger credit `solana:<signature>`, so
//! a re-delivered poll or a raced confirm credits nothing twice. The
//! `pending → confirmed → credited` walk, the `deposit.credited` event and
//! the `balance.low` latch-clear are the ones every rail shares.
//!
//! Pricing at open (issue #1139): a `sol` intent is oracle-priced — the open
//! samples the deployment's `PriceOracle` (Pyth Hermes in production —
//! `crates/integrations::pyth`) for the `Crypto.SOL/USD` quote, refuses a
//! quote older than `max_quote_age_secs` or with `conf/price` over
//! `max_conf_ratio`, converts the USD figure to `rate_micro` (minor-credits
//! per whole SOL at 1 USD = 1 credit) and locks it into the intent's `meta`
//! with the quote's `price`/`conf`/`publish_time` for audit. `verify` only
//! ever reads the locked `meta`, so a live-rate drift or oracle change cannot
//! retro-price a pending deposit. A USD-pegged asset needs no oracle — its
//! rate is the fixed `USD_PEGGED_RATE_MICRO` conversion. `OXSUM_SOLANA_
//! RATE_MICRO` survives only for the legacy single-asset form and a `sol`
//! whitelist entry behind the explicit devnet opt-in (`SolanaPricing::
//! Static`, wired by `OXSUM_SOLANA_DEVNET_STATIC_RATE=1`) — never a silent
//! mainnet fallback.
//!
//! Verified-but-unsettlable transfers no longer masquerade as `pending`
//! (issue #1142): a located transfer that underpays marks the deposit
//! `underpaid`, one that lands at/after the intent's `expiresAt` marks it
//! `late`, one that over-delivers credits the opened amount and marks the
//! row `overpaid` (`entry_id` still proves the credit), and `flagged` is the
//! status pre-credit screening (issue #1144) writes — all of them the
//! operator exception queue `GET /api/v1/admin/solana/exceptions` lists. The
//! expected figure is per-asset: `verify_locked` compares the delivered
//! amount against the intent's locked base units — lamports for `sol`, the
//! locked mint's units for an SPL asset. A refund is a pull payment, never
//! an auto-send: the operator opens it (`refund_pending`) — freezing the
//! payout's amount (`delivered − expected` on `overpaid`, `delivered` on
//! the rest) and asset into `meta.refund` (issue #1175) — the customer
//! names the refund address, the operator approves, the multisig pays
//! out-of-band in the asset the intent locked, and the recorded payout
//! signature closes the row (`refunded`) — but only once the signature
//! verifies on-chain: `getTransaction` must show a succeeded transaction
//! that paid the frozen refund address at least the frozen amount in the
//! locked asset.

use rand::Rng;
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

use crate::db::Db;
use crate::error::WalletError;
use crate::wallet::Wallet;
use crate::webhooks::DEPOSIT_CREDITED;
use crate::x402::{RailSettlement, RailVerifier, SettleRefusal, VerifiedPayment};

/// The rail `POST /api/v1/topups/solana` writes under.
pub const RAIL_SOLANA: &str = "solana";

/// The fixed `rate_micro` a USD-pegged asset locks: one whole asset unit (a
/// dollar's worth of USDC) buys one whole credit — `1_000_000` minor units.
/// Every asset with `usd_pegged()` set prices at parity, never an oracle
/// call; volatile assets like SOL price through `SolanaPricing` at open
/// (issue #1139).
pub const USD_PEGGED_RATE_MICRO: i64 = 1_000_000;

/// One Solana deposit-intent `open` may quote an intent this many seconds
/// before the poll expires it (default when the config omits it): Solana
/// Pay's own unbounded-poll guard, so a never-paid intent does not poll
/// forever. The 15-minute window the mainnet-readiness decision recorded
/// (issue #1117) — a customer paying by hand needs the time. The config's
/// `OXSUM_SOLANA_INTENT_TTL_SECS` default reads this same constant (issue
/// #1193) so the two layers can never drift to different defaults again.
pub const DEFAULT_INTENT_TTL_SECS: i64 = 900;

/// The defer-signal counting window (issue #1212): `meta.deferCount` grows at
/// most once per this many seconds, however many deferred verdicts land inside
/// it. The 15 s poll and every repeated customer confirm each defer a row the
/// chain cannot answer for, so a per-verdict count turned a ~5-minute
/// screening outage into a long-deferred alert; counted per window, the
/// figure reads "distinct 5-minute windows this row was seen deferring".
pub const SOLANA_DEFER_COUNT_WINDOW_SECS: i64 = 300;

/// The `deferCount` (distinct [`SOLANA_DEFER_COUNT_WINDOW_SECS`] windows) at
/// which a `pending` row counts as long-deferred — 12 windows is at least
/// ~55 minutes of deferral, an hour of sustained outage rather than a blip.
pub const SOLANA_LONG_DEFER_WINDOWS: i64 = 12;

/// The age of `meta.firstDeferredAt` past which a still-`pending` row counts
/// as long-deferred regardless of its count — the backstop for a verify that
/// defers only intermittently. An intent lives 15 minutes
/// ([`DEFAULT_INTENT_TTL_SECS`]); a row still deferring hours later is stuck.
pub const SOLANA_LONG_DEFER_AGE_HOURS: i64 = 6;

/// The finality grace on the expiry sweep (issue #1174): a poll pass marks an
/// intent `expired` only when its own verify *began* at/after
/// `expiresAt + SOLANA_EXPIRY_GRACE_SECS`. A payment that landed just before
/// the deadline may not be `finalized`-visible to the RPC yet when the verify
/// runs, so an `Unpaid` verdict taken inside the grace window is not a basis
/// to expire — the row stays `pending` and a later pass re-verifies. 120s
/// covers Solana's ~32-slot finality lag with headroom; it only delays the
/// expiry of a genuinely unpaid intent, never a credit.
const SOLANA_EXPIRY_GRACE_SECS: i64 = 120;

/// The SPL Token-2022 program id: a mint whose owner is this program is
/// refused at boot (issue #1140). Token-2022 mints carry extensions —
/// transfer fees, hooks, memo enforcement — the `token_delta` validation does
/// not model, so the whitelist rejects them before they can misprice or
/// mis-credit a deposit.
pub const TOKEN_2022_PROGRAM_ID: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";

/// The classic SPL Token program id — the *only* owner a whitelisted mint
/// may carry (issue #1182). The audit's refusal is a positive allowlist, not
/// a Token-2022 denylist: an account owned by the System program or any
/// other program is not a classic SPL mint and fails startup with the actual
/// owner named. Duplicated from `integrations::solana::SPL_TOKEN_PROGRAM_ID`
/// so core stays HTTP-free — the two are the same well-known program id.
pub const SPL_TOKEN_PROGRAM_ID: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";

/// How a `sol` intent prices its `rate_micro` at open (issue #1139). A
/// USD-pegged asset never consults this policy — its rate is the fixed
/// `USD_PEGGED_RATE_MICRO` conversion either way.
#[derive(Clone, Debug)]
pub enum SolanaPricing {
    /// The devnet/test stand-in behind the explicit
    /// `OXSUM_SOLANA_DEVNET_STATIC_RATE=1` opt-in — and the shape the legacy
    /// single-asset form keeps: the intent locks the configured `rate_micro`
    /// verbatim. Never a mainnet default: a `sol` whitelist entry without
    /// this flag and without an oracle bound refuses to open rather than
    /// silently fall back.
    Static,
    /// Oracle-priced: the open samples `PriceOracle::latest` for the
    /// deployment's `feed_id`, refuses a stale or wide-confidence quote, and
    /// converts the USD price to `rate_micro` at 1 USD = 1 credit.
    Oracle {
        /// The price feed the oracle is asked for — `Crypto.SOL/USD` on Pyth
        /// Hermes by default (`OXSUM_SOLANA_PYTH_FEED_ID`).
        feed_id: String,
        /// The oldest a quote's `publish_time` may be (seconds before now)
        /// and still price an intent — `OXSUM_SOLANA_PYTH_MAX_AGE_SECS`,
        /// default 60. Staler refuses the open; the quote is too old to lock.
        max_quote_age_secs: i64,
        /// The largest `conf/price` a quote may carry — `OXSUM_SOLANA_PYTH_
        /// MAX_CONF_RATIO`, default 0.01 (1%). Wider refuses: the oracle's own
        /// uncertainty band is too loose to lock a rate from.
        max_conf_ratio: f64,
    },
}

/// A single oracle price quote, in the shape Pyth Hermes answers: `price` and
/// `conf` are integers scaled by `10^expo`, so `price * 10^expo` is the USD
/// figure and `conf/price` the relative uncertainty. Core keeps the raw
/// integer fields — the conversion and the freshness/confidence gates live
/// here so the integrations client stays a thin parser.
#[derive(Debug, Clone, Copy)]
pub struct OracleQuote {
    /// The quoted price, scaled by `10^expo` (e.g. 20493000000 at expo -8 =
    /// USD 204.93).
    pub price: i64,
    /// The oracle's confidence interval around `price`, same scaling —
    /// `conf/price` is the relative uncertainty the gate checks.
    pub conf: i64,
    /// The base-10 exponent `price`/`conf` are scaled by (typically negative).
    pub expo: i32,
    /// When the oracle published this quote, seconds since the Unix epoch —
    /// the freshness the staleness gate judges.
    pub publish_time: i64,
}

impl OracleQuote {
    /// The quote as minor-credits per whole asset at 1 USD = 1 credit
    /// (`rate_micro`): `price * 10^(expo+6)` computed in integers — a USD
    /// price of `price*10^expo` is `price*10^(expo+6)` minor-credits. `None`
    /// when the quote is non-positive or the scale overflows `i64`.
    #[must_use]
    pub fn to_rate_micro(&self) -> Option<i64> {
        if self.price <= 0 {
            return None;
        }
        let shift = i64::from(self.expo).checked_add(6)?;
        let scaled = if shift >= 0 {
            self.price
                .checked_mul(10_i64.checked_pow(u32::try_from(shift).ok()?)?)?
        } else {
            // Round toward zero — the seller's side: an inexact price floors
            // the rate, never rounds a customer's cost up.
            self.price
                .checked_div(10_i64.checked_pow(u32::try_from(-shift).ok()?)?)?
        };
        if scaled <= 0 {
            return None;
        }
        Some(scaled)
    }

    /// `conf/price` — the relative uncertainty the confidence gate checks.
    /// `f64` is exact enough here: the bound is a ratio comparison, not a
    /// money figure.
    #[must_use]
    pub fn conf_ratio(&self) -> f64 {
        if self.price <= 0 {
            return f64::INFINITY;
        }
        self.conf as f64 / self.price as f64
    }
}

/// The seam the open path asks for a fresh price, mirroring `ChainLookup`'s
/// object-safe shape so core stays HTTP-free and tests stub it in-process.
/// `crates/integrations::pyth::PythClient` is the production impl.
pub trait PriceOracle: std::fmt::Debug + Send + Sync {
    /// The freshest quote the oracle holds for `feed_id` — `None` when the
    /// oracle cannot answer (transport failure, unknown feed). A `None`
    /// answer refuses the open exactly like a stale quote does: a `sol`
    /// intent is priced by the oracle or not opened at all.
    fn latest<'a>(
        &'a self,
        feed_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<OracleQuote>> + Send + 'a>>;
}

/// What an open resolved for the intent's `rate_micro`: the figure plus the
/// provenance `meta` records for audit.
#[derive(Debug, Clone)]
pub enum LockedRate {
    /// A statically-priced rate — the configured devnet figure or a pegged
    /// asset's fixed parity: `meta.rateSource = "config"`.
    Static {
        /// Minor-credits per whole asset unit.
        rate_micro: i64,
    },
    /// An oracle-priced rate: `meta.rateSource = "pyth"` and the quote's own
    /// `price`/`conf`/`expo`/`publish_time` ride in `meta` so the locked
    /// figure can be re-derived and audited against what the oracle answered.
    Oracle {
        /// Minor-credits per whole asset, converted from the quote.
        rate_micro: i64,
        /// The quote the rate was priced from.
        quote: OracleQuote,
    },
}

impl LockedRate {
    /// Minor-credits per whole asset unit — the figure `solLamports` and the
    /// settle-side conversion price at.
    #[must_use]
    pub fn rate_micro(&self) -> i64 {
        match self {
            Self::Static { rate_micro } | Self::Oracle { rate_micro, .. } => *rate_micro,
        }
    }

    /// The `rateSource` `meta` records — `"config"` for a static figure,
    /// `"pyth"` for an oracle-priced one.
    #[must_use]
    pub fn source(&self) -> &'static str {
        match self {
            Self::Static { .. } => "config",
            Self::Oracle { .. } => "pyth",
        }
    }
}

/// One payable asset's terms inside the whitelist (issue #1140): the key the
/// open request names (`"sol"`, `"usdc"`, …), the SPL mint a top-up in it
/// must pay (`None` for native SOL), its base-unit scale, and the rate its
/// intents lock — minor-credits per whole asset, `10^asset_decimals` base
/// units. For a volatile asset (native SOL) `rate_micro` is the static
/// fallback the `SolanaPricing::Static` policy locks; under the oracle policy
/// the open re-prices it through `SolanaRailVerifier::resolve_rate` and locks
/// the quote-derived figure instead (issue #1139).
#[derive(Debug, Clone)]
pub struct AssetTerms {
    /// The asset's lowercase key — the `asset` an open request names and the
    /// `OXSUM_SOLANA_ASSETS` entry / `OXSUM_SOLANA_MINT_<KEY>` suffix.
    pub key: String,
    /// The SPL mint a top-up in this asset must pay, or `None` for native
    /// SOL — a whitelist entry named `sol` always has `None`.
    pub spl_token_mint: Option<String>,
    /// Base units per whole asset (`10^asset_decimals`, 9 for SOL / 6 for
    /// USDC). For an SPL asset the boot reads the figure from the mint's
    /// on-chain account rather than trusting an operator's declaration.
    pub asset_decimals: u32,
    /// Minor-credits per whole asset the intent locks. USD-pegged assets
    /// (every SPL mint on the whitelist that is not a volatile asset) hold
    /// [`USD_PEGGED_RATE_MICRO`]; a volatile asset holds the configured
    /// `OXSUM_SOLANA_RATE_MICRO` the `Static` policy locks — under the oracle
    /// policy the open re-prices it and locks the resolved figure instead
    /// (issue #1139).
    pub rate_micro: i64,
}

impl AssetTerms {
    /// Whether the asset prices at the fixed USD parity — every SPL mint on
    /// the whitelist today: native SOL is the only volatile asset, and
    /// `sol` is the only key with a `None` mint. A non-`sol` key without a
    /// mint is a config error, so this reads off the mint's presence alone.
    #[must_use]
    pub fn usd_pegged(&self) -> bool {
        self.spl_token_mint.is_some()
    }

    /// Whether an intent in this asset resolves its rate through the
    /// deployment's [`SolanaPricing`] policy at open — the inverse of
    /// `usd_pegged`: a volatile asset (native SOL) prices from the oracle or
    /// the devnet static rate, a pegged one never calls the oracle.
    #[must_use]
    pub fn needs_oracle(&self) -> bool {
        self.spl_token_mint.is_none()
    }
}

/// The Solana cluster the rail pays on (issue #1181). Solana addresses are
/// identical across clusters — a devnet deposit address and a mainnet one
/// are indistinguishable — so the intent's own `cluster` is what a wallet or
/// page reads to know which network the payment must land on. The deployment
/// declares it once: `OXSUM_SOLANA_CLUSTER` when set, else the config derives
/// it from the RPC endpoints' shape and refuses the boot when an explicit
/// value disagrees with them — a `devnet` declaration over mainnet-shaped
/// endpoints would send the page's `cluster=devnet` while the rail's own
/// verifier reads mainnet, which is the misdirection this field exists to
/// prevent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolanaCluster {
    /// The production cluster (`mainnet-beta`) — the default an
    /// unannotated endpoint resolves to, matching Solana Pay's own
    /// omission of `cluster` on mainnet URLs.
    MainnetBeta,
    /// The public devnet — local test-validators included (their RPC is a
    /// localhost endpoint, which the config reads as non-mainnet-shaped).
    Devnet,
    /// The public testnet.
    Testnet,
}

impl SolanaCluster {
    /// The lowercase name the API and the Solana Pay `cluster` parameter
    /// carry: `mainnet-beta`, `devnet`, `testnet`.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::MainnetBeta => "mainnet-beta",
            Self::Devnet => "devnet",
            Self::Testnet => "testnet",
        }
    }

    /// Parses the `OXSUM_SOLANA_CLUSTER` spelling — `mainnet-beta`,
    /// `devnet` or `testnet`, `mainnet`/`beta`/`main` tolerated as the
    /// common shorthand for the production cluster. `None` on anything
    /// else: the caller names the variable in its startup error, and this
    /// keeps the list of accepted spellings in exactly one place.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mainnet-beta" | "mainnet" | "main" | "beta" => Some(Self::MainnetBeta),
            "devnet" | "dev" => Some(Self::Devnet),
            "testnet" | "test" => Some(Self::Testnet),
            _ => None,
        }
    }

    /// The cluster's `getGenesisHash` — the chain's own fingerprint the boot
    /// confirms against (issue #1203). The endpoints' URLs only *hint* at a
    /// cluster; this is the value the network itself reports, so a backend
    /// behind an ambiguous URL is pinned by what it answers, not what its
    /// address spells. A local test-validator shares devnet's hash (it is a
    /// devnet fork). `None` for a cluster the boot cannot name a canonical
    /// hash for — treated as unconfirmed, never a pass.
    #[must_use]
    pub fn genesis_hash(&self) -> Option<&'static str> {
        match self {
            Self::MainnetBeta => Some("5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"),
            Self::Devnet => Some("EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG"),
            Self::Testnet => Some("4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY"),
        }
    }
}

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
type PendingIntent = (Uuid, Uuid, i64);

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
    chain: std::sync::Arc<dyn ChainLookup>,
    /// The deployment's acceptance criteria.
    terms: SolanaTerms,
    /// How a volatile (`sol`) intent prices its `rate_micro` at open (issue
    /// #1139) — the static devnet stand-in or the oracle policy. A pegged
    /// intent never consults it.
    pricing: SolanaPricing,
    /// The price oracle the open path samples for a `sol` intent; `None`
    /// under `SolanaPricing::Static` and whenever no oracle was bound — a
    /// `sol` open then refuses rather than falling back (issue #1139).
    oracle: Option<std::sync::Arc<dyn PriceOracle>>,
    /// The sanctions screen the credit path runs on the located transfer's
    /// debited funding parties (issues #1144, #1178). `None` — the default —
    /// screens nothing: a deployment that never enabled
    /// `OXSUM_SOLANA_SANCTIONS_*` credits exactly as before.
    sanctions: Option<std::sync::Arc<dyn SanctionsScreen>>,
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

/// The seam the verifier talks to: the two calls the Solana Pay recipe needs,
/// expressed on the deployment's configured RPC. `crates/integrations::
/// A chain lookup's verdict is only as good as its ability to reach the
/// chain: `Err` means the lookup *could not answer* (transport failure, RPC
/// refusal, an endpoint pool with nothing healthy), never "the transfer does
/// not exist". The distinction is load-bearing for the expiry sweep (issue
/// #1174): an `Ok` empty/None is the only "not paid" a sweep may act on —
/// `Err` must defer the row, not expire it.
#[derive(Debug)]
pub struct LookupError(pub String);

impl std::fmt::Display for LookupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LookupError {}

/// solana::SolanaRpcClient` is the production impl; tests stub it in-process.
/// Object-safe boxed futures so `Config` can hold `Arc<dyn ChainLookup>`.
pub trait ChainLookup: std::fmt::Debug + Send + Sync {
    /// `getSignaturesForAddress(reference)`: the newest confirmed
    /// transactions touching the intent's marker, newest first — a Vec, not a
    /// single hit, because a later dishonoring transaction on the same marker
    /// must not mask an earlier honoring one (the verifier walks the list and
    /// tries each until one validates). `Ok(vec![])` means none has landed
    /// yet — the only "not paid" a sweep may act on. `Err` means the lookup
    /// could not answer (transport/RPC failure) and the caller must defer,
    /// never treat it as unpaid (issue #1174).
    fn find_reference<'a>(
        &'a self,
        reference: &'a str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Vec<String>, LookupError>> + Send + 'a>,
    >;

    /// `getTransaction(signature)`: prove the located transaction is the
    /// intent's paying transfer — the `reference` marker present, the
    /// transaction succeeded, the recipient's balance delta computable on
    /// the locked mint. `Ok(None)` means it is definitively not this intent's
    /// payment (failed transaction, wrong recipient, wrong mint, missing
    /// marker). `Err` means the lookup could not confirm — a transport/RPC
    /// failure, or a cross-confirm that disagreed or had no healthy second
    /// endpoint (issue #1174): the caller must defer, never treat it as
    /// unpaid. The delivered amount is *reported*, not judged: the verifier
    /// compares `ValidatedTransfer.delivered` against `ExpectedTransfer.amount`
    /// — the locked asset's base units — so an under-delivery can be told
    /// apart from "no payment yet" (issue #1142).
    fn validate_transfer<'a>(
        &'a self,
        signature: &'a str,
        expected: &'a ExpectedTransfer,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<Option<ValidatedTransfer>, LookupError>>
                + Send
                + 'a,
        >,
    >;

    /// `getTransaction(signature)`: prove the submitted transaction is the
    /// refund's on-chain payout (issue #1175) — the `validate_transfer`
    /// counterpart for money *out* of `payTo`. The payout carries no
    /// `reference` marker (the runbook deliberately never reuses the
    /// deposit's marker), so the proof is: the transaction exists and
    /// succeeded, and `expected.recipient` — the customer's frozen refund
    /// address — gained a computable balance delta on `expected.
    /// spl_token_mint` (the lamport delta for native SOL, the token-account
    /// delta for an SPL mint). `None` means the transaction does not prove
    /// the payout — nonexistent, failed, wrong recipient, wrong mint. The
    /// delivered figure is *reported*, not judged: `solana_complete_refund`
    /// compares it against the refund amount the lifecycle froze.
    ///
    /// The default is the same empty answer a `ChainLookup` without a payout
    /// impl gives — and it fails closed: a lookup that cannot prove the
    /// payout refuses the completion, never silently closes the refund.
    fn validate_payout<'a>(
        &'a self,
        _signature: &'a str,
        _expected: &'a ExpectedPayout,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<ValidatedTransfer>> + Send + 'a>>
    {
        Box::pin(async { None })
    }

    /// A whitelisted SPL mint's on-chain decimals — `getAccountInfo(mint)`
    /// read once per mint at boot so a declared figure that disagrees with
    /// the real mint refuses startup (issue #1129); with the multi-asset
    /// whitelist the figure is authoritative, never operator-declared
    /// (issue #1140). The lookup validates the classic SPL mint layout
    /// before answering — exact 82-byte data, `isInitialized` set — so a
    /// truncated or uninitialized mint answers `None` and refuses the boot
    /// (issue #1182). `None` when the lookup cannot answer or the account is
    /// not a well-formed mint; never called for native SOL (there is no mint
    /// to read). It is never on the per-request path.
    fn mint_decimals<'a>(
        &'a self,
        _mint: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<u32>> + Send + 'a>> {
        Box::pin(async { None })
    }

    /// The program that owns the mint account — the Token or Token-2022
    /// program id `getAccountInfo` reports as `owner`. The boot reads it once
    /// per whitelisted SPL mint and refuses a Token-2022 mint: extensions the
    /// rail does not model (transfer fees, hooks, required memos) could
    /// misprice or mis-credit a deposit (issue #1140). `None` when the lookup
    /// cannot answer.
    fn mint_owner<'a>(
        &'a self,
        _mint: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + 'a>> {
        Box::pin(async { None })
    }

    /// `getGenesisHash`: the cluster fingerprint the boot confirms against
    /// (issue #1203). The endpoints' URL keywords only *imply* a cluster — a
    /// Helius mainnet URL could be pointed at a devnet backend, or a local
    /// validator at either — so the boot reads the chain's own answer and
    /// refuses to serve when it disagrees with the cluster `terms` resolved.
    /// `None` when the lookup cannot answer or has no impl; the caller treats
    /// a non-answer as "unconfirmed" the way `mint_decimals` treats a missing
    /// mint — the boot refuses rather than serve an unpinned network.
    fn genesis_hash<'a>(
        &'a self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + 'a>> {
        Box::pin(async { None })
    }

    /// The reconciliation scan's on-chain half (issue #1149): walk the
    /// deposit address's `getSignaturesForAddress` history — newest first,
    /// paginated, bounded at `max_signatures` — and keep only the transactions
    /// that actually *paid* the address: a positive balance delta in any
    /// whitelisted asset (native lamports or a configured SPL mint), a
    /// successful transaction, never judged against a `reference` marker
    /// (the scan exists precisely to find the payments that carried none).
    /// `getTransaction` is fetched once per candidate — the bound on
    /// `max_signatures` is what keeps the walk polite on a busy vault.
    ///
    /// The [`ScanWalk`] reports the walk's real coverage: `walked` is how many
    /// signatures were inspected (≠ the credited count — the report's
    /// `scanned` figure was wrong before issue #1188), `credited` one entry
    /// per whitelisted asset a transaction delivered into the vault (a single
    /// transaction that pays both SOL and an SPL mint reports twice), and
    /// `history_bounded` whether the walk stopped at the bound while older
    /// history may remain.
    /// A lookup that cannot answer returns an empty walk: an unreachable
    /// endpoint reads as "nothing found", exactly like `find_reference`'s
    /// contract — the scan is a report, never a credit path, so a blind
    /// answer is a quiet miss, not a wrong write. The default is the same
    /// empty answer a `ChainLookup` without a scan impl gives.
    fn scan_received<'a>(
        &'a self,
        _max_signatures: usize,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ScanWalk> + Send + 'a>> {
        Box::pin(async { ScanWalk::default() })
    }
}

/// The reconciliation scan's coverage report (issue #1188): what one
/// `ChainLookup::scan_received` walk actually did. The three figures answer
/// distinct questions the old "list of transfers" conflated — `walked` is
/// the signatures inspected, `credited` the paying transfers found among
/// them, `history_bounded` the truncation signal.
#[derive(Debug, Clone, Default)]
pub struct ScanWalk {
    /// How many `payTo` signature-history entries the walk inspected (one
    /// `getTransaction` each), bounded at `max_signatures`.
    pub walked: usize,
    /// The transfers that delivered value into the vault in a whitelisted
    /// asset — one entry per (signature, asset) pair, so a transaction that
    /// pays SOL *and* an SPL mint in one shot reports both legs.
    pub credited: Vec<ScannedTransfer>,
    /// Whether the walk stopped at `max_signatures` while more signature
    /// history may exist beyond the bound — `false` when the history ended
    /// on its own (a short page).
    pub history_bounded: bool,
}

/// One on-chain transfer the reconciliation scan surfaced (issue #1149): a
/// transaction in `payTo`'s signature history that delivered value to the
/// deposit address — the row the operator diffs against the recorded
/// deposits. `asset` names the whitelist key the delta counted in (`None`
/// means the delta was native SOL — the `sol` arm of the whitelist always
/// has no mint), `delivered` its base units.
#[derive(Debug, Clone)]
pub struct ScannedTransfer {
    /// The transaction's signature.
    pub signature: String,
    /// The transaction's on-chain `blockTime` (seconds since the Unix epoch)
    /// — when the chain itself recorded the transfer.
    pub block_time: Option<i64>,
    /// The whitelist asset key the delivered delta counts in — `sol` for a
    /// lamport delta, an SPL key like `usdc` for a token one. `None` when the
    /// delta could not be attributed to a configured asset (a shape the scan
    /// still reports — the operator investigates it by hand).
    pub asset: Option<String>,
    /// What the transaction delivered to the deposit address, in `asset`'s
    /// base units.
    pub delivered: i64,
    /// The payer's address when the transaction's shape yields one — the
    /// first of the debited funding parties `ValidatedTransfer.payers` names,
    /// `None` when it yields none. The report carries one representative;
    /// screening the whole set is the credit path's job.
    pub payer: Option<String>,
}

/// The demand a `pending` intent places on the chain-side transfer, mirroring
/// `integrations::solana::ExpectedTransfer` without importing the HTTP type.
#[derive(Debug, Clone)]
pub struct ExpectedTransfer {
    /// The deposit address the transfer must pay.
    pub recipient: String,
    /// The amount it must deliver (lamports, or the SPL mint's base units).
    pub amount: i64,
    /// The SPL mint it must spend, or `None` for native SOL.
    pub spl_token_mint: Option<String>,
    /// The intent's `reference` marker the transaction must carry.
    pub reference: String,
}

/// The demand a refund's payout places on the chain-side transaction (issue
/// #1175), mirroring `integrations::solana::ExpectedPayout` without
/// importing the HTTP type. Unlike [`ExpectedTransfer`] there is no
/// `reference`: the refund payout deliberately never reuses the deposit's
/// marker, so the proof keys on recipient + mint alone, and
/// `solana_complete_refund` judges the reported `delivered` against the
/// amount the lifecycle froze into `meta.refund`.
#[derive(Debug, Clone)]
pub struct ExpectedPayout {
    /// The customer's frozen refund address the payout must pay
    /// (`meta.refundAddress`).
    pub recipient: String,
    /// The SPL mint the payout must spend, or `None` for native SOL — the
    /// asset the intent locked (`meta.refund.mint`/`meta.splToken`).
    pub spl_token_mint: Option<String>,
    /// The vault the payout must leave from — the intent's `payTo`. The proof
    /// demands it appear among the transaction's debited funding parties: a
    /// refund a third party paid the customer direct never empties the vault
    /// the row believes it closed (issue #1175). For SOL `source` itself signs
    /// a debit; for SPL the debited token account's owner is `source`.
    pub source: String,
}

/// A located-and-validated transfer, mirroring `integrations::solana::
/// ValidatedTransfer`.
#[derive(Debug, Clone)]
pub struct ValidatedTransfer {
    /// The transaction's signature.
    pub signature: String,
    /// The amount it delivered, in the asset's own minor units.
    pub delivered: i64,
    /// The on-chain `blockTime` — when the chain recorded the transfer.
    /// Expiry is judged against this, not the server's clock.
    pub block_time: Option<i64>,
    /// Every debited funding party of the payment (issues #1144, #1178) —
    /// for native SOL each signer whose lamport balance fell (the funding
    /// source(s) and the fee payer), for SPL each debited token account's
    /// owner. Pre-credit screening runs on *every* listed address so a
    /// sanctioned source cannot hide behind a clean relayer. Empty when the
    /// transaction's shape yields none; the screening seam treats an empty
    /// list as unscreenable and the credit path then decides by the
    /// deployment's fail policy.
    pub payers: Vec<String>,
}

/// The verdict a [`SanctionsScreen`] returns for one payer address (issue
/// #1144). `Clear` credits; `Flagged` parks the deposit for operator review;
/// `TemporarilyUnavailable` is *not* clear — a screening service that cannot
/// answer must not open the gate (deny-until-cleared), so the deposit stays
/// `pending` and the next pass retries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenVerdict {
    /// No screen flagged the address.
    Clear,
    /// A screening source named the address: `source` says which (`ofac-sdn`
    /// for the local list, `chainalysis` for the external API), `reason` the
    /// human-readable hit detail a reviewer reads.
    Flagged {
        /// Which screening source produced the hit (`ofac-sdn`,
        /// `chainalysis`).
        source: String,
        /// The hit's detail — the SDN entry, the Chainalysis identifications
        /// count — so an operator reviewing the queue sees why it flagged.
        reason: String,
        /// The payer address the source flagged. Screening walks every
        /// debited funding party (issue #1178); this names the one that hit
        /// so `meta.screening` records the actual flag, not just the
        /// representative `payerAddress` (issue #1204).
        address: String,
    },
    /// The external screen could not answer (transport error, non-200,
    /// unreadable body). Deliberately not `Clear`: a deployment that requires
    /// screening keeps the deposit `pending` until a screen answers.
    TemporarilyUnavailable,
}

/// The seam the rail screens a payer address through before crediting (issue
/// #1144): object-safe boxed futures like [`ChainLookup`], so `Config` holds
/// `Arc<dyn SanctionsScreen>` and tests stub it in-process.
/// `crates/integrations::sanctions::CompositeSanctions` is the production
/// impl — the local OFAC list plus the Chainalysis API behind one TTL cache.
pub trait SanctionsScreen: std::fmt::Debug + Send + Sync {
    /// Screens one payer address. Implementations combine their sources
    /// internally; the caller only ever sees one verdict.
    fn screen<'a>(
        &'a self,
        address: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ScreenVerdict> + Send + 'a>>;
}

/// What `verify_locked` found on the intent's marker (issue #1142): the
/// credit path's three-way verdict, so a located-but-short transfer and "no
/// payment yet" no longer share one answer.
#[derive(Debug)]
pub enum SolanaVerification {
    /// A transfer that honors the intent was located — `delivered ≥ expected`
    /// in the locked asset's base units. The [`VerifiedPayment`]'s context
    /// carries `signature`, `delivered`, `expected` (base units),
    /// `receivedCredits` and `blockTime`; `delivered > expected` is the
    /// overpayment the credit path marks `overpaid` after the credit runs.
    Honoring(VerifiedPayment),
    /// Paying transfers were located on the marker but every one delivered
    /// under the asked amount. The [`VerifiedPayment`] names the best of them
    /// — the largest `delivered` — in its `payer`/`context.signature`, and
    /// its context carries the same fields as the honoring arm's, so the
    /// queue row records what the chain actually sent. The deposit marks
    /// `underpaid` rather than looping forever.
    Short(VerifiedPayment),
    /// No paying transfer was located — the chain provably has no honoring
    /// transfer on the marker: the signature list is empty, or every located
    /// transaction was definitively not this intent's payment. This is the
    /// only verdict the expiry sweep may act on (issue #1174).
    Unpaid,
    /// The walk could not reach a verdict — a lookup error (`find_reference`
    /// transport/RPC failure) or a located candidate that could not be
    /// confirmed (`validate_transfer` transport failure, or a cross-confirm
    /// that disagreed or went unreachable). NOT unpaid: the row must stay
    /// `pending` for the next pass and must never feed the expiry sweep
    /// (issue #1174 — a deferred verdict that expires would strand a payment
    /// whose only fault was a sick endpoint).
    Deferred,
}

/// What `credit_solana_deposit` did with the deposit it was handed (issue
/// #1142) — the confirm route maps each arm onto an HTTP answer and the poll
/// counts them.
#[derive(Debug)]
pub enum SolanaCredit {
    /// The ledger credit ran — fresh or replayed under `solana:<signature>`.
    /// The deposit reads `credited`, or `overpaid` when the located transfer
    /// over-delivered (the credit still booked the opened amount).
    Credited(crate::wallet::Receipt),
    /// A paying transfer was located but delivered under the asked amount —
    /// the deposit is now `underpaid`, queued for the operator.
    Underpaid,
    /// A paying transfer was located whose on-chain `blockTime` is at/after
    /// the intent's `expiresAt` — the deposit is now `late`.
    Late,
    /// The located transfer honored the intent's terms but its payer hit a
    /// sanctions screen — the deposit is parked `flagged` for operator
    /// review (issue #1144): never credited by this walk, never auto-
    /// refunded. A replayed walk over an already-`flagged` row answers the
    /// same verdict — the confirm route maps it to a named conflict, never
    /// the "unknown intent" 404 the caller reads as still-settling (issue
    /// #1184).
    Flagged,
    /// The deposit was no longer `pending` — a raced poll or confirm already
    /// walked it. The no-op replay `Ok(None)` used to mean.
    Settled,
    /// The verify proved the intent is *not yet paid*: the chain has no
    /// honoring transfer on the marker. The only outcome the expiry sweep may
    /// act on (issue #1174) — the poll turns it into a sweep candidate keyed
    /// to the verify's own timestamp against `expiresAt + GRACE`.
    Unpaid,
    /// The walk could not reach a verdict — a chain RPC failure, a
    /// cross-confirm that disagreed or went unreachable, a payer the screen
    /// could not answer for, or a missing `blockTime`. NOT unpaid: the row
    /// stays `pending` for the next pass and never feeds the expiry sweep
    /// (issue #1174). The confirm route still maps it to the ordinary refusal
    /// (HTTP semantics unchanged).
    Deferred,
}

/// The statuses the Solana rail writes beyond every rail's shared walk
/// (issue #1142, migration 0135). `flagged` is reserved for pre-credit
/// sanctions screening (issue #1144): the status and its queue surface exist
/// now, the screening writes it later.
pub mod status {
    /// A located transfer delivered under the intent's asked amount.
    pub const UNDERPAID: &str = "underpaid";
    /// A located transfer delivered over the asked amount — the opened
    /// amount still credited (`entry_id` is set).
    pub const OVERPAID: &str = "overpaid";
    /// The paying transaction's `blockTime` is at/after `expiresAt`.
    pub const LATE: &str = "late";
    /// Held for operator review by pre-credit screening (issue #1144).
    pub const FLAGGED: &str = "flagged";
    /// An operator opened a pull-payment refund; the deposit awaits the
    /// customer's refund address, approval or the recorded payout.
    pub const REFUND_PENDING: &str = "refund_pending";
    /// The refund's payout signature is recorded; the deposit is closed.
    pub const REFUNDED: &str = "refunded";
    /// Every status the exception queue lists — the refund lifecycle's own
    /// states included.
    pub const EXCEPTIONS: &[&str] = &[UNDERPAID, OVERPAID, LATE, FLAGGED, REFUND_PENDING, REFUNDED];
    /// The statuses a refund may open on — the verified-but-owed states.
    /// `refund_pending` is deliberately absent: re-requesting an open refund
    /// replays it rather than re-entering the queue.
    pub const REFUNDABLE: &[&str] = &[UNDERPAID, OVERPAID, LATE, FLAGGED];
}

/// One exception-queue row (issue #1142): what the operator list and the
/// customer's own deposit view read. `asset` names the whitelist key the
/// intent locked — the denomination `delivered`/`expected` count in — and
/// the verification figures ride `meta`: `delivered`/`expected` are that
/// asset's own base units, while `received_minor` is the delivered figure
/// converted back to minor-credits at the intent's locked rate.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SolanaExceptionDeposit {
    /// The deposit's own id.
    pub deposit_id: Uuid,
    /// The organization the deposit belongs to.
    pub organization_id: Uuid,
    /// Its display name, so an operator row reads without a second lookup.
    pub organization: String,
    /// The deposit's status — one of [`status::EXCEPTIONS`] when it reached
    /// the queue, `pending`/`credited`/… while it still walks the shared
    /// path.
    pub status: String,
    /// The whitelist asset the intent locked (`meta.asset`, or the
    /// deployment's default for a pre-whitelist row) — the denomination
    /// `delivered`/`expected` count in and the refund repays.
    pub asset: Option<String>,
    /// The intent's `reference` marker (`payment_ref`).
    pub payment_ref: String,
    /// The credit amount the intent opened for, minor units.
    pub amount_minor: i64,
    /// What the located transfer was worth in minor-credits at the locked
    /// rate — the shortfall or the surplus figure beside `amount_minor`.
    pub received_minor: Option<i64>,
    /// What the transfer delivered, in the locked asset's own base units.
    pub delivered: Option<i64>,
    /// What the intent demanded, in the locked asset's own base units.
    pub expected: Option<i64>,
    /// The SPL mint the intent priced in, or `None` for native SOL.
    pub spl_token: Option<String>,
    /// The rate the intent locked (`meta.rateMicro`): minor-credits per whole
    /// `asset`. `None` on a row opened before the field was recorded — the
    /// pre-whitelist legacy shape.
    pub rate_micro: Option<i64>,
    /// The paying transaction's signature — the spent anchor
    /// `deposits_solana_tx_hash` guards.
    pub signature: Option<String>,
    /// The payer address the rail attributed — `meta.payerAddress`, which
    /// every terminal write merges from the verify context (issue #1186),
    /// falling back to `meta.screening.address` on a `flagged` row parked
    /// before the merge landed (on a post-#1204 flag that field names the
    /// *flagged* party, which is the address a reviewer attributes anyway).
    /// `None` on a `pending` row that never recorded one; the CSV column
    /// documents its provenance.
    pub payer: Option<String>,
    /// The ledger entry that credited the wallet, when the deposit credited
    /// (the `overpaid` case: the credit stands, the surplus is what a refund
    /// returns).
    pub entry_id: Option<Uuid>,
    /// The customer's pull-payment refund address, once supplied — never
    /// derived from the paying transaction.
    pub refund_address: Option<String>,
    /// The refund record `meta.refund` walks: `requestedBy`/`requestedAt`/
    /// `reason` at open, `addressedAt`, `approvedBy`/`approvedAt` and
    /// `completedAt` along the lifecycle — plus the frozen `amount`/`asset`/
    /// `mint` the payout must honor (issue #1175).
    pub refund: Option<serde_json::Value>,
    /// The payout's frozen figure in the locked asset's own base units
    /// (`meta.refund.amount`): `delivered − expected` on an `overpaid` row —
    /// the surplus alone, since the opened amount already credited — and
    /// `delivered` on `underpaid`/`late`/`flagged`. `None` while no refund
    /// is open (and on a refund opened before the figure was frozen — the
    /// complete path derives the same figure from `meta` then).
    pub refund_amount: Option<i64>,
    /// The payout transaction's signature, once the operator records it —
    /// the refund's on-chain proof.
    pub refund_signature: Option<String>,
    /// When the deposit row opened.
    pub created_at: time::OffsetDateTime,
    /// When it last changed state.
    pub updated_at: time::OffsetDateTime,
}

/// Builds a [`SolanaExceptionDeposit`] off the shared queue query — the
/// columns every row site selects in the same order.
fn exception_from_row(row: &sqlx::postgres::PgRow) -> Result<SolanaExceptionDeposit, WalletError> {
    let meta: serde_json::Value = row.try_get("meta")?;
    Ok(SolanaExceptionDeposit {
        deposit_id: row.try_get("deposit_id")?,
        organization_id: row.try_get("organization_id")?,
        organization: row.try_get("organization")?,
        status: row.try_get("status")?,
        asset: meta["asset"].as_str().map(str::to_owned),
        payment_ref: row.try_get("payment_ref")?,
        amount_minor: row.try_get("amount_minor")?,
        received_minor: row.try_get("received_minor")?,
        delivered: meta["delivered"].as_i64(),
        expected: meta["expected"]
            .as_i64()
            .or_else(|| meta["solLamports"].as_i64()),
        spl_token: meta["splToken"].as_str().map(str::to_owned),
        rate_micro: meta["rateMicro"].as_i64(),
        signature: meta["signature"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| row.try_get("facilitator_tx_hash").ok().flatten()),
        payer: meta["payerAddress"]
            .as_str()
            .or_else(|| meta["screening"]["address"].as_str())
            .map(str::to_owned),
        entry_id: row.try_get("entry_id")?,
        refund_address: meta["refundAddress"].as_str().map(str::to_owned),
        refund: meta.get("refund").cloned(),
        refund_amount: meta["refund"]["amount"].as_i64(),
        refund_signature: meta["refundSignature"].as_str().map(str::to_owned),
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Decodes a base58 string and requires the 32 bytes of a Solana public key —
/// the refund address's shape check (`Some(())` on a well-formed pubkey).
fn solana_pubkey(address: &str) -> Option<()> {
    let decoded = bs58::decode(address.trim()).into_vec().ok()?;
    (decoded.len() == 32).then_some(())
}

/// Decodes a base58 string and requires the 64 bytes of a Solana transaction
/// signature — the payout proof's shape check.
fn solana_signature(signature: &str) -> Option<()> {
    let decoded = bs58::decode(signature.trim()).into_vec().ok()?;
    (decoded.len() == 64).then_some(())
}

/// The refund's frozen payout figure in the locked asset's own base units
/// (issue #1175): what the multisig must pay for the refund to be honest.
///
/// - `overpaid` — `delivered − expected`: the surplus alone returns; the
///   opened amount already credited (`entry_id` proves it), so refunding the
///   whole `delivered` would hand the customer both the credit and the
///   principal.
/// - `underpaid`/`late`/`flagged` — `delivered`: nothing credited, so the
///   whole payment returns.
///
/// The exception kind survives the `refund_pending` transition inside `meta`
/// itself — `meta.exception` names it on the `mark_solana_exception` rows,
/// `meta.overpaid: true` marks an over-delivery, and a `flagged` row is the
/// one carrying `meta.screening` — so the figure is re-derivable on a refund
/// opened before the amount was frozen (and the complete path falls back to
/// the same derivation when `meta.refund.amount` is absent). `None` when the
/// meta records no `delivered` figure — a row whose payment detail was never
/// merged cannot name an honest refund amount, and the caller refuses.
fn refund_amount_for(meta: &serde_json::Value) -> Option<i64> {
    let delivered = meta["delivered"].as_i64()?;
    let expected = meta["expected"].as_i64();
    let overpaid = meta["exception"].as_str() == Some(status::OVERPAID)
        || meta["overpaid"].as_bool() == Some(true);
    if overpaid {
        // `expected` must exist for the premium figure — an overpaid row
        // without it is a corrupt record, not a full-delivered refund.
        expected.map(|e| delivered.saturating_sub(e))
    } else {
        Some(delivered)
    }
}

impl SolanaRailVerifier {
    /// Builds the verifier around its chain lookup and terms — the static-rate
    /// shape, priced from each asset's `rate_micro`. Equivalent to
    /// [`Self::with_pricing`] under `SolanaPricing::Static` and no oracle: the
    /// devnet/test seam and the shape a verifier built before the rail's
    /// oracle cut keeps.
    #[must_use]
    pub fn new(chain: std::sync::Arc<dyn ChainLookup>, terms: SolanaTerms) -> Self {
        Self::with_pricing(chain, terms, SolanaPricing::Static, None)
    }

    /// Builds the verifier with its open-time pricing policy and oracle
    /// (issue #1139): `SolanaPricing::Oracle` plus the `PriceOracle` a `sol`
    /// intent samples, or `SolanaPricing::Static` (the `oracle` is then
    /// unused). Each `AssetTerms::rate_micro` still carries the static figure
    /// the `Static` arm locks and the pegged path always uses.
    #[must_use]
    pub fn with_pricing(
        chain: std::sync::Arc<dyn ChainLookup>,
        terms: SolanaTerms,
        pricing: SolanaPricing,
        oracle: Option<std::sync::Arc<dyn PriceOracle>>,
    ) -> Self {
        Self {
            chain,
            terms,
            pricing,
            oracle,
            sanctions: None,
        }
    }

    /// Attaches the sanctions screen the credit path runs on every debited
    /// funding party of the located transfer (issues #1144, #1178).
    /// `SolanaRailVerifier::new` leaves the screen off — a deployment that
    /// never configures `OXSUM_SOLANA_SANCTIONS_*` sees no change at all.
    #[must_use]
    pub fn with_sanctions(mut self, sanctions: std::sync::Arc<dyn SanctionsScreen>) -> Self {
        self.sanctions = Some(sanctions);
        self
    }

    /// The deployment's acceptance terms — the `meta` an intent writes.
    #[must_use]
    pub fn terms(&self) -> &SolanaTerms {
        &self.terms
    }

    /// The reconciliation scan (issue #1149): the on-chain half delegated to
    /// the rail's `ChainLookup` — `payTo`'s inbound transfers over the last
    /// `max_signatures` of its signature history, each already filtered to a
    /// real delivery into the vault in a whitelisted asset. The [`ScanWalk`]
    /// carries the walk's real coverage (issue #1188): signatures inspected,
    /// paying transfers found (one per asset leg), and whether the bound cut
    /// the walk short. The caller diffs the credited signatures against the
    /// recorded deposits; the scan itself never writes — it reports.
    pub async fn scan_received(&self, max_signatures: usize) -> ScanWalk {
        self.chain.scan_received(max_signatures).await
    }

    /// The refund-complete chain check (issue #1175): delegates to the
    /// rail's `ChainLookup` — `getTransaction(signature)` read at the same
    /// commitment the rail verifies deposits under. `Some` means the
    /// transaction exists, succeeded and delivered a computable delta to the
    /// frozen refund address on the frozen mint; `delivered` rides up
    /// unjudged for the caller to compare against the frozen refund amount.
    /// `None` is every non-proof — nonexistent, failed, wrong recipient,
    /// wrong mint — one indistinguishable answer at the seam.
    pub async fn validate_payout(
        &self,
        signature: &str,
        expected: &ExpectedPayout,
    ) -> Option<ValidatedTransfer> {
        self.chain.validate_payout(signature, expected).await
    }

    /// A whitelisted mint's on-chain decimals via the chain lookup — `None`
    /// when the lookup cannot answer. The boot calls this once per
    /// whitelisted SPL mint so a mint's own account, not an operator's
    /// declaration, sets `asset_decimals` (issues #1129, #1140).
    pub async fn mint_decimals(&self, mint: &str) -> Option<u32> {
        self.chain.mint_decimals(mint).await
    }

    /// The program owning a whitelisted mint account — the boot refuses a
    /// Token-2022 mint (issue #1140). `None` when the lookup cannot answer.
    pub async fn mint_owner(&self, mint: &str) -> Option<String> {
        self.chain.mint_owner(mint).await
    }

    /// What an intent opened now locks as `rate_micro` for `asset` — the
    /// whitelist entry the open request named (issue #1139).
    ///
    /// A USD-pegged asset prices statically — the parity `rate_micro` is a
    /// constant of the deployment (a USDC rate does not float against an
    /// oracle), so `LockedRate::Static` answers without an oracle call.
    ///
    /// A volatile (`sol`) asset prices by `self.pricing`: `Static` (the
    /// legacy form or the devnet opt-in) locks its `AssetTerms::rate_micro`;
    /// `Oracle` samples the oracle and gates the quote — refusing `Err`
    /// rather than falling back — when the oracle cannot answer, the freshest
    /// quote is older than `max_quote_age_secs`, or `conf/price` exceeds
    /// `max_conf_ratio`. The quote itself rides in `LockedRate::Oracle` so
    /// the intent's `meta` records what priced it.
    ///
    /// # Errors
    ///
    /// `WalletError::Forbidden` when a `sol` intent has no usable oracle
    /// quote — the open must not mint a rate silently. `WalletError::
    /// Misconfigured` when `pricing` is `Oracle` but no oracle was bound (a
    /// server bug, not a market state).
    pub async fn resolve_rate(&self, asset: &AssetTerms) -> Result<LockedRate, WalletError> {
        // A USD-pegged asset prices at the fixed parity — no oracle is
        // consulted for a token whose rate is a constant of the deployment.
        if asset.usd_pegged() {
            return Ok(LockedRate::Static {
                rate_micro: asset.rate_micro,
            });
        }
        match &self.pricing {
            SolanaPricing::Static => Ok(LockedRate::Static {
                rate_micro: asset.rate_micro,
            }),
            SolanaPricing::Oracle {
                feed_id,
                max_quote_age_secs,
                max_conf_ratio,
            } => {
                let oracle = self.oracle.as_ref().ok_or_else(|| {
                    WalletError::Misconfigured(
                        "the solana rail is oracle-priced but no price oracle is bound".into(),
                    )
                })?;
                let quote = oracle.latest(feed_id).await.ok_or_else(|| {
                    WalletError::Forbidden(
                        "no usable SOL/USD price: the oracle did not answer".into(),
                    )
                })?;
                let now = time::OffsetDateTime::now_utc().unix_timestamp();
                let age = now - quote.publish_time;
                if age > *max_quote_age_secs {
                    return Err(WalletError::Forbidden(format!(
                        "the SOL/USD quote is stale: published {age}s ago, over the \
                         {max_quote_age_secs}s bound"
                    )));
                }
                // A quote from the future is a clock-skew symptom; treat it as
                // unusable rather than trusting a publish_time ahead of now.
                if age < -(*max_quote_age_secs) {
                    return Err(WalletError::Forbidden(
                        "the SOL/USD quote's publish_time is in the future".into(),
                    ));
                }
                if quote.conf_ratio() > *max_conf_ratio {
                    return Err(WalletError::Forbidden(format!(
                        "the SOL/USD quote's confidence is too wide: conf/price {:.4} exceeds \
                         the {:.4} bound",
                        quote.conf_ratio(),
                        max_conf_ratio
                    )));
                }
                let rate_micro = quote.to_rate_micro().ok_or_else(|| {
                    WalletError::Forbidden("the SOL/USD quote could not price a rate".into())
                })?;
                Ok(LockedRate::Oracle { rate_micro, quote })
            }
        }
    }

    /// The boot-time mint audit (issues #1129, #1140, #1182): every
    /// whitelisted SPL mint is read on-chain once — its `decimals` replaces
    /// the config's placeholder so the mint's own figure prices deposits, its
    /// `owner` program must be the classic SPL Token program
    /// ([`SPL_TOKEN_PROGRAM_ID`]) and nothing else, and its account data must
    /// parse as the classic mint layout (the `mint_decimals` read refuses a
    /// truncated or uninitialized mint, so the decimals byte is never read
    /// off data that is not a mint). Token-2022 is still named explicitly —
    /// its transfer-fee and hook extensions are the known wrong shape —
    /// while every other owner names itself: an account owned by the System
    /// program or a custom program is not a mint at all. A native-SOL-only
    /// whitelist reads nothing. `Err` names the mint and the fault — the
    /// boot refuses to start rather than misprice or accept an
    /// extension-laden mint.
    pub async fn verify_mints(&mut self) -> Result<(), String> {
        self.confirm_cluster().await?;
        for asset in &mut self.terms.assets {
            let Some(mint) = asset.spl_token_mint.clone() else {
                continue;
            };
            let key = asset.key.clone();
            let owner = self.chain.mint_owner(&mint).await.ok_or_else(|| {
                format!("could not read the {key:?} mint's owner program on-chain")
            })?;
            if owner == TOKEN_2022_PROGRAM_ID {
                return Err(format!(
                    "the {key:?} mint {mint} is owned by Token-2022 — the rail only \
                     accepts classic SPL Token mints (its transfer-fee and hook \
                     extensions are not modelled)"
                ));
            }
            if owner != SPL_TOKEN_PROGRAM_ID {
                return Err(format!(
                    "the {key:?} mint {mint} is owned by {owner}, not the classic SPL \
                     Token program {SPL_TOKEN_PROGRAM_ID} — the account is not a \
                     classic SPL mint"
                ));
            }
            let decimals =
                self.chain.mint_decimals(&mint).await.ok_or_else(|| {
                    format!("could not read the {key:?} mint's decimals on-chain")
                })?;
            // The mint's own figure is authoritative — under the whitelist
            // the spec's 0 placeholder just fills. The legacy single-mint
            // form carries the declared `OXSUM_SOLANA_DECIMALS` here instead,
            // so the same line cross-checks the operator's figure on-chain
            // the way the #1129 boot check did.
            if asset.asset_decimals != 0 && asset.asset_decimals != decimals {
                return Err(format!(
                    "the {key:?} asset declares {} decimals but its mint reports \
                     {decimals} on-chain — refusing to start on a 10^{} mispricing",
                    asset.asset_decimals,
                    (asset.asset_decimals as i64 - decimals as i64).abs()
                ));
            }
            asset.asset_decimals = decimals;
        }
        // The flat fields mirror the default asset — refresh them once the
        // audit filled the real decimals.
        let default = self
            .terms
            .assets
            .iter()
            .find(|asset| asset.key == self.terms.default_asset)
            .cloned()
            .unwrap_or_else(|| self.terms.assets[0].clone());
        self.terms.spl_token_mint = default.spl_token_mint;
        self.terms.asset_decimals = default.asset_decimals;
        self.terms.rate_micro = default.rate_micro;
        Ok(())
    }

    /// Confirms the resolved `terms.cluster` against the chain's own
    /// `getGenesisHash` (issue #1203). The endpoints' URL keywords only
    /// *imply* the cluster — a `devnet` in a hostname is a hint, not proof —
    /// so the boot asks the network itself before it trusts the `cluster`
    /// the open intent answers (the page's only network hint). A local
    /// test-validator generates its own genesis, so an unrecognized hash
    /// warns-and-serves rather than brick a local dev loop. `Err` fires only
    /// when the endpoint provably serves a *different public* cluster — the
    /// answered hash is another cluster's canonical genesis — naming both so
    /// an operator sees the crossed network; an unreachable probe or an
    /// unclassifiable hash warns and serves under the resolved cluster.
    async fn confirm_cluster(&self) -> Result<(), String> {
        let Some(expected) = self.terms.cluster.genesis_hash() else {
            return Err(format!(
                "the resolved solana cluster {} names no canonical genesis hash — \
                 the rail cannot confirm which network its endpoints serve",
                self.terms.cluster.as_str()
            ));
        };
        let Some(answered) = self.chain.genesis_hash().await else {
            // A lookup that cannot answer is not a mismatch — warn and serve
            // under the URL-implied cluster rather than refuse a boot whose
            // only fault is an unreachable (or unimplemented) probe. The
            // mismatch arm below is the refusal the issue asks for.
            tracing::warn!(
                cluster = %self.terms.cluster.as_str(),
                "the solana endpoints could not answer getGenesisHash — the \
                 declared cluster is only URL-implied, not chain-confirmed"
            );
            return Ok(());
        };
        if answered == expected {
            return Ok(());
        }
        // The hard refusal is only ever a *crossed public network*: the
        // endpoint provably serves a different public cluster than the one
        // `terms` resolved — e.g. a `devnet`-hinted URL that is really a
        // mainnet backend (the silent-mainnet failure). A hash that is
        // neither the resolved cluster's nor another public cluster's — a
        // local test-validator's freshly-generated genesis, or a private
        // fork — is unclassifiable, so the boot warns and serves under the
        // declared cluster rather than brick a local dev loop.
        let other_public = [
            SolanaCluster::MainnetBeta,
            SolanaCluster::Devnet,
            SolanaCluster::Testnet,
        ]
        .iter()
        .filter(|c| **c != self.terms.cluster)
        .any(|c| c.genesis_hash() == Some(answered.as_str()));
        if other_public {
            return Err(format!(
                "the solana endpoints serve genesis hash {answered}, but the resolved \
                 cluster is {} (genesis {expected}) — the URLs' shape implied the \
                 wrong public network; point OXSUM_SOLANA_RPC_URLS at the {} cluster",
                self.terms.cluster.as_str(),
                self.terms.cluster.as_str(),
            ));
        }
        tracing::warn!(
            cluster = %self.terms.cluster.as_str(),
            genesis = %answered,
            "the solana endpoints answered a genesis hash that is neither the \
             resolved cluster's nor another public cluster's — a local validator \
             or private fork; serving under the declared cluster"
        );
        Ok(())
    }

    /// The asset figures an opened intent locked in its `meta` — what verify
    /// must honor. `asset` names the whitelist key the intent opened under;
    /// the figures fall back to that asset's *whitelist* terms for any field
    /// the meta did not record, so a deposit opened before a config change —
    /// or before the whitelist existed (no `asset` at all — the deployment's
    /// `default_asset` stands in, and the flat legacy fields keep their
    /// pre-whitelist meaning) — still verifies under what it promised.
    /// `meta` is the deposit's own column, not caller input, so a poisoned
    /// field simply does not override — it was written by
    /// `open_solana_deposit` itself.
    fn locked_asset_terms(&self, meta: &serde_json::Value) -> AssetTerms {
        let get = |key: &str| meta.get(key);
        // The figures the meta omits fall back to the whitelist entry the
        // locked `asset` names — or, for an intent that predates the
        // whitelist, the flat deployment terms (the default asset's figures,
        // which is what the legacy fields held).
        let fallback = meta
            .get("asset")
            .and_then(serde_json::Value::as_str)
            .and_then(|key| self.terms.terms_for_asset(Some(key)))
            .unwrap_or_else(|| AssetTerms {
                key: self.terms.default_asset.clone(),
                spl_token_mint: self.terms.spl_token_mint.clone(),
                asset_decimals: self.terms.asset_decimals,
                rate_micro: self.terms.rate_micro,
            });
        AssetTerms {
            key: get("asset")
                .and_then(serde_json::Value::as_str)
                .map_or(fallback.key, str::to_owned),
            spl_token_mint: match meta.get("splToken") {
                Some(serde_json::Value::Null) => None,
                Some(v) => v.as_str().map(str::to_owned).or(fallback.spl_token_mint),
                None => fallback.spl_token_mint,
            },
            asset_decimals: get("assetDecimals")
                .and_then(serde_json::Value::as_u64)
                .map_or(fallback.asset_decimals, |d| d as u32),
            rate_micro: get("rateMicro")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(fallback.rate_micro),
        }
    }

    /// Verifies a presented intent `payload` against the terms locked in
    /// `meta` — the intent's own promise, not the deployment's live config.
    /// This is what `credit_solana_deposit` calls once it holds the row's
    /// `meta`; a mid-flight `OXSUM_SOLANA_*` change cannot retro-price or
    /// re-target a pending deposit. A `meta.splToken` off the deployment's
    /// whitelist is refused outright — the stored mint was never payable, so
    /// the intent cannot settle (issue #1140, defensive).
    ///
    /// The answer is the three-way [`SolanaVerification`]: a located paying
    /// transfer that underpays is `Short`, not `Unpaid` — the distinction
    /// that lets the credit path mark `underpaid` instead of leaving the row
    /// `pending` forever (issue #1142). The comparison is per-asset:
    /// `expected` is the locked mint's base units, so a short USDC payment
    /// is judged in USDC units and a short SOL one in lamports.
    pub async fn verify_locked<'a>(
        &'a self,
        payload: &'a [u8],
        amount_minor: Option<i64>,
        meta: &'a serde_json::Value,
    ) -> SolanaVerification {
        let locked = self.locked_asset_terms(meta);
        if !self.terms.mint_accepted(locked.spl_token_mint.as_deref()) {
            return SolanaVerification::Unpaid;
        }
        let pay_to = meta
            .get("payTo")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&self.terms.pay_to)
            .to_owned();
        self.verify_with(payload, amount_minor, &pay_to, &locked)
            .await
    }

    /// The shared verify body: `terms` is either the deployment's default
    /// asset's `AssetTerms` (the `verify` seam, used wherever no locked intent
    /// is in hand) or the intent's own locked asset figures (the credit
    /// path); `pay_to` is the recipient the terms demand. `expected` — the
    /// base units the payment had to deliver — converts the opened credit
    /// figure at `terms`' rate and decimals, so the under/over verdict is
    /// always in the locked asset's own units (issue #1142).
    async fn verify_with(
        &self,
        payload: &[u8],
        amount_minor: Option<i64>,
        pay_to: &str,
        terms: &AssetTerms,
    ) -> SolanaVerification {
        let Some(reference) = std::str::from_utf8(payload)
            .ok()
            .map(str::trim)
            .filter(|r| !r.is_empty())
        else {
            return SolanaVerification::Unpaid;
        };
        // A lookup error is NOT "unpaid" — an unreachable endpoint or an RPC
        // refusal must defer the row, never feed the expiry sweep (issue
        // #1174). Only an `Ok` list below can yield `Unpaid`.
        let signatures = match self.chain.find_reference(reference).await {
            Ok(signatures) => signatures,
            Err(error) => {
                tracing::warn!(
                    reference,
                    error = %error,
                    "solana find_reference failed; the verify defers, it does not expire"
                );
                return SolanaVerification::Deferred;
            }
        };
        // The intent's declared credit amount is what the deposit opened
        // for — `amount_minor` is the caller's claim, the opened deposit's
        // `amount_minor` is authoritative. Convert it to the base units the
        // payment had to deliver at the locked rate and decimals.
        let Some(opened) = amount_minor else {
            return SolanaVerification::Unpaid;
        };
        let expected = credits_to_asset_units(opened, terms.rate_micro, terms.asset_decimals);
        // Walk every signature the marker indexed, newest first. The first
        // honoring transfer — `delivered ≥ expected` — is the payment, so a
        // later short or dishonoring transaction on the same marker cannot
        // mask it (issue #1128). A transfer that is the intent's payment but
        // falls short is kept as the underpayment candidate: when nothing
        // honors, the *largest* short delivery names the queue row — the
        // closest attempt, and the one the operator reconciles against
        // (issue #1142). A `validate_transfer` `Err` is NOT "not this
        // payment" — it is "cannot confirm" (a transport failure, or a
        // cross-confirm that disagreed or went unreachable). The walk keeps
        // going past it: a later signature may still honor or fall short, and
        // either verdict is firmer than the error. When the walk ends with
        // nothing honoring, the recorded error makes the verdict `Deferred`
        // regardless of a short candidate — the errored signature may have
        // been the full payment, and `underpaid` is a terminal verdict that
        // would bury a possibly-paid intent. Only a clean walk reports `Short`
        // or `Unpaid` — never letting a lookup failure feed the expiry sweep
        // over a possibly-paid intent (issues #1174, #1209).
        let mut short: Option<ValidatedTransfer> = None;
        let mut had_error = false;
        for signature in &signatures {
            let validated = match self
                .chain
                .validate_transfer(
                    signature,
                    &ExpectedTransfer {
                        recipient: pay_to.to_owned(),
                        amount: expected,
                        spl_token_mint: terms.spl_token_mint.clone(),
                        reference: reference.to_owned(),
                    },
                )
                .await
            {
                Ok(Some(validated)) => validated,
                // Definitively not this intent's payment — try the next
                // signature the marker indexed.
                Ok(None) => continue,
                // Could not confirm this candidate — record it and keep
                // walking: the marker's other signatures may still prove the
                // payment. If nothing does, the flag below makes the verdict
                // Deferred rather than Unpaid.
                Err(error) => {
                    tracing::warn!(
                        signature,
                        error = %error,
                        "solana validate_transfer failed; trying the next candidate"
                    );
                    had_error = true;
                    continue;
                }
            };
            if validated.delivered >= expected {
                return SolanaVerification::Honoring(verified_payment(
                    opened, reference, validated, expected, terms,
                ));
            }
            if short
                .as_ref()
                .is_none_or(|best| validated.delivered > best.delivered)
            {
                short = Some(validated);
            }
        }
        if had_error {
            // The errored candidate may have been the full payment — a short
            // delivery on the same walk does not settle the verdict while a
            // lookup failure stands.
            return SolanaVerification::Deferred;
        }
        match short {
            Some(validated) => SolanaVerification::Short(verified_payment(
                opened, reference, validated, expected, terms,
            )),
            None => SolanaVerification::Unpaid,
        }
    }
}

/// The [`VerifiedPayment`] a located transfer produces: `amount_minor` is the
/// opened figure the ledger would book, `payer` the located signature, and
/// `context` the record the deposit's `meta` merges — `delivered`/`expected`
/// in the locked asset's base units beside the credit conversions, so the
/// queue row reads what the chain actually sent against what the intent
/// demanded (issue #1142).
fn verified_payment(
    opened: i64,
    reference: &str,
    validated: ValidatedTransfer,
    expected: i64,
    terms: &AssetTerms,
) -> VerifiedPayment {
    VerifiedPayment {
        // The credit the ledger books is the opened amount — the payment
        // met its terms. `receivedCredits` converts the delivered asset
        // units back at the locked rate so the deposit records what the
        // chain paid in the ledger's own units; an over/under lands there
        // for a human, never auto-patched.
        amount_minor: opened,
        payment_ref: reference.to_owned(),
        payer: validated.signature.clone(),
        context: json!({
            "signature": validated.signature,
            "delivered": validated.delivered,
            "expected": expected,
            "blockTime": validated.block_time,
            // Every debited funding party screening must clear (issue #1178);
            // `payerAddress` keeps the first — the representative the queue
            // row and the flag's `screening.payerAddress` record — for the
            // readers that predate the list.
            "payerAddress": validated.payers.first(),
            "payerAddresses": validated.payers,
            "receivedCredits": asset_units_to_credits(
                validated.delivered,
                terms.rate_micro,
                terms.asset_decimals,
            ),
        }),
    }
}

impl SolanaRailVerifier {
    /// Screens every debited funding party `verify` recorded in the payment's
    /// context (issues #1144, #1178). With no screen configured — a deployment
    /// that never enabled `OXSUM_SOLANA_SANCTIONS_*` — the verdict is `Clear`
    /// and the credit path is exactly as before. When screening *is* on but
    /// the transfer's shape yielded no payer, the verdict is
    /// `TemporarilyUnavailable`, never `Clear`: an address the rail cannot
    /// name is an address it cannot clear, and deny-until-cleared refuses to
    /// book unscreened money (the row stays `pending` for an operator, the
    /// same posture an unreachable screening API takes).
    ///
    /// The walk covers the whole `payerAddresses` list — a transfer funded
    /// by several wallets (a clean fee-paying relayer plus a second debited
    /// source) is screened on each, so a sanctioned source cannot launder the
    /// deposit through the relayer's fee-only debit. The first `Flagged`
    /// wins outright — one hit parks the deposit whatever the other parties
    /// answer — and a `TemporarilyUnavailable` on any party with no `Flagged`
    /// defers the credit the same way an unreachable screen does.
    pub async fn screen_payer(&self, payment: &VerifiedPayment) -> ScreenVerdict {
        let Some(sanctions) = &self.sanctions else {
            return ScreenVerdict::Clear;
        };
        let mut payers: Vec<&str> = payment.context["payerAddresses"]
            .as_array()
            .map(|rows| rows.iter().filter_map(serde_json::Value::as_str).collect())
            .unwrap_or_default();
        if payers.is_empty()
            && let Some(payer) = payment.context["payerAddress"].as_str()
        {
            // A context written before the list existed carries only the
            // singular — screen what it names.
            payers.push(payer);
        }
        if payers.is_empty() {
            tracing::warn!(
                signature = %payment.context["signature"].as_str().unwrap_or_default(),
                "the validated transfer carried no payer; screening cannot clear it"
            );
            return ScreenVerdict::TemporarilyUnavailable;
        }
        let mut unavailable = false;
        for payer in payers {
            match sanctions.screen(payer).await {
                ScreenVerdict::Flagged {
                    source,
                    reason,
                    address: _,
                } => {
                    // The hit address is the payer just screened — the
                    // sub-screen names its own `address`, but the walker's
                    // `payer` is authoritative for which of the debited
                    // parties flagged (issue #1204).
                    return ScreenVerdict::Flagged {
                        source,
                        reason,
                        address: payer.to_owned(),
                    };
                }
                ScreenVerdict::TemporarilyUnavailable => unavailable = true,
                ScreenVerdict::Clear => {}
            }
        }
        if unavailable {
            return ScreenVerdict::TemporarilyUnavailable;
        }
        ScreenVerdict::Clear
    }

    /// Whether a sanctions screen is configured at all — the refund-approve
    /// path reads it to decide whether its `Clear` verdict is a real screen
    /// result it should bind and record, or the no-op default of a deployment
    /// that never enabled `OXSUM_SOLANA_SANCTIONS_*` and so carries no
    /// `addressScreening` record (issue #1184).
    pub fn has_sanctions_screen(&self) -> bool {
        self.sanctions.is_some()
    }

    /// Screens one bare address — the refund-approve path's check on the
    /// customer-supplied `refundAddress` (issue #1184). The same opt-in gate
    /// as `screen_payer`: no configured screen answers `Clear`, so a
    /// deployment that never enabled `OXSUM_SOLANA_SANCTIONS_*` approves
    /// exactly as before.
    pub async fn screen_address(&self, address: &str) -> ScreenVerdict {
        let Some(sanctions) = &self.sanctions else {
            return ScreenVerdict::Clear;
        };
        sanctions.screen(address).await
    }
}

impl RailVerifier for SolanaRailVerifier {
    /// Verifies a presented intent `payload` — the deposit's `reference`
    /// address — by finding the transaction that references it and proving it
    /// pays the intent's terms. `None` when no matching transfer has landed
    /// yet, or when the located transaction does not honor the intent (wrong
    /// recipient, underpayment, wrong mint, missing marker): every refusal is
    /// indistinguishable at the seam, as the `RailVerifier` contract requires.
    fn verify<'a>(
        &'a self,
        payload: &'a [u8],
        amount_minor: Option<i64>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<VerifiedPayment>> + Send + 'a>>
    {
        Box::pin(async move {
            // The generic seam verifies under the deployment's live default
            // asset — the credit path overrides with the intent's locked meta
            // via `verify_locked` so a pending deposit can never be
            // retro-priced or re-targeted to another mint. `Some` keeps the
            // contract's honoring-only meaning: a located but short transfer
            // is a `Short` verdict upstream, and the seam reports it the same
            // `None` "not honored" as an absent payment.
            let default = self.terms.terms_for_asset(None)?;
            let pay_to = self.terms.pay_to.clone();
            match self
                .verify_with(payload, amount_minor, &pay_to, &default)
                .await
            {
                SolanaVerification::Honoring(payment) => Some(payment),
                // A `Short` located transfer, a provably-unpaid marker and a
                // deferred (unconfirmable) walk all read the same `None` at
                // the seam — the `RailVerifier` contract gives the caller no
                // way to tell them apart, and none of them honors.
                SolanaVerification::Short(_)
                | SolanaVerification::Unpaid
                | SolanaVerification::Deferred => None,
            }
        })
    }

    /// The chain already settled the transfer by the time `verify` finds it,
    /// so `settle` only confirms the signature `verify` recorded — there is
    /// nothing left to move. The `RailSettlement` carries it for the
    /// `facilitator_tx_hash` column, matching the x402 rail's shape.
    fn settle<'a>(
        &'a self,
        payment: &'a VerifiedPayment,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<RailSettlement, SettleRefusal>> + Send + 'a>,
    > {
        Box::pin(async move {
            Ok(RailSettlement {
                tx_hash: payment.context["signature"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            })
        })
    }
}

/// Base units per whole asset the rail prices in: `10^asset_decimals`, capped
/// at `i64::MAX`'s range — a mint's decimals are at most 9 on Solana today,
/// but the bound keeps the scale in `i64` whatever the config says.
fn asset_scale(decimals: u32) -> i64 {
    10_i64.saturating_pow(decimals.min(18))
}

/// Converts a credit amount in minor units to the asset units the payment
/// must deliver at the locked rate, rounding *up* (the customer's direction —
/// a fraction of a base unit charges the buyer the whole unit so the seller
/// is never underpaid). `rate_micro` is minor-credits per whole asset
/// (`10^asset_decimals` base units — 1e9 lamports for SOL, 1e6 for USDC), so
/// `units = ceil(credits_minor * 10^decimals / rate_micro)`. Multiplication
/// precedes division and the product saturates, so a huge intent clamps
/// rather than wrapping negative.
fn credits_to_asset_units(credits_minor: i64, rate_micro: i64, decimals: u32) -> i64 {
    if rate_micro <= 0 {
        return 0;
    }
    // ceil(n / d) for positive integers = (n + d - 1) / d. Scale the credit
    // figure by the mint's units-per-whole first so the ceil lands on base
    // units, not on whole units — a fraction of a unit still charges the next
    // base unit up.
    let numerator = credits_minor.saturating_mul(asset_scale(decimals));
    numerator.saturating_add(rate_micro - 1) / rate_micro
}

/// The inverse of [`credits_to_asset_units`]: the credit minor-units a
/// delivered amount of base units is worth at the locked rate —
/// `received_minor`'s figure. `credits = delivered * rate_micro /
/// 10^decimals`, the remainder dropping toward zero (the customer's
/// direction on the seller's side of the rail).
fn asset_units_to_credits(asset_units: i64, rate_micro: i64, decimals: u32) -> i64 {
    if rate_micro <= 0 {
        return 0;
    }
    asset_units
        .saturating_mul(rate_micro)
        .saturating_div(asset_scale(decimals))
}

/// Generates a fresh `reference` marker: 32 random bytes base58-encoded, the
/// same shape a Solana public key takes — it is only ever a read-only account
/// key on the paying transaction, never a signer, so no keypair is kept.
fn new_reference() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    bs58::encode(bytes).into_string()
}

impl Db {
    /// Opens a Solana-rail deposit intent: `pending`, keyed by `payment_ref =
    /// <reference>` — the per-intent marker address the paying transaction
    /// must carry, minted here so the UNIQUE anchor is a value only this
    /// intent could name. `asset` is the whitelist key the customer picked at
    /// open (`None` resolves the deployment's `default_asset`); an unknown
    /// key is `InvalidInput`, never silently priced under another asset
    /// (issue #1140). Returns the `(reference, asset_units, expires_at)` the
    /// caller needs to pay, or `None` on a `payment_ref` collision — the same
    /// replay-safe insert every `open_*` rail makes.
    ///
    /// `meta` records what the intent declares: the `reference`, the `asset`
    /// key, the `payTo` address and `splToken` (null for SOL), the
    /// `solLamports` the payment must deliver at the locked rate, the
    /// `rateSource`/`rateLockedAt` of the lock — plus, for an oracle-priced
    /// intent, the quote's `pythPrice`/`pythConf`/`pythExpo`/`pythPublishTime`
    /// so the locked `rateMicro` can be re-derived and audited — and the
    /// `expiresAt` the poll honors.
    ///
    /// `rate` is the [`LockedRate`] the verifier's `resolve_rate` just priced
    /// for the resolved asset — the caller resolves it first because an
    /// oracle sample must not ride inside the open's insert path (issue
    /// #1139).
    ///
    /// `opens_per_minute` is enforced inside the insert's own transaction
    /// under a per-(rail, organization) `pg_advisory_xact_lock` (issue
    /// #1169): count and insert serialize against every other open on the
    /// organization, so a concurrent burst cannot read one stale count and
    /// all land past the cap. `0` stays unlimited — that path takes no lock.
    pub async fn open_solana_deposit(
        &self,
        organization_id: Uuid,
        deposit_id: Uuid,
        amount_minor: i64,
        terms: &SolanaTerms,
        asset: Option<&str>,
        rate: &LockedRate,
    ) -> Result<Option<(String, i64, String)>, WalletError> {
        if amount_minor <= 0 {
            return Err(WalletError::InvalidInput(
                "a deposit's amount must be positive".into(),
            ));
        }
        // Per-intent amount bounds (issue #1130): a deployment caps the
        // credit a single intent may open, so a fat-fingered or abusive open
        // cannot demand an unbounded on-chain transfer.
        if amount_minor < terms.min_amount_minor || amount_minor > terms.max_amount_minor {
            return Err(WalletError::InvalidInput(format!(
                "a deposit's amount must be between {} and {} minor-credits",
                terms.min_amount_minor, terms.max_amount_minor
            )));
        }
        // The asset the customer picked — `None` resolves the deployment's
        // default; a key off the whitelist is a 400, never a silent re-price
        // under another asset (issue #1140).
        let asset = terms.terms_for_asset(asset).ok_or_else(|| {
            WalletError::InvalidInput("the asset is not one the solana rail accepts".into())
        })?;
        let reference = new_reference();
        let lamports =
            credits_to_asset_units(amount_minor, rate.rate_micro(), asset.asset_decimals);
        let expires_at = time::OffsetDateTime::now_utc() + time::Duration::seconds(terms.ttl());
        // The quote's own figures ride in meta for an oracle-priced intent so
        // the locked `rateMicro` is auditable against what the oracle answered;
        // a static rate records only its `"config"` source (issue #1139).
        let oracle_fields = match rate {
            LockedRate::Oracle { quote, .. } => json!({
                "pythPrice": quote.price.to_string(),
                "pythConf": quote.conf.to_string(),
                "pythExpo": quote.expo,
                "pythPublishTime": quote.publish_time,
            }),
            LockedRate::Static { .. } => json!({}),
        };
        let mut meta = json!({
            "reference": reference,
            "asset": asset.key,
            "payTo": terms.pay_to,
            "splToken": asset.spl_token_mint,
            "solLamports": lamports,
            "rateMicro": rate.rate_micro(),
            "assetDecimals": asset.asset_decimals,
            "rateSource": rate.source(),
            "rateLockedAt": time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap_or_default(),
            "expiresAt": expires_at
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap_or_default(),
        });
        if let (Some(dst), Some(src)) = (meta.as_object_mut(), oracle_fields.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        let insert = sqlx::query(
            "INSERT INTO oxsum.deposits \
                 (deposit_id, organization_id, rail, payment_ref, amount_minor, status, meta) \
             VALUES ($1, $2, $3, $4, $5, 'pending', $6) \
             ON CONFLICT (rail, organization_id, payment_ref) DO NOTHING",
        )
        .bind(deposit_id)
        .bind(organization_id)
        .bind(RAIL_SOLANA)
        .bind(&reference)
        .bind(amount_minor)
        .bind(meta);
        // Per-organization open rate (issue #1130): bound how many pending
        // intents one organization may mint inside a minute — intent spam is
        // a marker-address and poll-work exhaustion vector, not free. The
        // count and the insert run inside ONE transaction under a per-
        // (rail, organization) advisory lock (issue #1169): an unserialized
        // `SELECT count(*)` then `INSERT` on separate pool checkouts is a
        // TOCTOU — a concurrent burst all reads the same pre-burst count and
        // lands past the cap. `pg_advisory_xact_lock` serializes the pair so
        // every open judges the minute against what already committed, and
        // the lock releases with the transaction. The uncapped path keeps
        // the bare insert — no lock, no transaction, no extra round-trip.
        let inserted = if terms.opens_per_minute > 0 {
            let mut tx = crate::FinancialOp::begin(self.pool()).await?;
            sqlx::query(
                "SELECT pg_advisory_xact_lock(\
                     hashtextextended('oxsum/solana-open/v1:' || $1::text, 0))",
            )
            .bind(organization_id.to_string())
            .execute(tx.connection())
            .await?;
            let recent: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM oxsum.deposits \
                 WHERE rail = $1 AND organization_id = $2 \
                   AND created_at > now() - interval '60 seconds'",
            )
            .bind(RAIL_SOLANA)
            .bind(organization_id)
            .fetch_one(tx.connection())
            .await?;
            if recent >= terms.opens_per_minute {
                tx.rollback().await?;
                return Err(WalletError::Forbidden(format!(
                    "the organization opened too many solana intents; try again shortly \
                     (limit {}/min)",
                    terms.opens_per_minute
                )));
            }
            let inserted = insert.execute(tx.connection()).await?.rows_affected();
            tx.commit().await?;
            inserted
        } else {
            insert.execute(self.pool()).await?.rows_affected()
        };
        if inserted == 0 {
            return Ok(None);
        }
        // Answer the stored expiresAt, not a recomputed now+ttl — the figure
        // the poll honors is the one written into meta, so the caller sees
        // the same deadline the rail enforces (issue #1131).
        let stored_expiry = expires_at
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default();
        Ok(Some((reference, lamports, stored_expiry)))
    }

    /// Finds the open intent a `reference` names — the lookup the confirm
    /// route runs on a replayed submission, answering the same `(deposit_id,
    /// organization_id, amount_minor)` rather than opening a second intent.
    /// `flagged` rows answer too: a screening-parked deposit is still the
    /// intent the reference names, so the confirm can say *flagged* rather
    /// than the 404 "unknown intent" that would misread as still-settling
    /// (issue #1184). The terminal queue statuses stay unfound — their
    /// answers live on the deposits list.
    ///
    /// The expiry is deliberately *not* filtered here: it is judged on the
    /// paying transaction's `blockTime` inside `credit_solana_deposit`, so a
    /// payment that landed before `expiresAt` still finds its intent and
    /// credits even when confirmed after the TTL (issue #1128).
    pub async fn find_solana_deposit(
        &self,
        organization_id: Uuid,
        reference: &str,
    ) -> Result<Option<PendingIntent>, WalletError> {
        let row = sqlx::query(
            "SELECT deposit_id, organization_id, amount_minor \
             FROM oxsum.deposits \
             WHERE rail = $1 AND organization_id = $2 AND payment_ref = $3 \
               AND status IN ('pending', 'flagged', 'expired')",
        )
        .bind(RAIL_SOLANA)
        .bind(organization_id)
        .bind(reference)
        .fetch_optional(self.pool())
        .await?;
        match row {
            Some(row) => Ok(Some((
                row.try_get("deposit_id")?,
                row.try_get("organization_id")?,
                row.try_get("amount_minor")?,
            ))),
            None => Ok(None),
        }
    }

    /// Finds every `pending` solana intent whose `payment_ref` — the
    /// `reference` marker account — is one of the keys a webhook push named
    /// (issue #1150). The inbound Helius receiver hands over the account keys
    /// a pushed transaction carried; the intents that intersect are the ones
    /// that transaction might settle, and the receiver runs the ordinary
    /// `credit_solana_deposit` walk for each — the push never names a
    /// signature to trust, only narrows which intents are worth re-verifying.
    /// Organization-agnostic on purpose: the webhook is unauthenticated and
    /// carries no org credential, so the match is on the marker alone — which
    /// is safe because a marker is a throwaway address only its intent could
    /// name. `(deposit_id, organization_id)` is all the resume needs.
    ///
    /// The expiry is deliberately *not* filtered: the lapse verdict belongs to
    /// the paying transaction's `blockTime` inside `credit_solana_deposit`, so
    /// a payment that landed before `expiresAt` still credits even when the
    /// push arrives after the TTL. `(deposit_id, tenant_id)` is what the
    /// receiver needs to resolve each intent's wallet — the organization's
    /// `tenant_id` rides the join so the handler does not ask a second time.
    pub async fn find_solana_intents_by_refs(
        &self,
        references: &[String],
    ) -> Result<Vec<(Uuid, String)>, WalletError> {
        if references.is_empty() {
            return Ok(Vec::new());
        }
        let rows: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT d.deposit_id, o.tenant_id \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.rail = $1 AND d.status IN ('pending', 'expired') AND d.payment_ref = ANY($2)",
        )
        .bind(RAIL_SOLANA)
        .bind(references)
        .fetch_all(self.pool())
        .await?;
        Ok(rows)
    }

    /// Claims one inbound webhook delivery by the transaction signature it
    /// names (issue #1150): the dedup anchor the `POST /api/v1/webhooks/solana`
    /// receiver inserts before it walks any intent. Returns `true` when the
    /// signature was new — the receiver proceeds to match and re-verify —
    /// and `false` when a delivery naming the same signature was already
    /// claimed, so a retried or replayed push acknowledges without a second
    /// chain round-trip. `matched` records how many pending intents the push's
    /// keys resolved to, so the row reads whether the push named a live intent
    /// or a transaction the rail had no stake in. The signature is the same
    /// idempotency anchor `facilitator_tx_hash` records on the credit — a
    /// signature already spent still dedups here, because its re-verify is the
    /// work the replay is spared.
    pub async fn record_solana_webhook_delivery(
        &self,
        signature: &str,
        matched: i32,
    ) -> Result<bool, WalletError> {
        let inserted = sqlx::query(
            "INSERT INTO oxsum.solana_webhook_deliveries (signature, matched) \
             VALUES ($1, $2) \
             ON CONFLICT (signature) DO NOTHING",
        )
        .bind(signature)
        .bind(matched)
        .execute(self.pool())
        .await?
        .rows_affected();
        Ok(inserted > 0)
    }

    /// Verifies and credits a `pending` solana deposit — or an `expired` one
    /// the expiry sweep may have flipped ahead of an on-time payment it never
    /// verified (issue #1174): an `expired` row still runs the verify, and a
    /// payment whose `blockTime` precedes `expiresAt` rescues `expired →
    /// pending` inside the credit's own `FOR UPDATE` transaction — atomically
    /// covering both a row read `expired` and one the sweep flipped while the
    /// verify was in flight — while a still-unpaid row keeps `expired` and a
    /// late one re-marks `late`. The poll pass and the confirm route share
    /// this walk. The deposit row is read unlocked, the `reference` in `meta`
    /// drives `verifier.verify_locked`, and the verdict writes inside a short
    /// transaction that re-claims the row `FOR UPDATE`:
    ///
    /// - **Honoring** — the located transaction's signature is recorded in
    ///   `facilitator_tx_hash`, the ledger credit runs under
    ///   `solana:<signature>`, and the row lands `credited` — or `overpaid`
    ///   when `delivered > expected`, the exception marker that keeps the
    ///   surplus visible in the queue while `entry_id` still proves the
    ///   credit (issue #1142). A replayed poll or a raced confirm replays the
    ///   standing receipt, never a second credit.
    /// - **Short** — a paying transfer was located but delivered under the
    ///   asked amount in the locked asset's base units: the row marks
    ///   `underpaid` with the delivered figures, no credit runs, and the
    ///   deposit waits for the exception queue's pull-payment refund instead
    ///   of polling forever.
    /// - **Late** — the located transfer's on-chain `blockTime` is at/after
    ///   the intent's `expiresAt`: the row marks `late` the same way — the
    ///   refusal that used to loop `pending` every pass now has a name.
    ///
    /// `received_minor` records the asset units the chain delivered converted
    /// back at the locked rate; on `underpaid`/`late` it is the shortfall or
    /// the refused figure for a human, never auto-patched.
    ///
    /// A verification failure (no matching transfer yet, or a dishonoring
    /// one) is `Err(Forbidden)` — the poll surfaces it as "not paid yet" and
    /// the confirm route refuses the submission.
    pub async fn credit_solana_deposit(
        &self,
        wallet: &Wallet,
        deposit_id: Uuid,
        verifier: &SolanaRailVerifier,
        on: time::Date,
    ) -> Result<SolanaCredit, WalletError> {
        // Read the intent without a lock first — the chain round-trips the
        // verify needs (findReference + getTransaction) must not run inside a
        // `FOR UPDATE` window, where they would hold the deposit row's lock
        // across two network calls (issue #1128). The verify is pure read; the
        // state is re-checked under a short transaction before anything writes.
        let row = sqlx::query(
            "SELECT organization_id, amount_minor, status, payment_ref, meta \
             FROM oxsum.deposits \
             WHERE deposit_id = $1 AND rail = $2",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .fetch_optional(self.pool())
        .await?;
        let Some(row) = row else {
            return Ok(SolanaCredit::Settled);
        };
        let organization_id: Uuid = row.try_get("organization_id")?;
        let amount_minor: i64 = row.try_get("amount_minor")?;
        let status: String = row.try_get("status")?;
        let payment_ref: String = row.try_get("payment_ref")?;
        let meta: serde_json::Value = row.try_get("meta")?;
        // `pending` and `expired` proceed — `confirmed`/`credited` is done and
        // the exception statuses are terminal queue markers. `expired` still
        // verifies because the sweep may have flipped the row ahead of an
        // on-time payment it never saw — the 257th intent past a pass's
        // `LIMIT 256`, a row a second unleadered instance expired mid-verify,
        // or the same gap inside this walk between the unlocked read and the
        // `FOR UPDATE` re-check below (issue #1174). The expiry verdict is the
        // paying transaction's own `blockTime`, judged after verify: a payment
        // on-chain before `expiresAt` credits even from `expired`, a late one
        // re-marks `late`, and a still-unpaid row keeps its `expired` — the
        // sweep's original verdict stands. A `flagged` row names its own
        // verdict rather than folding into `Settled`: the confirm route turns
        // it into a named conflict, never the 404 a caller would read as
        // still-settling (issue #1184).
        if status == status::FLAGGED {
            return Ok(SolanaCredit::Flagged);
        }
        if status != "pending" && status != "expired" {
            return Ok(SolanaCredit::Settled);
        }
        // Verify under the terms this intent locked in `meta` — its own
        // promise, not the deployment's live config, so a mid-flight
        // OXSUM_SOLANA_* change cannot reprice or re-target it (issue #1127).
        let payment = match verifier
            .verify_locked(payment_ref.as_bytes(), Some(amount_minor), &meta)
            .await
        {
            SolanaVerification::Honoring(payment) | SolanaVerification::Short(payment) => payment,
            // The chain provably has no honoring transfer — the only verdict
            // the expiry sweep may act on (issue #1174).
            SolanaVerification::Unpaid => return Ok(SolanaCredit::Unpaid),
            // The walk could not reach a verdict (a lookup failure or an
            // unconfirmable candidate) — defer, never expire (issue #1174).
            SolanaVerification::Deferred => {
                self.record_solana_defer(deposit_id).await;
                return Ok(SolanaCredit::Deferred);
            }
        };
        // The under/over verdict is in the locked asset's base units —
        // lamports for `sol`, the mint's units for SPL (issue #1142).
        let short = payment.context["delivered"].as_i64() < payment.context["expected"].as_i64();
        // Expiry is the chain's clock, not the server's (issue #1128): a
        // payment is late only when its `blockTime` is at/after the intent's
        // `expiresAt`. A `blockTime` the chain did not report is treated as
        // unverifiable timing and refused — never silently accepted. The
        // `late` mark precedes the `underpaid` one: a late transfer is
        // refundable whatever it delivered, and `meta` still records the
        // shortfall for the queue.
        let expires_at = meta["expiresAt"].as_str().and_then(|s| {
            time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()
        });
        let block_time = payment.context["blockTime"].as_i64();
        let late = match (expires_at, block_time) {
            (Some(expiry), Some(bt)) => time::OffsetDateTime::from_unix_timestamp(bt)
                .map(|b| b >= expiry)
                .unwrap_or(true),
            (Some(_), None) => {
                // Missing blockTime = unverifiable timing — defer, never
                // unpaid (issue #1174). The confirm route still reads a
                // refusal through its Deferred arm.
                tracing::warn!(
                    %deposit_id,
                    "the chain did not report a blockTime; the verify defers"
                );
                self.record_solana_defer(deposit_id).await;
                return Ok(SolanaCredit::Deferred);
            }
            _ => false,
        };
        if late {
            self.mark_solana_exception(deposit_id, status::LATE, &payment.payer, &payment.context)
                .await?;
            return Ok(SolanaCredit::Late);
        }
        if short {
            self.mark_solana_exception(
                deposit_id,
                status::UNDERPAID,
                &payment.payer,
                &payment.context,
            )
            .await?;
            return Ok(SolanaCredit::Underpaid);
        }
        // Pre-credit sanctions screening on every debited funding party
        // (issues #1144, #1178): each address the transfer debited — the
        // funding source(s) and the fee payer, or every debited token
        // account's owner — is checked once the payment is otherwise
        // creditable, so a sanctioned source cannot launder through a clean
        // relayer's fee-only debit. A late or mistimed transfer is refused
        // above before the screen ever runs, so the review queue only ever
        // parks payments that *would* have credited. `Flagged` parks the row
        // at `flagged` — never credited, never auto-refunded — with
        // `meta.screening` recording the verdict. `TemporarilyUnavailable`
        // leaves the row `pending`: a screening service that cannot answer
        // is not a clear, and deny-until-cleared refuses to book unscreened
        // money, so the next pass retries. The screen runs outside any row
        // lock, the same read-only footing the chain RPCs already take.
        match verifier.screen_payer(&payment).await {
            ScreenVerdict::Clear => {}
            ScreenVerdict::Flagged {
                source,
                reason,
                address,
            } => {
                self.flag_solana_deposit(deposit_id, &meta, &payment, &source, &reason, &address)
                    .await?;
                // The flag is a named verdict, not "nothing settled": the
                // confirm route answers a `flagged` conflict the customer's
                // status line maps onto the held-for-review copy, and the
                // operator's queue is where the review happens (issue
                // #1184).
                return Ok(SolanaCredit::Flagged);
            }
            ScreenVerdict::TemporarilyUnavailable => {
                // A screening non-answer is NOT unpaid — defer so the row
                // stays pending for the next pass and never feeds the expiry
                // sweep (issue #1174).
                self.record_solana_defer(deposit_id).await;
                return Ok(SolanaCredit::Deferred);
            }
        }
        // Record the located signature before the credit runs — the chain's
        // own idempotency anchor, durable whether the credit lands this pass.
        let settlement = match verifier.settle(&payment).await {
            Ok(settlement) => settlement,
            // A settle refusal is NOT unpaid — defer, never expire (issue
            // #1174). The confirm route still reads a refusal via Deferred.
            Err(refusal) => {
                tracing::warn!(
                    %deposit_id,
                    reason = %refusal.reason,
                    "the settle refused; the deposit stays pending"
                );
                self.record_solana_defer(deposit_id).await;
                return Ok(SolanaCredit::Deferred);
            }
        };
        // The write half: a short transaction re-claims the row FOR UPDATE
        // and re-checks where it landed while the RPC ran. `pending` proceeds;
        // `expired` rescues to `pending` — a sweep may have flipped the row
        // between this walk's unlocked read and now, and the verdict already
        // computed above proved the payment on-time, honoring and screened,
        // so the rescue and the credit are one atomic step (issue #1174);
        // anything else means a raced pass settled or walked it — `Settled`.
        let mut tx = wallet.begin_financial().await?;
        wallet.lock_append_in(&mut tx).await?;
        let current: String = sqlx::query_scalar(
            "SELECT status FROM oxsum.deposits \
             WHERE deposit_id = $1 FOR UPDATE",
        )
        .bind(deposit_id)
        .fetch_one(tx.connection())
        .await?;
        match current.as_str() {
            "pending" => {}
            "expired" => {
                sqlx::query(
                    "UPDATE oxsum.deposits SET status = 'pending', updated_at = now() \
                     WHERE deposit_id = $1 AND status = 'expired'",
                )
                .bind(deposit_id)
                .execute(tx.connection())
                .await?;
            }
            _ => {
                tx.commit().await?;
                return Ok(SolanaCredit::Settled);
            }
        }
        // One signature credits one deposit ever: a transaction carrying two
        // references pays once, so a second intent naming an already-used
        // signature must be refused, not credited in a second organization's
        // ledger (issue #1124). The pre-check gives a clean refusal; the
        // `deposits_solana_tx_hash` partial unique index is the backstop for
        // the race where two intents claim the same signature at once.
        // `SELECT EXISTS` answers bool — a bare `SELECT 1` decodes as INT4 and
        // the i64 scalar read it under would 500 the refusal.
        let already_used: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM oxsum.deposits \
             WHERE rail = $1 AND facilitator_tx_hash = $2 AND deposit_id <> $3)",
        )
        .bind(RAIL_SOLANA)
        .bind(&settlement.tx_hash)
        .bind(deposit_id)
        .fetch_one(tx.connection())
        .await?;
        if already_used {
            return Err(WalletError::Forbidden(
                "the paying transaction already credited another deposit".into(),
            ));
        }
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = 'confirmed', facilitator_tx_hash = $1, \
                 received_minor = $2, updated_at = now() \
             WHERE deposit_id = $3 AND status = 'pending'",
        )
        .bind(&settlement.tx_hash)
        .bind(payment.context["receivedCredits"].as_i64())
        .bind(deposit_id)
        .execute(tx.connection())
        .await
        .map_err(|e| {
            // A unique violation on deposits_solana_tx_hash means a concurrent
            // intent claimed this signature first — a double-spend refusal,
            // not a storage fault.
            if let sqlx::Error::Database(ref db) = e
                && db.code().as_deref() == Some("23505")
            {
                return WalletError::Forbidden(
                    "the paying transaction already credited another deposit".into(),
                );
            }
            WalletError::from(e)
        })?;
        // The credit replays under the signature-derived key: a retried or
        // raced call answers the standing receipt (`is_new: false`), never a
        // second credit.
        let credit_key = format!("solana:{}", settlement.tx_hash);
        let receipt = wallet
            .top_up_in(&mut tx, &credit_key, payment.amount_minor, on)
            .await?;
        // An over-delivery credits the opened amount — never the surplus —
        // and the row lands `overpaid`: the exception marker the queue reads
        // while `entry_id` still proves the credit ran (issue #1142).
        let overpaid = payment.context["delivered"].as_i64() > payment.context["expected"].as_i64();
        let landing = if overpaid {
            status::OVERPAID
        } else {
            "credited"
        };
        // Merge the attributed payer beside the verification figures so every
        // terminal `meta` reads the same (issue #1186): the queue row and the
        // CSV's `payer` column take `meta.payerAddress` from here.
        let flipped = sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = $4, entry_id = $1, \
                 meta = meta || jsonb_build_object( \
                     'signature', $2::text, \
                     'delivered', $5::bigint, \
                     'expected', $6::bigint, \
                     'receivedCredits', $7::bigint, \
                     'payerAddress', $8::text, \
                     'overpaid', $9::boolean), \
                 updated_at = now() \
             WHERE deposit_id = $3 AND status <> 'credited'",
        )
        .bind(*receipt.entry_id.as_uuid())
        .bind(&settlement.tx_hash)
        .bind(deposit_id)
        .bind(landing)
        .bind(payment.context["delivered"].as_i64())
        .bind(payment.context["expected"].as_i64())
        .bind(payment.context["receivedCredits"].as_i64())
        .bind(payment.context["payerAddress"].as_str())
        .bind(overpaid)
        .execute(tx.connection())
        .await?
        .rows_affected();
        if flipped > 0 {
            Self::enqueue_event(
                &mut tx,
                organization_id,
                DEPOSIT_CREDITED,
                json!({
                    "rail": RAIL_SOLANA,
                    "paymentRef": payment_ref,
                    "amountMinor": payment.amount_minor,
                    "signature": settlement.tx_hash,
                    "entryId": receipt.entry_id.as_uuid(),
                }),
            )
            .await?;
            if let Ok(available) = wallet.available_in(tx.connection()).await {
                Self::clear_balance_low(&mut tx, organization_id, available).await?;
            }
        }
        tx.commit().await?;
        Ok(SolanaCredit::Credited(receipt))
    }

    /// Marks a `pending` deposit's terminal exception (`underpaid` or
    /// `late`): records the located signature as spent — the same
    /// `deposits_solana_tx_hash` dedup the credit path relies on, so the
    /// paying transaction cannot be claimed by a second intent — and merges
    /// the verification facts into `meta` for the queue row. An `expired` row
    /// accepts the mark too: the sweep may have flipped the row before this
    /// pass's verify located the transfer, and a late or short payment that
    /// *did* land belongs on the queue, not silently dropped (issue #1174).
    /// The write is status-guarded so a raced pass that already settled the
    /// row simply no-ops, and a signature already claimed elsewhere is the
    /// same `Forbidden` double-spend refusal the credit path answers.
    async fn mark_solana_exception(
        &self,
        deposit_id: Uuid,
        marker: &'static str,
        signature: &str,
        context: &serde_json::Value,
    ) -> Result<(), WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let still_open: bool = sqlx::query_scalar(
            "SELECT status IN ('pending', 'expired') FROM oxsum.deposits \
             WHERE deposit_id = $1 FOR UPDATE",
        )
        .bind(deposit_id)
        .fetch_one(tx.connection())
        .await?;
        if !still_open {
            // A raced pass already walked the row — the mark is a no-op, the
            // deposit is where the other verdict left it.
            tx.commit().await?;
            return Ok(());
        }
        let already_used: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM oxsum.deposits \
             WHERE rail = $1 AND facilitator_tx_hash = $2 AND deposit_id <> $3)",
        )
        .bind(RAIL_SOLANA)
        .bind(signature)
        .bind(deposit_id)
        .fetch_one(tx.connection())
        .await?;
        if already_used {
            return Err(WalletError::Forbidden(
                "the paying transaction already credited another deposit".into(),
            ));
        }
        // The same terminal record the credit path merges (issue #1186):
        // `payerAddress` rides beside the figures so the queue row and the
        // CSV's `payer` column attribute the payer the screen or a refund
        // decision needs.
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = $1, facilitator_tx_hash = $2, received_minor = $3, \
                 meta = meta || jsonb_build_object( \
                     'signature', $2::text, \
                     'delivered', $4::bigint, \
                     'expected', $5::bigint, \
                     'receivedCredits', $6::bigint, \
                     'payerAddress', $9::text, \
                     'blockTime', $7::bigint, \
                     'exception', $1::text), \
                 updated_at = now() \
             WHERE deposit_id = $8 AND status IN ('pending', 'expired')",
        )
        .bind(marker)
        .bind(signature)
        .bind(context["receivedCredits"].as_i64())
        .bind(context["delivered"].as_i64())
        .bind(context["expected"].as_i64())
        .bind(context["receivedCredits"].as_i64())
        .bind(context["blockTime"].as_i64())
        .bind(deposit_id)
        .bind(context["payerAddress"].as_str())
        .execute(tx.connection())
        .await
        .map_err(|e| {
            // The signature-claimed race's backstop — see the credit path.
            if let sqlx::Error::Database(ref db) = e
                && db.code().as_deref() == Some("23505")
            {
                return WalletError::Forbidden(
                    "the paying transaction already credited another deposit".into(),
                );
            }
            WalletError::from(e)
        })?;
        tx.commit().await?;
        Ok(())
    }

    /// Parks a verified-but-flagged deposit at `flagged` (issue #1144): the
    /// transfer honored the intent's terms but the payer hit a sanctions
    /// screen, so the money is held for the operator queue — never credited,
    /// never auto-refunded. `meta.screening` records what the screen answered
    /// (`verdict`, `source`, `reason`, the flagged `address`, the screened
    /// `addresses` and `at`, plus the located `signature`) so a reviewer reads
    /// why the row is parked without re-deriving it; `facilitator_tx_hash`
    /// takes the signature too, so the flag and the double-spend index agree
    /// on which transaction is held. The verified figures
    /// (`delivered`/`expected`/`receivedCredits`/`blockTime`) merge alongside
    /// so a later screening-clear credits under the recorded terms without a
    /// second chain round-trip (issue #1184).
    /// The row is re-claimed `FOR UPDATE` inside a short transaction —
    /// a raced credit that already landed or a second flagging pass is a
    /// no-op — and an `expired` row whose payment verified on-time rescues
    /// into the flag the same way (the sweep's unpaid verdict went stale,
    /// issue #1174).
    async fn flag_solana_deposit(
        &self,
        deposit_id: Uuid,
        meta: &serde_json::Value,
        payment: &crate::x402::VerifiedPayment,
        source: &str,
        reason: &str,
        flagged_address: &str,
    ) -> Result<(), WalletError> {
        let signature = payment.context["signature"].as_str().unwrap_or_default();
        let payer = payment.context["payerAddress"].as_str().unwrap_or_default();
        // `address` records the party the screen actually flagged — which may
        // be a debited funding source, not the representative `payerAddress`
        // (issue #1204). `addresses` keeps the whole screened set so the walk
        // still reads which wallets it covered (issue #1178); `payerAddress`
        // remains the representative the queue row shows.
        let payers = payment.context["payerAddresses"].clone();
        let at = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default();
        let mut flag_meta = meta.clone();
        flag_meta["screening"] = json!({
            "verdict": "flagged",
            "source": source,
            "reason": reason,
            // The address that actually hit the screen — the record the
            // operator reviews — not the representative `payerAddress`
            // (issue #1204). `addresses` below still lists every party the
            // walk screened; `payerAddress` (recorded beside it) stays the
            // queue's representative.
            "address": flagged_address,
            "payerAddress": payer,
            "addresses": payers,
            "at": at,
        });
        flag_meta["signature"] = json!(signature);
        // The same terminal record the other marks merge (issue #1186): the
        // flagged row records what the chain delivered against the intent's
        // demand — `payerAddress`, `delivered`, `expected`, `receivedCredits`
        // — so the queue row and the CSV's `payer`/`delivered`/`expected`
        // columns read the parked deposit like any other terminal state, and
        // the refund lifecycle can freeze `delivered` as the owed amount
        // (issue #1175).
        flag_meta["payerAddress"] = payment.context["payerAddress"].clone();
        flag_meta["delivered"] = payment.context["delivered"].clone();
        flag_meta["expected"] = payment.context["expected"].clone();
        flag_meta["receivedCredits"] = payment.context["receivedCredits"].clone();
        flag_meta["blockTime"] = payment.context["blockTime"].clone();
        flag_meta["exception"] = json!(status::FLAGGED);
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let still_open: bool = sqlx::query_scalar(
            "SELECT status IN ('pending', 'expired') FROM oxsum.deposits \
             WHERE deposit_id = $1 FOR UPDATE",
        )
        .bind(deposit_id)
        .fetch_one(tx.connection())
        .await?;
        if !still_open {
            // A raced pass already walked the row — the flag is a no-op, the
            // deposit is where the other verdict left it.
            tx.commit().await?;
            return Ok(());
        }
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = 'flagged', facilitator_tx_hash = $1, meta = $2, \
                 received_minor = $5, updated_at = now() \
             WHERE deposit_id = $3 AND rail = $4 AND status IN ('pending', 'expired')",
        )
        .bind(signature)
        .bind(&flag_meta)
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .bind(payment.context["receivedCredits"].as_i64())
        .execute(tx.connection())
        .await
        .map_err(|e| {
            // The signature may already sit on another deposit — flagged or
            // credited: one on-chain transaction still pays at most one
            // deposit (issue #1124's rule holds under screening), and a
            // `deposits_solana_tx_hash` violation is the same Forbidden the
            // credit arm raises, never a storage 500.
            if let sqlx::Error::Database(ref db) = e
                && db.code().as_deref() == Some("23505")
            {
                return WalletError::Forbidden(
                    "the paying transaction already settled another deposit".into(),
                );
            }
            WalletError::from(e)
        })?;
        tx.commit().await?;
        Ok(())
    }

    /// The operator's screening queue (issue #1144): every `flagged` solana
    /// deposit, newest first — the deposits a payer hit parked before credit.
    /// The row shape is the same [`AdminDeposit`] the money-in view lists;
    /// `meta.screening` carries the verdict detail a reviewer reads. #1142's
    /// broader exception queue lands on this same `flagged` status — this is
    /// the deposit-level half, shipped ahead of the queue's filters.
    pub async fn admin_flagged_solana_deposits(
        &self,
        limit: i64,
    ) -> Result<Vec<crate::AdminDeposit>, WalletError> {
        let rows = sqlx::query(
            "SELECT d.deposit_id, d.organization_id, o.name AS organization, d.rail, \
                    d.payment_ref, d.amount_minor, d.received_minor, d.status, \
                    d.entry_id, d.reversal_entry_id, d.reversed_at, d.created_at, \
                    d.meta->>'refundStatus' AS refund_status, \
                    (d.meta->>'disputedAt')::timestamptz AS disputed_at, \
                    d.meta->'screening' AS screening \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.rail = $1 AND d.status = 'flagged' \
             ORDER BY d.created_at DESC, d.deposit_id DESC \
             LIMIT $2",
        )
        .bind(RAIL_SOLANA)
        .bind(limit)
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|row| {
                Ok(crate::AdminDeposit {
                    deposit_id: row.try_get("deposit_id")?,
                    organization_id: row.try_get("organization_id")?,
                    organization: row.try_get("organization")?,
                    rail: row.try_get("rail")?,
                    payment_ref: row.try_get("payment_ref")?,
                    amount_minor: row.try_get("amount_minor")?,
                    received_minor: row.try_get("received_minor")?,
                    status: row.try_get("status")?,
                    entry_id: row.try_get("entry_id")?,
                    reversal_entry_id: row.try_get("reversal_entry_id")?,
                    reversed_at: row.try_get("reversed_at")?,
                    refund_status: row.try_get("refund_status")?,
                    disputed_at: row.try_get("disputed_at")?,
                    screening: row.try_get("screening")?,
                    created_at: row.try_get("created_at")?,
                })
            })
            .collect()
    }

    /// The rail's operator-health snapshot (issue #1145): the per-status
    /// deposit counts the `solana_exception_queue_depth{status}` gauge emits,
    /// plus the paid-but-uncredited figure — deposits whose `confirmed` state
    /// means the chain validated a paying transaction yet the ledger credit
    /// never landed (a crash between the `confirmed` and `credited` writes).
    /// The poll emits this every pass so a scrape reads the same view the
    /// pass worked from, not a point-in-time query of its own.
    ///
    /// `(status_counts, paid_uncredited, paid_uncredited_oldest_secs)` —
    /// `paid_uncredited` is the number of `confirmed` rows (the only
    /// "verified on-chain, not credited" state the walk produces),
    /// `paid_uncredited_oldest_secs` the age in seconds since the oldest
    /// one's `updated_at` — the row's own clock, the closest durable figure
    /// to the chain's `blockTime` the table records — `None` when there is
    /// none. `long_deferred` is the `pending` rows whose defer signal crossed
    /// the concern line: a `deferCount` of at least
    /// [`SOLANA_LONG_DEFER_WINDOWS`] distinct counting windows, or a
    /// `firstDeferredAt` older than [`SOLANA_LONG_DEFER_AGE_HOURS`] (issues
    /// #1209, #1212) — a deferred verdict is a signal, not a status, so the
    /// count is the only place a stuck verify surfaces.
    pub async fn solana_deposit_health(
        &self,
    ) -> Result<(Vec<(String, i64)>, i64, Option<i64>, i64), WalletError> {
        let status_counts: Vec<(String, i64)> = sqlx::query_as(
            "SELECT status, count(*) FROM oxsum.deposits \
             WHERE rail = $1 GROUP BY status",
        )
        .bind(RAIL_SOLANA)
        .fetch_all(self.pool())
        .await?;
        let (paid_uncredited, oldest): (i64, Option<i64>) = sqlx::query_as(
            "SELECT count(*), \
                    max(EXTRACT(EPOCH FROM (now() - updated_at)))::bigint \
             FROM oxsum.deposits \
             WHERE rail = $1 AND status = 'confirmed'",
        )
        .bind(RAIL_SOLANA)
        .fetch_one(self.pool())
        .await?;
        let long_deferred: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM oxsum.deposits \
             WHERE rail = $1 AND status = 'pending' \
               AND (COALESCE((meta->>'deferCount')::int, 0) >= $2 \
                    OR (meta->>'firstDeferredAt')::timestamptz \
                       <= now() - make_interval(hours => $3::int))",
        )
        .bind(RAIL_SOLANA)
        .bind(SOLANA_LONG_DEFER_WINDOWS)
        .bind(SOLANA_LONG_DEFER_AGE_HOURS)
        .fetch_one(self.pool())
        .await?;
        Ok((status_counts, paid_uncredited, oldest, long_deferred))
    }

    /// Records a deferred verify against a still-`pending` row. Every defer
    /// stamps `meta.lastDeferredAt` (and `firstDeferredAt` once), but
    /// `meta.deferCount` grows at most once per
    /// [`SOLANA_DEFER_COUNT_WINDOW_SECS`]: a bump stamps `meta.deferCountedAt`
    /// and the next one waits until that stamp is a window old (issue #1212).
    /// The 15 s poll and a customer re-pressing confirm defer the same row
    /// many times a minute; counting each verdict made a short outage read as
    /// a stuck deposit. A row counted before the window existed (no
    /// `deferCountedAt`) restarts at 1 so its per-verdict legacy figure does
    /// not trip the alert. A long-deferred intent is a signal, not a verdict —
    /// [`solana_deposit_health`](Self::solana_deposit_health) surfaces it
    /// without the sweep ever touching it. No status, and no `updated_at`,
    /// changes here (issue #1209 follow-up).
    async fn record_solana_defer(&self, deposit_id: Uuid) {
        if let Err(error) = sqlx::query(
            "UPDATE oxsum.deposits \
             SET meta = meta || jsonb_build_object( \
                     'lastDeferredAt', now(), \
                     'firstDeferredAt', COALESCE(meta->>'firstDeferredAt', \
                                                to_char(now(), 'YYYY-MM-DD\"T\"HH24:MI:SSZ'))) \
                 || CASE \
                      WHEN meta->>'deferCountedAt' IS NULL THEN \
                        jsonb_build_object('deferCount', 1, 'deferCountedAt', now()) \
                      WHEN (meta->>'deferCountedAt')::timestamptz \
                           <= now() - make_interval(secs => $3::double precision) THEN \
                        jsonb_build_object( \
                          'deferCount', COALESCE((meta->>'deferCount')::int, 0) + 1, \
                          'deferCountedAt', now()) \
                      ELSE '{}'::jsonb \
                    END \
             WHERE deposit_id = $1 AND rail = $2 AND status = 'pending'",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .bind(SOLANA_DEFER_COUNT_WINDOW_SECS as f64)
        .execute(self.pool())
        .await
        {
            // The signal must never break the credit walk — a failed stamp is
            // noise in the log, not a changed verdict.
            tracing::warn!(%deposit_id, error = %error, "could not stamp the solana defer");
        }
    }

    /// Moves a Solana deposit to `expired` — the poll's outcome once
    /// `meta.expiresAt` has passed without a matching transfer, a no-op on a
    /// deposit that already ended its walk. Only a `pending` row expires:
    /// `confirmed` means the chain validated a paying transaction whose
    /// credit has not landed yet — expiring it would bury real money the
    /// exception surface exists to recover (issue #1174).
    pub async fn expire_solana_deposit(&self, deposit_id: Uuid) -> Result<(), WalletError> {
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = 'expired', updated_at = now(), \
                 meta = meta || jsonb_build_object('expiredAt', now()) \
             WHERE deposit_id = $1 AND rail = $2 AND status = 'pending'",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// The operator exception queue (issue #1142): solana deposits in the
    /// exception statuses, newest first. `status` narrows to one of
    /// [`status::EXCEPTIONS`]; `after` resumes the keyset walk at the cursor
    /// the previous page answered.
    ///
    /// Read-only: the queue is what the rail marked and the refund lifecycle
    /// walked; nothing here moves money — the multisig payout is out-of-band
    /// by design.
    pub async fn solana_exception_deposits(
        &self,
        status: Option<&str>,
        limit: i64,
        after: Option<(time::OffsetDateTime, Uuid)>,
    ) -> Result<Vec<SolanaExceptionDeposit>, WalletError> {
        let rows = sqlx::query(
            "SELECT d.deposit_id, d.organization_id, o.name AS organization, \
                    d.status, d.payment_ref, d.amount_minor, d.received_minor, \
                    d.entry_id, d.facilitator_tx_hash, d.meta, \
                    d.created_at, d.updated_at \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.rail = $1 \
               AND ($2::text IS NULL AND d.status = ANY($3) OR d.status = $2) \
               AND ($4::timestamptz IS NULL \
                    OR (d.created_at, d.deposit_id) < ($4, $5)) \
             ORDER BY d.created_at DESC, d.deposit_id DESC \
             LIMIT $6",
        )
        .bind(RAIL_SOLANA)
        .bind(status)
        .bind(status::EXCEPTIONS)
        .bind(after.map(|(at, _)| at))
        .bind(after.map(|(_, id)| id))
        .bind(limit)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(exception_from_row).collect()
    }

    /// The reconciliation export's row set (issue #1149): every solana
    /// deposit whose `created_at` falls inside `[from, to)` — all statuses,
    /// not only the exception ones, because a line-by-line vault
    /// reconciliation wants the credited rows too. Ordered oldest first so
    /// the CSV reads chronologically; bounded at `limit` — the route layers
    /// the truncation marker on top.
    pub async fn solana_deposits_window(
        &self,
        from: time::OffsetDateTime,
        to: time::OffsetDateTime,
        limit: i64,
    ) -> Result<Vec<SolanaExceptionDeposit>, WalletError> {
        let rows = sqlx::query(
            "SELECT d.deposit_id, d.organization_id, o.name AS organization, \
                    d.status, d.payment_ref, d.amount_minor, d.received_minor, \
                    d.entry_id, d.facilitator_tx_hash, d.meta, \
                    d.created_at, d.updated_at \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.rail = $1 AND d.created_at >= $2 AND d.created_at < $3 \
             ORDER BY d.created_at, d.deposit_id \
             LIMIT $4",
        )
        .bind(RAIL_SOLANA)
        .bind(from)
        .bind(to)
        .bind(limit)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(exception_from_row).collect()
    }

    /// Which of `signatures` already name a recorded solana deposit — the
    /// scan's match set (issue #1149): an on-chain signature that paid
    /// `payTo` but appears nowhere in `facilitator_tx_hash` is money that
    /// arrived with no intent. The comparison is exact-string over the whole
    /// rail — the `deposits_solana_tx_hash` index makes it cheap.
    pub async fn solana_recorded_signatures(
        &self,
        signatures: &[String],
    ) -> Result<std::collections::HashSet<String>, WalletError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT facilitator_tx_hash FROM oxsum.deposits \
             WHERE rail = $1 AND facilitator_tx_hash = ANY($2)",
        )
        .bind(RAIL_SOLANA)
        .bind(signatures)
        .fetch_all(self.pool())
        .await?;
        Ok(rows.into_iter().collect())
    }

    /// One solana deposit as its own organization sees it — the customer side
    /// of the exception surface: a `refund_pending` row is where their
    /// refund-address form writes. `None` when the deposit is not the
    /// organization's to read.
    pub async fn solana_deposit_for(
        &self,
        organization_id: Uuid,
        deposit_id: Uuid,
    ) -> Result<Option<SolanaExceptionDeposit>, WalletError> {
        let row = sqlx::query(
            "SELECT d.deposit_id, d.organization_id, o.name AS organization, \
                    d.status, d.payment_ref, d.amount_minor, d.received_minor, \
                    d.entry_id, d.facilitator_tx_hash, d.meta, \
                    d.created_at, d.updated_at \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.rail = $1 AND d.deposit_id = $2 AND d.organization_id = $3",
        )
        .bind(RAIL_SOLANA)
        .bind(deposit_id)
        .bind(organization_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(|row| exception_from_row(&row)).transpose()
    }

    /// The organization's own solana deposits in the exception statuses —
    /// the customer Topup surface's "your deposit needs attention" list,
    /// newest first.
    pub async fn solana_exception_deposits_for(
        &self,
        organization_id: Uuid,
        limit: i64,
    ) -> Result<Vec<SolanaExceptionDeposit>, WalletError> {
        let rows = sqlx::query(
            "SELECT d.deposit_id, d.organization_id, o.name AS organization, \
                    d.status, d.payment_ref, d.amount_minor, d.received_minor, \
                    d.entry_id, d.facilitator_tx_hash, d.meta, \
                    d.created_at, d.updated_at \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.rail = $1 AND d.organization_id = $2 \
               AND d.status = ANY($3) \
             ORDER BY d.created_at DESC, d.deposit_id DESC \
             LIMIT $4",
        )
        .bind(RAIL_SOLANA)
        .bind(organization_id)
        .bind(status::EXCEPTIONS)
        .bind(limit)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(exception_from_row).collect()
    }

    /// Opens a pull-payment refund on an exception deposit (issue #1142):
    /// `underpaid`/`overpaid`/`late`/`flagged` → `refund_pending`, with
    /// `meta.refund` recording who asked, when and why — and, since issue
    /// #1175, *what*: the frozen `amount`/`asset`/`mint` the payout must
    /// honor. The figure is the exception's own arithmetic, computed from the
    /// meta the marking path recorded: `overpaid` owes only the surplus
    /// (`delivered − expected` — the opened amount already credited, so
    /// refunding the whole `delivered` would hand the customer both credit
    /// and principal); `underpaid`/`late`/`flagged` owe the whole
    /// `delivered`. A row that cannot name an honest amount — no `delivered`
    /// recorded, or a non-positive surplus — refuses the open: the operator
    /// reconciles that row by hand rather than opening a refund the complete
    /// path could never verify.
    ///
    /// Re-requesting an open refund replays the standing row — the same
    /// idempotent answer a double click expects — while a `refunded` deposit
    /// and every non-refundable status is a `Conflict`, and an unknown one a
    /// `NotFound`.
    ///
    /// Nothing moves on-chain: the multisig pays out-of-band by design, and
    /// the row only records that a refund was *opened*.
    pub async fn solana_request_refund(
        &self,
        deposit_id: Uuid,
        requested_by: &str,
        reason: &str,
    ) -> Result<SolanaExceptionDeposit, WalletError> {
        if reason.trim().is_empty() {
            return Err(WalletError::InvalidInput(
                "a refund request needs a reason".into(),
            ));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let row = sqlx::query(
            "SELECT status, meta FROM oxsum.deposits \
             WHERE deposit_id = $1 AND rail = $2 FOR UPDATE",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .fetch_optional(tx.connection())
        .await?;
        let Some(row) = row else {
            return Err(WalletError::NotFound("the deposit is not known".into()));
        };
        let current: String = row.try_get("status")?;
        let meta: serde_json::Value = row.try_get("meta")?;
        if current == status::REFUND_PENDING {
            // A replayed request answers the standing refund.
            tx.commit().await?;
            return self.solana_exception_deposit(deposit_id).await;
        }
        if !status::REFUNDABLE.contains(&current.as_str()) {
            return Err(WalletError::Conflict(format!(
                "a {current} deposit is not refundable"
            )));
        }
        // Freeze the payout's terms at open — the figure the multisig signs
        // and the complete path verifies against. `refund_amount_for`
        // returns `None` only when `meta.delivered` was never recorded.
        let amount = refund_amount_for(&meta)
            .filter(|amount| *amount > 0)
            .ok_or_else(|| {
                WalletError::Conflict(
                    "the deposit records no refundable amount to open a refund on".into(),
                )
            })?;
        // The asset the refund repays is the one the intent locked — read it
        // off `meta` exactly the way the queue row does.
        let asset = meta["asset"].as_str().map(str::to_owned);
        let mint = meta["splToken"].as_str().map(str::to_owned);
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = 'refund_pending', \
                 meta = meta || jsonb_build_object('refund', \
                     jsonb_build_object( \
                         'requestedBy', $2::text, \
                         'requestedAt', now()::text, \
                         'reason', $3::text, \
                         'amount', $5::bigint, \
                         'asset', $6::text, \
                         'mint', $7::text)), \
                 updated_at = now() \
             WHERE deposit_id = $1 AND status = ANY($4)",
        )
        .bind(deposit_id)
        .bind(requested_by)
        .bind(reason)
        .bind(status::REFUNDABLE)
        .bind(amount)
        .bind(asset)
        .bind(mint)
        .execute(tx.connection())
        .await?;
        tx.commit().await?;
        self.solana_exception_deposit(deposit_id).await
    }

    /// Records the customer's pull-payment refund address on a
    /// `refund_pending` deposit (issue #1142): the rail never derives the
    /// payer — the customer names where the refund goes, validated as a
    /// base58-encoded 32-byte Solana public key. Once an operator approves
    /// the refund the address is frozen — a post-approval edit could redirect
    /// the payout the multisig is about to sign.
    pub async fn solana_set_refund_address(
        &self,
        organization_id: Uuid,
        deposit_id: Uuid,
        address: &str,
    ) -> Result<SolanaExceptionDeposit, WalletError> {
        if solana_pubkey(address).is_none() {
            return Err(WalletError::InvalidInput(
                "the refund address is not a base58 Solana public key".into(),
            ));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let row = sqlx::query(
            "SELECT status, meta FROM oxsum.deposits \
             WHERE deposit_id = $1 AND rail = $2 AND organization_id = $3 \
             FOR UPDATE",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .bind(organization_id)
        .fetch_optional(tx.connection())
        .await?;
        // One answer for "never existed" and "not yours" — the org scope is
        // part of the lookup itself.
        let Some(row) = row else {
            return Err(WalletError::NotFound("the deposit is not known".into()));
        };
        let current: String = row.try_get("status")?;
        if current != status::REFUND_PENDING {
            return Err(WalletError::Conflict(format!(
                "a {current} deposit is not awaiting a refund address"
            )));
        }
        let meta: serde_json::Value = row.try_get("meta")?;
        if meta["refund"]["approvedAt"].is_string() {
            return Err(WalletError::Conflict(
                "the refund is already approved; its address is frozen".into(),
            ));
        }
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET meta = meta || jsonb_build_object( \
                     'refundAddress', $2::text, \
                     'refund', COALESCE(meta->'refund', '{}'::jsonb) || \
                         jsonb_build_object('addressedAt', now()::text)), \
                 updated_at = now() \
             WHERE deposit_id = $1 AND status = 'refund_pending'",
        )
        .bind(deposit_id)
        .bind(address.trim())
        .execute(tx.connection())
        .await?;
        tx.commit().await?;
        self.solana_exception_deposit(deposit_id).await
    }

    /// Approves an opened refund (issue #1142): records the approval in
    /// `meta.refund` so the multisig operator knows this refund cleared
    /// review and the payout may be signed. The customer must have named
    /// their refund address first — an approval with nowhere to pay is a
    /// `Conflict`. Approving an already-approved refund replays.
    ///
    /// `screened_address` is the refund address the caller just screened
    /// clear (issue #1184): the approval binds to *that* address, so a
    /// customer edit that lands between the screen and the approval — the
    /// pre-freeze window — is a `Conflict` that makes the caller re-screen
    /// rather than approving an unscreened destination. `None` means the
    /// deployment has no screening gate configured; the standing address is
    /// approved unchanged, exactly as before.
    pub async fn solana_approve_refund(
        &self,
        deposit_id: Uuid,
        approved_by: &str,
        screened_address: Option<&str>,
    ) -> Result<SolanaExceptionDeposit, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let row = sqlx::query(
            "SELECT status, meta FROM oxsum.deposits \
             WHERE deposit_id = $1 AND rail = $2 FOR UPDATE",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .fetch_optional(tx.connection())
        .await?;
        let Some(row) = row else {
            return Err(WalletError::NotFound("the deposit is not known".into()));
        };
        let current: String = row.try_get("status")?;
        if current != status::REFUND_PENDING {
            return Err(WalletError::Conflict(format!(
                "a {current} deposit has no refund to approve"
            )));
        }
        let meta: serde_json::Value = row.try_get("meta")?;
        if !meta["refundAddress"].is_string() {
            return Err(WalletError::Conflict(
                "the customer has not supplied a refund address".into(),
            ));
        }
        if let Some(screened) = screened_address
            && meta["refundAddress"].as_str() != Some(screened)
        {
            // The address changed after the caller screened it — an approval
            // bound to the stale read could pay an unscreened destination.
            // Refuse: the caller reads the standing address, re-screens and
            // approves again.
            return Err(WalletError::Conflict(
                "the refund address changed after it was screened; re-screen and approve again"
                    .into(),
            ));
        }
        if meta["refund"]["approvedAt"].is_string() {
            // The approval stands — a replayed approve answers it.
            tx.commit().await?;
            return self.solana_exception_deposit(deposit_id).await;
        }
        let address_screening = screened_address.map(|address| {
            json!({
                "address": address,
                "verdict": "clear",
                "at": time::OffsetDateTime::now_utc()
                    .format(&time::format_description::well_known::Rfc3339)
                    .unwrap_or_default(),
            })
        });
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET meta = meta || jsonb_build_object('refund', \
                     COALESCE(meta->'refund', '{}'::jsonb) || \
                         jsonb_build_object( \
                             'approvedBy', $2::text, \
                             'approvedAt', now()::text, \
                             'addressScreening', $3::jsonb)), \
                 updated_at = now() \
             WHERE deposit_id = $1 AND status = 'refund_pending'",
        )
        .bind(deposit_id)
        .bind(approved_by)
        .bind(&address_screening)
        .execute(tx.connection())
        .await?;
        tx.commit().await?;
        self.solana_exception_deposit(deposit_id).await
    }

    /// Clears a `flagged` deposit after the operator's manual review and
    /// credits it (issue #1184): the review-then-credit path the screening
    /// hold exists for. This is *manual review*, never a bypass — the flag
    /// parked a transfer that already honored the intent's locked terms
    /// (the `Honoring` verdict is what reached the screen), so the clear
    /// books the verified payment the flag recorded, under the SAME
    /// `solana:<signature>` idempotency key and the SAME `FOR UPDATE` row
    /// discipline the ordinary credit path takes:
    ///
    /// - `flagged` only — every other status is a `Conflict`; an unknown
    ///   deposit a `NotFound`. Nothing auto-clears: only this call moves a
    ///   flagged row forward.
    /// - The ledger credit runs under `solana:<signature>` — the paying
    ///   transaction's own idempotency anchor — so a replayed clear answers
    ///   the standing receipt, never a second credit, and the recorded
    ///   `delivered > expected` still lands the row `overpaid` exactly as a
    ///   same-day credit would have.
    /// - `meta.screening.clearedBy`/`clearedAt`/`clearReason` attribute the
    ///   decision; the flag's own `verdict`/`source`/`reason` stay for the
    ///   audit trail.
    ///
    /// The wallet is resolved off the deposit's organization — the same
    /// `tenant_id` join the poll runs — so the operator needs no org
    /// credential to clear a held row.
    pub async fn solana_screening_clear(
        &self,
        tenants: &crate::Tenants,
        deposit_id: Uuid,
        cleared_by: &str,
        reason: &str,
        on: time::Date,
    ) -> Result<SolanaExceptionDeposit, WalletError> {
        if reason.trim().is_empty() {
            return Err(WalletError::InvalidInput(
                "a screening clear needs the review's reason".into(),
            ));
        }
        // Resolve the deposit's organization first — unlocked: the locked
        // transaction below re-reads everything it acts on.
        let org = sqlx::query(
            "SELECT o.tenant_id, d.organization_id \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.deposit_id = $1 AND d.rail = $2",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .fetch_optional(self.pool())
        .await?;
        let Some(org) = org else {
            return Err(WalletError::NotFound("the deposit is not known".into()));
        };
        let tenant_id: String = org.try_get("tenant_id")?;
        let organization_id: Uuid = org.try_get("organization_id")?;
        let wallet = tenants.get(&tenant_id).await?;
        let mut tx = wallet.begin_financial().await?;
        wallet.lock_append_in(&mut tx).await?;
        let row = sqlx::query(
            "SELECT status, amount_minor, payment_ref, facilitator_tx_hash, meta \
             FROM oxsum.deposits \
             WHERE deposit_id = $1 AND rail = $2 FOR UPDATE",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .fetch_optional(tx.connection())
        .await?;
        let Some(row) = row else {
            return Err(WalletError::NotFound("the deposit is not known".into()));
        };
        let current: String = row.try_get("status")?;
        let meta: serde_json::Value = row.try_get("meta")?;
        if current != status::FLAGGED {
            // A replayed clear answers the standing credited row — the
            // `solana:<signature>` entry already booked under this deposit's
            // own clear, so the second call is a replay, never a refusal.
            // Any other status genuinely has no hold to clear.
            if meta["screening"]["cleared"].as_bool() == Some(true) {
                tx.commit().await?;
                return self.solana_exception_deposit(deposit_id).await;
            }
            return Err(WalletError::Conflict(format!(
                "a {current} deposit has no screening hold to clear"
            )));
        }
        let amount_minor: i64 = row.try_get("amount_minor")?;
        let payment_ref: String = row.try_get("payment_ref")?;
        let signature: Option<String> = row.try_get("facilitator_tx_hash")?;
        let Some(signature) = signature.filter(|s| !s.is_empty()) else {
            // A flagged row without its paying transaction cannot credit —
            // there is no idempotency anchor to book under. The queue's
            // refund path is how that row unwinds instead.
            return Err(WalletError::Conflict(
                "the flagged deposit recorded no paying signature to credit under".into(),
            ));
        };
        // The credit replays under the signature-derived key: a retried or
        // raced clear answers the standing receipt (`is_new: false`), never
        // a second credit — the same anchor the ordinary credit path books.
        let credit_key = format!("solana:{signature}");
        let receipt = wallet
            .top_up_in(&mut tx, &credit_key, amount_minor, on)
            .await?;
        // `delivered`/`expected` were recorded by the flag under the locked
        // asset's base units; an over-delivery books the opened amount and
        // lands `overpaid`, exactly like the same-day credit would have. A
        // pre-#1184 flagged row carries neither figure — flag only ever
        // parked an `Honoring` verdict, so it credits the opened amount.
        let delivered = meta["delivered"].as_i64();
        let expected = meta["expected"].as_i64();
        let overpaid = match (delivered, expected) {
            (Some(d), Some(e)) => d > e,
            _ => false,
        };
        let landing = if overpaid {
            status::OVERPAID
        } else {
            "credited"
        };
        let cleared_at = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default();
        let flipped = sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = $4, entry_id = $1, \
                 meta = meta || jsonb_build_object( \
                     'screening', COALESCE(meta->'screening', '{}'::jsonb) || \
                         jsonb_build_object( \
                             'clearedBy', $5::text, \
                             'clearedAt', $6::text, \
                             'clearReason', $8::text, \
                             'cleared', true), \
                     'signature', $2::text, \
                     'overpaid', $7::boolean), \
                 updated_at = now() \
             WHERE deposit_id = $3 AND status = 'flagged'",
        )
        .bind(*receipt.entry_id.as_uuid())
        .bind(&signature)
        .bind(deposit_id)
        .bind(landing)
        .bind(cleared_by)
        .bind(&cleared_at)
        .bind(overpaid)
        .bind(reason.trim())
        .execute(tx.connection())
        .await?
        .rows_affected();
        if flipped > 0 {
            Self::enqueue_event(
                &mut tx,
                organization_id,
                DEPOSIT_CREDITED,
                json!({
                    "rail": RAIL_SOLANA,
                    "paymentRef": payment_ref,
                    "amountMinor": amount_minor,
                    "signature": signature,
                    "entryId": receipt.entry_id.as_uuid(),
                    "screeningClear": true,
                }),
            )
            .await?;
            if let Ok(available) = wallet.available_in(tx.connection()).await {
                Self::clear_balance_low(&mut tx, organization_id, available).await?;
            }
        }
        tx.commit().await?;
        self.solana_exception_deposit(deposit_id).await
    }

    /// Closes an approved refund with the payout's on-chain signature
    /// (issue #1142): the multisig has already paid — the server holds no
    /// spend key and never will — so this records `meta.refundSignature` and
    /// lands the row `refunded`, terminal — but only once the submitted
    /// signature *proves* the payout on-chain (issue #1175). The verifier
    /// reads `getTransaction` at the rail's own commitment and the row's
    /// frozen terms judge it: the transaction must have succeeded and
    /// delivered at least `meta.refund.amount` of `meta.refund.mint`'s asset
    /// (lamports for a native SOL intent) to the frozen `meta.refundAddress`.
    /// A plausible-looking signature that names no such transaction — or one
    /// that paid the wrong address, the wrong mint, or under the frozen
    /// amount — is a `Conflict` and the row stays `refund_pending`: recording
    /// a payout that never happened is the failure this check exists for.
    /// A replayed complete with the recorded signature answers the standing
    /// row without re-walking the chain; a different signature on a
    /// `refunded` row is a `Conflict`, as is completing before approval.
    ///
    /// No ledger entry posts: for an `underpaid`/`late`/`flagged` deposit the
    /// customer's money never credited — the refund returns it on-chain in
    /// the asset the intent locked (`meta.asset` + the recorded `delivered`
    /// figure); for an `overpaid` one `entry_id` still proves the opened
    /// credit while only the `delivered − expected` surplus goes back.
    pub async fn solana_complete_refund(
        &self,
        deposit_id: Uuid,
        signature: &str,
        verifier: &SolanaRailVerifier,
    ) -> Result<SolanaExceptionDeposit, WalletError> {
        if solana_signature(signature).is_none() {
            return Err(WalletError::InvalidInput(
                "the payout signature is not a base58 Solana signature".into(),
            ));
        }
        // Read the row's state before any chain round-trip — the refund's own
        // bookkeeping decides whether a chain check is owed at all: a replay
        // answers from the record, and every order refusal lands without an
        // RPC. The verify itself runs outside the row lock, the same footing
        // `credit_solana_deposit`'s chain reads take — a `FOR UPDATE` held
        // across `getTransaction` would serialize the queue on RPC latency.
        let row = sqlx::query(
            "SELECT status, meta FROM oxsum.deposits \
             WHERE deposit_id = $1 AND rail = $2",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .fetch_optional(self.pool())
        .await?;
        let Some(row) = row else {
            return Err(WalletError::NotFound("the deposit is not known".into()));
        };
        let current: String = row.try_get("status")?;
        let meta: serde_json::Value = row.try_get("meta")?;
        if current == status::REFUNDED {
            // The refund closed — a replayed complete with the standing
            // signature answers it; a different one contradicts the record.
            return if meta["refundSignature"].as_str() == Some(signature.trim()) {
                self.solana_exception_deposit(deposit_id).await
            } else {
                Err(WalletError::Conflict(
                    "the refund already closed under a different payout signature".into(),
                ))
            };
        }
        if current != status::REFUND_PENDING {
            return Err(WalletError::Conflict(format!(
                "a {current} deposit has no refund to complete"
            )));
        }
        if !meta["refund"]["approvedAt"].is_string() {
            return Err(WalletError::Conflict(
                "the refund has not been approved".into(),
            ));
        }
        // The terms the payout must honor: the frozen refund address — set
        // before approval and locked by it — the frozen amount (a refund
        // opened before the amount froze derives the same figure from the
        // recorded `delivered`/`expected`), and the intent's locked mint.
        let refund_address = meta["refundAddress"]
            .as_str()
            .ok_or_else(|| WalletError::Conflict("the refund names no payout address".into()))?;
        let amount = meta["refund"]["amount"]
            .as_i64()
            .or_else(|| refund_amount_for(&meta))
            .filter(|amount| *amount > 0)
            .ok_or_else(|| {
                WalletError::Conflict(
                    "the deposit records no refundable amount to verify a payout against".into(),
                )
            })?;
        let mint = meta["refund"]["mint"]
            .as_str()
            .or_else(|| meta["splToken"].as_str())
            .map(str::to_owned);
        // The vault the payout must leave from — the intent's `payTo`, locked
        // into `meta` at open (the row's own `pay_to` column carries it too).
        // The proof demands it among the transaction's debited funding parties
        // so a third-party payout the customer received direct cannot close a
        // refund the vault never funded (issue #1175).
        let source = meta["payTo"]
            .as_str()
            .or_else(|| meta["pay_to"].as_str())
            .unwrap_or("")
            .to_owned();
        // The on-chain proof: the named transaction exists, succeeded, moved
        // the locked asset to the customer's address, and left the vault.
        // `None` covers every non-proof — nonexistent, failed, wrong
        // recipient, wrong mint, foreign source — and a short delivery is a
        // refusal on the figure, all the same `Conflict`: the row stays
        // `refund_pending` and the operator re-submits once the real payout
        // exists on-chain.
        let paid = verifier
            .validate_payout(
                signature.trim(),
                &ExpectedPayout {
                    recipient: refund_address.to_owned(),
                    spl_token_mint: mint,
                    source,
                },
            )
            .await
            .filter(|payout| payout.delivered >= amount);
        if paid.is_none() {
            return Err(WalletError::Conflict(
                "the payout signature does not verify: no succeeded transaction \
                 delivered the frozen refund amount to the refund address in the \
                 locked asset"
                    .into(),
            ));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        // Re-claim the row: a raced lifecycle write between the read and the
        // verify must not close on stale terms — the refund stays open and
        // the caller re-submits.
        let still_pending: bool = sqlx::query_scalar(
            "SELECT status = 'refund_pending' FROM oxsum.deposits \
             WHERE deposit_id = $1 FOR UPDATE",
        )
        .bind(deposit_id)
        .fetch_one(tx.connection())
        .await?;
        if !still_pending {
            return Err(WalletError::Conflict(
                "the refund is no longer pending — its state changed mid-verification".into(),
            ));
        }
        // One on-chain payout closes at most one refund: a signature another
        // deposit already recorded cannot settle this row too — the second
        // bill would read `refunded` while the single transaction only paid
        // out once (issue #1175). Checked inside the row lock so a raced
        // complete on another deposit serializes against this one.
        let signature_in_use: bool = sqlx::query_scalar(
            "SELECT EXISTS( \
                 SELECT 1 FROM oxsum.deposits \
                 WHERE rail = $2 AND deposit_id <> $1 \
                   AND meta->>'refundSignature' = $3 \
             )",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .bind(signature.trim())
        .fetch_one(tx.connection())
        .await?;
        if signature_in_use {
            return Err(WalletError::Conflict(
                "the payout signature already closed another refund".into(),
            ));
        }
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = 'refunded', \
                 meta = meta || jsonb_build_object( \
                     'refundSignature', $2::text, \
                     'refund', COALESCE(meta->'refund', '{}'::jsonb) || \
                         jsonb_build_object('completedAt', now()::text)), \
                 updated_at = now() \
             WHERE deposit_id = $1 AND status = 'refund_pending'",
        )
        .bind(deposit_id)
        .bind(signature.trim())
        .execute(tx.connection())
        .await
        .map_err(|e| {
            // A unique violation on deposits_solana_refund_signature means a
            // concurrent complete on a *different* deposit row claimed this
            // signature first — the EXISTS probe above can race when the two
            // completes hold different row locks, so the index is the last
            // word. Same refusal the probe raises (issue #1209).
            if let sqlx::Error::Database(ref db) = e
                && db.code().as_deref() == Some("23505")
            {
                return WalletError::Conflict(
                    "the payout signature already closed another refund".into(),
                );
            }
            WalletError::from(e)
        })?;
        tx.commit().await?;
        self.solana_exception_deposit(deposit_id).await
    }

    /// One exception-queue row by deposit id — the shape the admin surface
    /// and the refund lifecycle answer. `None` when the deposit does not
    /// exist (whatever its status).
    pub async fn solana_exception_deposit(
        &self,
        deposit_id: Uuid,
    ) -> Result<SolanaExceptionDeposit, WalletError> {
        let row = sqlx::query(
            "SELECT d.deposit_id, d.organization_id, o.name AS organization, \
                    d.status, d.payment_ref, d.amount_minor, d.received_minor, \
                    d.entry_id, d.facilitator_tx_hash, d.meta, \
                    d.created_at, d.updated_at \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.rail = $1 AND d.deposit_id = $2",
        )
        .bind(RAIL_SOLANA)
        .bind(deposit_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(|row| exception_from_row(&row))
            .transpose()?
            .ok_or_else(|| WalletError::NotFound("the deposit is not known".into()))
    }

    /// The periodic pass: walks up to 256 `pending` solana deposits, oldest
    /// first, runs `credit_solana_deposit` — whose verdict marks
    /// `underpaid`/`late`/`overpaid` exceptions instead of silently refusing
    /// (issue #1142) — and expires the intents this pass verified unpaid past
    /// their `expiresAt`. Unleadered — each row serializes on its own lock
    /// and the `solana:<signature>` credit key makes a raced pass a replay,
    /// never a double credit.
    ///
    /// The sweep expires *only the rows this pass verified `Unpaid`*, keyed
    /// per row — never a `pending` row it did not verify (issue #1174). Two
    /// unverified-pending shapes exist: the intents a `LIMIT 256` work list
    /// left behind, and the rows a second unleadered instance is mid-verify
    /// on — the old blanket `UPDATE ... expiresAt <= now()` expired both,
    /// burying a payment that had already landed on-chain. Even a wrongly
    /// expired row is not lost: `credit_solana_deposit` re-verifies `expired`
    /// rows and rescues an on-time payment through the ordinary walk, so the
    /// invariant "a payment on-chain before `expiresAt` still credits" holds
    /// whichever side of a race the row lands on.
    ///
    /// Returns `(checked, credited, expired, queued)` counts for the job's
    /// log line — `queued` is the deposits this pass moved onto the exception
    /// queue. The `tenants` map resolves each deposit's organization to its
    /// wallet — the same pattern `recover_x402_credits` uses.
    pub async fn poll_solana_deposits(
        &self,
        verifier: &SolanaRailVerifier,
        tenants: &crate::Tenants,
        on: time::Date,
    ) -> Result<(u64, u64, u64, u64), WalletError> {
        // Fetch the work list first: pending intents, oldest first so a
        // backlog drains in order — every one a candidate, including those
        // past their meta.expiresAt, because the expiry verdict belongs to
        // the paying transaction's blockTime inside credit_solana_deposit.
        // The list is deliberately unlocked: the verify's chain RPCs must
        // never run under row locks (issue #1128), and holding a claim across
        // the whole walk would also deadlock — the credit path re-locks each
        // row on a *different* pooled connection. Multi-instance safety comes
        // from the keyed sweep below plus the `expired`-rescue in
        // credit_solana_deposit, not from exclusion (issue #1174).
        let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT d.deposit_id, d.organization_id \
             FROM oxsum.deposits d \
             WHERE d.rail = $1 AND d.status = 'pending' \
             ORDER BY d.created_at \
             LIMIT 256",
        )
        .bind(RAIL_SOLANA)
        .fetch_all(self.pool())
        .await?;

        let mut credited: u64 = 0;
        let mut queued: u64 = 0;
        // Rows this pass *proved* unpaid — the only ones its expiry sweep may
        // touch (issue #1174). `Deferred` and every Err never land here: a
        // lookup failure, a screening non-answer, an unconfirmable candidate
        // or a settle refusal all defer the row to the next pass, never to
        // the sweep.
        let mut unpaid: Vec<Uuid> = Vec::new();
        // This pass's verify start timestamp — the clock the expiry grace is
        // judged against (issue #1174): a payment that landed just before
        // `expiresAt` may not be finalized-visible yet, so an Unpaid verdict
        // only expires once the verify began at/after `expiresAt + GRACE`.
        let verify_started = time::OffsetDateTime::now_utc();
        for (deposit_id, organization_id) in &rows {
            // Resolve the organization to its wallet — same lookup the route
            // layer runs per request.
            let tenant_id: String = sqlx::query_scalar(
                "SELECT tenant_id FROM oxsum.organizations WHERE organization_id = $1",
            )
            .bind(organization_id)
            .fetch_one(self.pool())
            .await?;
            let wallet = tenants.get(&tenant_id).await?;
            match self
                .credit_solana_deposit(&wallet, *deposit_id, verifier, on)
                .await
            {
                Ok(SolanaCredit::Credited(_)) => credited += 1,
                Ok(SolanaCredit::Underpaid | SolanaCredit::Late | SolanaCredit::Flagged) => {
                    queued += 1;
                }
                Ok(SolanaCredit::Settled) => {}
                // The chain provably has no honoring transfer — the only
                // outcome the sweep may act on.
                Ok(SolanaCredit::Unpaid) => unpaid.push(*deposit_id),
                // Could not reach a verdict — defer to the next pass, never
                // the sweep.
                Ok(SolanaCredit::Deferred) => {}
                // A hard refusal raced the row into another state or is a
                // programming error — log and skip; an unverified row is
                // never expired.
                Err(error) => {
                    tracing::warn!(
                        deposit_id = %deposit_id,
                        error = %error,
                        "the solana deposit credit failed; the row stays pending"
                    );
                }
            }
        }
        // Expire only the intents this pass itself verified unpaid, keyed per
        // row — never a `pending` row it did not walk (issue #1174). The
        // grace guard covers finality lag: a payment that landed just before
        // `expiresAt` may not be finalized-visible yet when the verify runs,
        // so an Unpaid verdict only expires the row when the pass's verify
        // itself began at/after `expiresAt + SOLANA_EXPIRY_GRACE_SECS`.
        let expire_after = verify_started - time::Duration::seconds(SOLANA_EXPIRY_GRACE_SECS);
        let expired_count = if unpaid.is_empty() {
            0
        } else {
            sqlx::query(
                "UPDATE oxsum.deposits \
                 SET status = 'expired', updated_at = now(), \
                     meta = meta || jsonb_build_object('expiredAt', now()) \
                 WHERE rail = $1 AND status = 'pending' AND deposit_id = ANY($2) \
                   AND (meta->>'expiresAt')::timestamptz <= $3",
            )
            .bind(RAIL_SOLANA)
            .bind(&unpaid)
            .bind(expire_after)
            .execute(self.pool())
            .await?
            .rows_affected()
        };
        // Rescue pass (issues #1174, #1209): rows already `expired` whose
        // `expiresAt` fell within the last 24h get re-verified through the
        // same walk — an on-time payment credits, a late one marks `late`,
        // still-unpaid or deferred keeps `expired`. Bounded separately so the
        // rescue cannot starve the live work list. The window is on
        // `expiresAt`, not the row's write time: an intent can only rescue a
        // payment that landed before its own deadline, so anything older is
        // genuinely done.
        //
        // Fairness (issue #1209): every checked row records
        // `meta.rescueCheckedAt` and an attempt count, and the due filter
        // paces checks on a backoff — the first one only a minute after the
        // row was *written* `expired` (`meta.expiredAt`, falling back to
        // `expiresAt` for rows predating the stamp), a just-lapsed payment may
        // still be finalizing, then ~5m, 30m, 2h, 6h, then every 24h for the
        // window's remainder. The `NOT ... ANY($2)` guard keeps the rows this
        // pass itself just expired out of the same pass's rescue — expiring
        // and immediately re-verifying a row is a wasted look. Never-checked
        // rows sort first (`NULLS FIRST`), then the freshest deadline wins.
        let rescue_rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT d.deposit_id, d.organization_id \
             FROM oxsum.deposits d \
             WHERE d.rail = $1 AND d.status = 'expired' \
               AND (d.meta->>'expiresAt')::timestamptz >= now() - interval '24 hours' \
               AND NOT (d.deposit_id = ANY($2)) \
               AND ( \
                   (d.meta->>'rescueCheckedAt' IS NULL \
                    AND COALESCE((d.meta->>'expiredAt')::timestamptz, \
                                 (d.meta->>'expiresAt')::timestamptz) \
                        <= now() - interval '1 minute') \
                   OR (d.meta->>'rescueCheckedAt')::timestamptz <= now() - ( \
                       CASE COALESCE((d.meta->>'rescueAttempts')::int, 0) \
                           WHEN 1 THEN interval '5 minutes' \
                           WHEN 2 THEN interval '30 minutes' \
                           WHEN 3 THEN interval '2 hours' \
                           WHEN 4 THEN interval '6 hours' \
                           ELSE interval '24 hours' \
                       END \
                   ) \
               ) \
             ORDER BY (d.meta->>'rescueCheckedAt')::timestamptz NULLS FIRST, \
                      (d.meta->>'expiresAt')::timestamptz DESC \
             LIMIT 64",
        )
        .bind(RAIL_SOLANA)
        .bind(&unpaid)
        .fetch_all(self.pool())
        .await?;
        let mut rescued: u64 = 0;
        for (deposit_id, organization_id) in &rescue_rows {
            let tenant_id: String = sqlx::query_scalar(
                "SELECT tenant_id FROM oxsum.organizations WHERE organization_id = $1",
            )
            .bind(organization_id)
            .fetch_one(self.pool())
            .await?;
            let wallet = tenants.get(&tenant_id).await?;
            match self
                .credit_solana_deposit(&wallet, *deposit_id, verifier, on)
                .await
            {
                Ok(SolanaCredit::Credited(_)) => {
                    credited += 1;
                    rescued += 1;
                }
                Ok(SolanaCredit::Underpaid | SolanaCredit::Late | SolanaCredit::Flagged) => {
                    queued += 1;
                }
                // Still-unpaid stays expired; deferred/settled leave the row
                // where the verdict left it.
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(
                        deposit_id = %deposit_id,
                        error = %error,
                        "the solana expired-deposit rescue failed; the row stays expired"
                    );
                }
            }
            // Stamp the check regardless of outcome — the attempt consumed
            // the row's slot, so the backoff paces its next turn. A failed
            // stamp only means the row may re-check early, never that a
            // payment is lost.
            sqlx::query(
                "UPDATE oxsum.deposits \
                 SET meta = meta || jsonb_build_object( \
                         'rescueCheckedAt', now()::text, \
                         'rescueAttempts', COALESCE((meta->>'rescueAttempts')::int, 0) + 1), \
                     updated_at = now() \
                 WHERE deposit_id = $1 AND status = 'expired'",
            )
            .bind(deposit_id)
            .execute(self.pool())
            .await?;
        }
        if rescue_rows.len() as u64 > 0 || rescued > 0 {
            tracing::info!(
                checked = rescue_rows.len() as u64,
                rescued,
                "the solana expired-deposit rescue pass ran"
            );
        }
        // `checked` counts the live work list only — the rescue's own figures
        // ride the log line above, not the tuple (issue #1209).
        Ok((rows.len() as u64, credited, expired_count, queued))
    }
}

#[cfg(test)]
mod tests {
    // The tests may unwrap: a panic here is a failing test, which is what a
    // test is for.
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    /// The whitelist every lookup test resolves: SOL (the volatile native
    /// asset, `sol`) plus a 6-decimal USDC mint — the two assets issue #1140
    /// ships.
    fn terms() -> SolanaTerms {
        SolanaTerms::new(
            "payToAddr".to_owned(),
            vec![
                AssetTerms {
                    key: "sol".to_owned(),
                    spl_token_mint: None,
                    asset_decimals: 9,
                    rate_micro: 200_000_000,
                },
                AssetTerms {
                    key: "usdc".to_owned(),
                    spl_token_mint: Some("usdcMint".to_owned()),
                    asset_decimals: 6,
                    rate_micro: USD_PEGGED_RATE_MICRO,
                },
            ],
            "usdc".to_owned(),
            600,
            1,
            i64::MAX,
            0,
        )
    }

    /// The conversion is mint-aware: `rate_micro` minor-credits buy one whole
    /// asset, and the mint's decimals — not a hardcoded 1e9 — set the base
    /// units a whole asset divides into. SOL (9) and USDC (6) price the same
    /// credit figure into very different base units.
    #[test]
    fn credits_to_asset_units_honors_the_mint_decimals() {
        // 1000 minor-credits at 200_000_000 minor/whole unit.
        // SOL (9 decimals): 1000 * 1e9 / 200e6 = 5_000 lamports.
        assert_eq!(credits_to_asset_units(1000, 200_000_000, 9), 5_000);
        // USDC (6 decimals): 1000 * 1e6 / 200e6 = 5 base units. A fixed-1e9
        // scale would have priced this 1000× too high — the bug this fixes.
        assert_eq!(credits_to_asset_units(1000, 200_000_000, 6), 5);
    }

    #[test]
    fn credits_to_asset_units_rounds_up_for_the_seller() {
        // A fraction of a base unit charges the next whole unit up.
        assert_eq!(credits_to_asset_units(1, 200_000_000, 9), 5);
        assert_eq!(credits_to_asset_units(1, 200_000_000, 6), 1);
    }

    #[test]
    fn asset_units_to_credits_is_the_inverse() {
        assert_eq!(asset_units_to_credits(5_000, 200_000_000, 9), 1000);
        assert_eq!(asset_units_to_credits(5, 200_000_000, 6), 1000);
        // The remainder drops toward zero (seller's side of the rail).
        assert_eq!(asset_units_to_credits(4_999, 200_000_000, 9), 999);
    }

    /// The USDC peg: one whole USDC buys exactly one credit, so its rate is
    /// the fixed `USD_PEGGED_RATE_MICRO` whatever `RATE_MICRO` says — the
    /// parity the whitelist locks for a stablecoin (issue #1140).
    #[test]
    fn a_usd_pegged_asset_prices_at_parity() {
        let usdc = terms().terms_for_asset(Some("usdc")).unwrap();
        assert!(usdc.usd_pegged());
        assert_eq!(usdc.rate_micro, USD_PEGGED_RATE_MICRO);
        // 1_000_000 minor-credits (1 credit) needs 1_000_000 base units
        // (1 USDC) — dollar for dollar.
        assert_eq!(
            credits_to_asset_units(1_000_000, usdc.rate_micro, usdc.asset_decimals),
            1_000_000
        );
        // SOL is the volatile side: not pegged, configured rate.
        let sol = terms().terms_for_asset(Some("sol")).unwrap();
        assert!(!sol.usd_pegged());
        assert_eq!(sol.rate_micro, 200_000_000);
    }

    /// The whitelist lookup: `None` resolves the deployment's declared
    /// default (here `usdc`), a known key resolves its entry, an unknown key
    /// is `None` so the route refuses it rather than repricing silently.
    #[test]
    fn terms_for_asset_resolves_named_default_and_refuses_unknown() {
        let terms = terms();
        assert_eq!(terms.terms_for_asset(None).unwrap().key, "usdc");
        assert_eq!(terms.terms_for_asset(Some("sol")).unwrap().key, "sol");
        assert!(
            terms.terms_for_asset(Some("doge")).is_none(),
            "a key off the whitelist is a refusal, not a default"
        );
        // The flat fields mirror the default asset — a pre-whitelist intent
        // verifies against them.
        assert_eq!(terms.spl_token_mint.as_deref(), Some("usdcMint"));
        assert_eq!(terms.asset_decimals, 6);
        assert_eq!(terms.rate_micro, USD_PEGGED_RATE_MICRO);
    }

    /// The deployment default (issue #1185): an unset/non-positive
    /// `intent_ttl_secs` resolves the 15-minute window the decision recorded;
    /// a positive figure is the deployment's own and stands.
    #[test]
    fn the_intent_ttl_defaults_to_fifteen_minutes() {
        let unset = SolanaTerms::new(
            "payTo".to_owned(),
            vec![AssetTerms {
                key: "sol".to_owned(),
                spl_token_mint: None,
                asset_decimals: 9,
                rate_micro: 200_000_000,
            }],
            "sol".to_owned(),
            0,
            1,
            i64::MAX,
            0,
        );
        assert_eq!(unset.ttl(), 900);
        assert_eq!(
            terms().ttl(),
            600,
            "an explicit TTL is the deployment's own"
        );
    }

    /// `mint_accepted`: native SOL always stands; a whitelisted mint stands;
    /// a mint no asset carries is refused — the defensive check that keeps a
    /// stored `meta.splToken` from settling a mint the deployment never
    /// accepted (issue #1140).
    #[test]
    fn mint_accepted_covers_only_the_whitelist() {
        let terms = terms();
        assert!(terms.mint_accepted(None));
        assert!(terms.mint_accepted(Some("usdcMint")));
        assert!(!terms.mint_accepted(Some("someRandomMint")));
    }

    /// An empty default resolves the whitelist's first entry; a default that
    /// is not on the whitelist is a build-time panic — the config refuses it
    /// before this ever runs.
    #[test]
    fn an_empty_default_resolves_the_first_asset() {
        let terms = SolanaTerms::new(
            "payTo".to_owned(),
            vec![AssetTerms {
                key: "sol".to_owned(),
                spl_token_mint: None,
                asset_decimals: 9,
                rate_micro: 200_000_000,
            }],
            String::new(),
            600,
            1,
            i64::MAX,
            0,
        );
        assert_eq!(terms.default_asset, "sol");
        assert_eq!(terms.terms_for_asset(None).unwrap().key, "sol");
    }

    #[test]
    #[should_panic(expected = "OXSUM_SOLANA_DEFAULT_ASSET")]
    fn a_default_off_the_whitelist_is_a_build_error() {
        let _ = SolanaTerms::new(
            "payTo".to_owned(),
            vec![AssetTerms {
                key: "sol".to_owned(),
                spl_token_mint: None,
                asset_decimals: 9,
                rate_micro: 1,
            }],
            "doge".to_owned(),
            600,
            1,
            i64::MAX,
            0,
        );
    }

    /// The locked-meta fallback: an intent carrying `asset` locks that
    /// asset's figures; one that predates the whitelist (no `asset`, only the
    /// flat `splToken`/`assetDecimals`/`rateMicro` fields) falls back to the
    /// deployment's default asset — exactly what those legacy fields held.
    #[test]
    fn locked_asset_terms_reads_the_intents_meta() {
        let terms = terms();
        let verifier = SolanaRailVerifier::new(std::sync::Arc::new(NoChain), terms.clone());
        // A whitelist-era intent: `asset` names the entry, and a meta that
        // omits the figures falls back to the whitelist's, not the caller's.
        let usdc = verifier.locked_asset_terms(&json!({"asset": "usdc"}));
        assert_eq!(usdc.key, "usdc");
        assert_eq!(usdc.spl_token_mint.as_deref(), Some("usdcMint"));
        assert_eq!(usdc.asset_decimals, 6);
        assert_eq!(usdc.rate_micro, USD_PEGGED_RATE_MICRO);
        // The same intent with explicit figures locks them — the promise the
        // open recorded stands over the live whitelist.
        let locked = verifier.locked_asset_terms(&json!({
            "asset": "usdc",
            "splToken": "usdcMint",
            "assetDecimals": 6,
            "rateMicro": 900_000
        }));
        assert_eq!(locked.rate_micro, 900_000);
        // A pre-whitelist intent: no `asset`, flat fields — the deployment's
        // own flat terms (the default asset) fill what the meta omits.
        let legacy = verifier.locked_asset_terms(&json!({
            "splToken": "legacyMint",
            "assetDecimals": 8,
            "rateMicro": 123
        }));
        assert_eq!(legacy.spl_token_mint.as_deref(), Some("legacyMint"));
        assert_eq!(legacy.asset_decimals, 8);
        assert_eq!(legacy.rate_micro, 123);
        // No fields at all: the default asset's terms, untouched.
        let bare = verifier.locked_asset_terms(&json!({}));
        assert_eq!(bare.key, terms.default_asset);
    }

    /// The boot's mint audit: a mint owned by Token-2022 is refused —
    /// extensions the rail does not model must never price a deposit — and a
    /// classic SPL mint's on-chain decimals replace the config placeholder
    /// (issue #1140).
    #[derive(Debug)]
    struct MintAudit {
        owner: Option<String>,
        decimals: Option<u32>,
        /// The `getGenesisHash` the stub answers; `None` = the probe could
        /// not answer (the warn-and-serve arm of `confirm_cluster`).
        genesis: Option<String>,
    }

    impl ChainLookup for MintAudit {
        fn find_reference<'a>(
            &'a self,
            _reference: &'a str,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<Vec<String>, LookupError>> + Send + 'a>,
        > {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn validate_transfer<'a>(
            &'a self,
            _signature: &'a str,
            _expected: &'a ExpectedTransfer,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<Option<ValidatedTransfer>, LookupError>>
                    + Send
                    + 'a,
            >,
        > {
            Box::pin(async { Ok(None) })
        }
        fn mint_decimals<'a>(
            &'a self,
            _mint: &'a str,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<u32>> + Send + 'a>> {
            let decimals = self.decimals;
            Box::pin(async move { decimals })
        }
        fn mint_owner<'a>(
            &'a self,
            _mint: &'a str,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + 'a>>
        {
            let owner = self.owner.clone();
            Box::pin(async move { owner })
        }
        fn genesis_hash<'a>(
            &'a self,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + 'a>>
        {
            let genesis = self.genesis.clone();
            Box::pin(async move { genesis })
        }
    }

    /// The Token-2022 program id is the audit's named refusal; the classic
    /// SPL Token program id is the positive allowlist (issue #1182).
    #[test]
    fn the_token_program_ids_are_pinned() {
        assert_eq!(
            TOKEN_2022_PROGRAM_ID, "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb",
            "the pinned Token-2022 program id"
        );
        assert_eq!(
            SPL_TOKEN_PROGRAM_ID, "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA",
            "the pinned classic SPL Token program id"
        );
    }

    #[tokio::test]
    async fn verify_mints_refuses_a_token_2022_mint() {
        let terms = terms();
        let mut verifier = SolanaRailVerifier::new(
            std::sync::Arc::new(MintAudit {
                owner: Some(TOKEN_2022_PROGRAM_ID.to_owned()),
                decimals: Some(6),
                genesis: None,
            }),
            terms,
        );
        let err = verifier.verify_mints().await.unwrap_err();
        assert!(err.contains("Token-2022"), "{err}");
        assert!(err.contains("usdc"), "{err}");
    }

    /// Issue #1182: the owner check is an allowlist, not a Token-2022
    /// denylist — a mint owned by the System program (or any other program)
    /// is refused too, with the actual owner named so an operator sees what
    /// the account really is.
    #[tokio::test]
    async fn verify_mints_refuses_any_owner_but_classic_spl() {
        for owner in [
            // The System program — a wallet or nonce account pasted as a mint.
            "11111111111111111111111111111111",
            // Any other program — a token-lookalike the rail never modelled.
            "MetaKeeptheChange9dQjGcdj5zqV9MWNJeBJd7Uf3v4z4p3",
        ] {
            let mut verifier = SolanaRailVerifier::new(
                std::sync::Arc::new(MintAudit {
                    owner: Some(owner.to_owned()),
                    decimals: Some(6),
                    genesis: None,
                }),
                terms(),
            );
            let err = verifier.verify_mints().await.unwrap_err();
            assert!(
                err.contains(owner),
                "the refusal names the actual owner {owner}: {err}"
            );
            assert!(
                err.contains(SPL_TOKEN_PROGRAM_ID),
                "the refusal names the required owner: {err}"
            );
            assert!(
                !err.contains("Token-2022"),
                "a non-Token-2022 owner is not mislabelled: {err}"
            );
        }
    }

    #[tokio::test]
    async fn verify_mints_fills_the_onchain_decimals() {
        // The config placeholder (0, or the legacy declared figure) is
        // replaced by the mint's own decimals; the flat fields follow the
        // default asset.
        let mut t = terms();
        t.assets[1].asset_decimals = 0; // the whitelist placeholder
        let mut verifier = SolanaRailVerifier::new(
            std::sync::Arc::new(MintAudit {
                owner: Some("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA".to_owned()),
                decimals: Some(6),
                genesis: None,
            }),
            t,
        );
        verifier.verify_mints().await.unwrap();
        assert_eq!(verifier.terms().assets[1].asset_decimals, 6);
        assert_eq!(verifier.terms().asset_decimals, 6, "default asset mirrors");
    }

    #[tokio::test]
    async fn verify_mints_refuses_an_unreadable_mint() {
        let mut verifier = SolanaRailVerifier::new(
            std::sync::Arc::new(MintAudit {
                owner: None,
                decimals: None,
                genesis: None,
            }),
            terms(),
        );
        let err = verifier.verify_mints().await.unwrap_err();
        assert!(err.contains("usdc"), "{err}");
    }

    /// Issue #1203: `verify_mints` first confirms the resolved cluster
    /// against the chain's own `getGenesisHash`. A hash that disagrees with
    /// `terms.cluster` refuses the boot with both names — the URL-implied
    /// cluster was only a hint, and a wallet sent to the wrong network is
    /// the silent-mainnet failure the pin exists to prevent.
    #[tokio::test]
    async fn verify_mints_refuses_a_genesis_mismatch() {
        let mut terms = terms();
        terms.cluster = SolanaCluster::Devnet;
        let mut verifier = SolanaRailVerifier::new(
            std::sync::Arc::new(MintAudit {
                owner: Some(SPL_TOKEN_PROGRAM_ID.to_owned()),
                decimals: Some(6),
                // The endpoint answers mainnet-beta's hash while the config
                // resolved devnet — a backend pointed at the wrong network.
                genesis: Some(
                    SolanaCluster::MainnetBeta
                        .genesis_hash()
                        .unwrap()
                        .to_owned(),
                ),
            }),
            terms,
        );
        let err = verifier.verify_mints().await.unwrap_err();
        assert!(err.contains("genesis hash"), "{err}");
        assert!(err.contains("devnet"), "{err}");
        // The answered (mainnet) hash is named alongside the resolved cluster.
        assert!(
            err.contains(SolanaCluster::MainnetBeta.genesis_hash().unwrap()),
            "{err}"
        );
    }

    /// The matching-hash arm: the endpoint answers the resolved cluster's
    /// own genesis and the audit proceeds to the mint reads. A local
    /// test-validator reports devnet's hash, so a devnet-shaped boot is
    /// confirmed, not refused.
    #[tokio::test]
    async fn verify_mints_confirms_a_matching_genesis() {
        let mut terms = terms();
        terms.cluster = SolanaCluster::Devnet;
        let mut verifier = SolanaRailVerifier::new(
            std::sync::Arc::new(MintAudit {
                owner: Some(SPL_TOKEN_PROGRAM_ID.to_owned()),
                decimals: Some(6),
                genesis: Some(SolanaCluster::Devnet.genesis_hash().unwrap().to_owned()),
            }),
            terms,
        );
        verifier.verify_mints().await.unwrap();
    }

    /// The unreachable-probe arm: a lookup that cannot answer `getGenesisHash`
    /// is not a mismatch — the boot warns and serves under the URL-implied
    /// cluster rather than refuse an otherwise-valid boot (and a stub that
    /// never implemented the read does not break the audit).
    #[tokio::test]
    async fn verify_mints_serves_when_the_genesis_probe_cannot_answer() {
        let mut terms = terms();
        terms.cluster = SolanaCluster::Devnet;
        let mut verifier = SolanaRailVerifier::new(
            std::sync::Arc::new(MintAudit {
                owner: Some(SPL_TOKEN_PROGRAM_ID.to_owned()),
                decimals: Some(6),
                genesis: None,
            }),
            terms,
        );
        verifier.verify_mints().await.unwrap();
    }

    /// The unclassifiable-hash arm: a local test-validator generates its own
    /// genesis (not devnet's canonical hash, not another public cluster's),
    /// so the boot warns and serves under the declared cluster rather than
    /// brick the dev loop the URL's localhost shape already implied.
    #[tokio::test]
    async fn verify_mints_serves_an_unclassifiable_genesis() {
        let mut terms = terms();
        terms.cluster = SolanaCluster::Devnet;
        let mut verifier = SolanaRailVerifier::new(
            std::sync::Arc::new(MintAudit {
                owner: Some(SPL_TOKEN_PROGRAM_ID.to_owned()),
                decimals: Some(6),
                // A local validator's own genesis — neither devnet's nor any
                // other public cluster's canonical hash.
                genesis: Some("LocalValidatorGenesisHash1111111111111111".to_owned()),
            }),
            terms,
        );
        verifier.verify_mints().await.unwrap();
    }

    /// The oracle stub `resolve_rate` tests sample — one scripted quote, or
    /// `None` for "the oracle cannot answer".
    #[derive(Debug)]
    struct StubOracle(Option<OracleQuote>);

    impl PriceOracle for StubOracle {
        fn latest<'a>(
            &'a self,
            _feed_id: &'a str,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<OracleQuote>> + Send + 'a>>
        {
            let quote = self.0;
            Box::pin(async move { quote })
        }
    }

    /// A fresh USD 204.93/SOL quote (expo -8): 204_930_000 minor-credits per
    /// whole SOL at 1 USD = 1 credit.
    fn fresh_quote() -> OracleQuote {
        OracleQuote {
            price: 20_493_000_000,
            conf: 15_300_000,
            expo: -8,
            publish_time: time::OffsetDateTime::now_utc().unix_timestamp(),
        }
    }

    /// The oracle pricing policy the `resolve_rate` tests carry.
    fn oracle_pricing() -> SolanaPricing {
        SolanaPricing::Oracle {
            feed_id: "feed.sol.usd".to_owned(),
            max_quote_age_secs: 60,
            max_conf_ratio: 0.01,
        }
    }

    /// Issue #1139: a USD-pegged asset answers its fixed parity without ever
    /// sampling the oracle — the policy could be `Oracle` and the call still
    /// never happens.
    #[tokio::test]
    async fn resolve_rate_prices_a_pegged_asset_statically() {
        let usdc = terms().terms_for_asset(Some("usdc")).unwrap();
        let verifier = SolanaRailVerifier::with_pricing(
            std::sync::Arc::new(NoChain),
            terms(),
            oracle_pricing(),
            Some(std::sync::Arc::new(StubOracle(Some(fresh_quote())))),
        );
        let locked = verifier.resolve_rate(&usdc).await.unwrap();
        assert_eq!(locked.rate_micro(), USD_PEGGED_RATE_MICRO);
        assert_eq!(locked.source(), "config");
        // `needs_oracle` is the per-asset gate the route reads.
        assert!(!usdc.needs_oracle());
        assert!(terms().terms_for_asset(Some("sol")).unwrap().needs_oracle());
    }

    /// Issue #1139: under `SolanaPricing::Static` a `sol` intent locks its
    /// `AssetTerms::rate_micro` verbatim — the devnet stand-in the oracle
    /// policy replaces.
    #[tokio::test]
    async fn resolve_rate_static_locks_the_configured_figure() {
        let sol = terms().terms_for_asset(Some("sol")).unwrap();
        let verifier = SolanaRailVerifier::new(std::sync::Arc::new(NoChain), terms());
        let locked = verifier.resolve_rate(&sol).await.unwrap();
        assert_eq!(locked.rate_micro(), 200_000_000);
        assert_eq!(locked.source(), "config");
    }

    /// Issue #1139: under `SolanaPricing::Oracle` a `sol` intent samples the
    /// oracle, converts the quote and carries it in `LockedRate::Oracle` for
    /// the meta to audit.
    #[tokio::test]
    async fn resolve_rate_oracle_converts_the_quote() {
        let sol = terms().terms_for_asset(Some("sol")).unwrap();
        let verifier = SolanaRailVerifier::with_pricing(
            std::sync::Arc::new(NoChain),
            terms(),
            oracle_pricing(),
            Some(std::sync::Arc::new(StubOracle(Some(fresh_quote())))),
        );
        let locked = verifier.resolve_rate(&sol).await.unwrap();
        assert_eq!(locked.rate_micro(), 204_930_000);
        assert_eq!(locked.source(), "pyth");
        match locked {
            LockedRate::Oracle { quote, .. } => assert_eq!(quote.price, 20_493_000_000),
            LockedRate::Static { .. } => panic!("an oracle-priced open carries the quote"),
        }
    }

    /// Issue #1139: the refusal is the point — a stale quote, a
    /// too-wide-confidence quote, an absent answer and an oracle the policy
    /// never bound all refuse `Err`, never fall back to a static figure.
    #[tokio::test]
    async fn resolve_rate_oracle_refuses_stale_wide_and_absent() {
        let sol = terms().terms_for_asset(Some("sol")).unwrap();
        let build = |quote| {
            SolanaRailVerifier::with_pricing(
                std::sync::Arc::new(NoChain),
                terms(),
                oracle_pricing(),
                Some(std::sync::Arc::new(StubOracle(quote))),
            )
        };
        // Stale: published 300 s ago, over the 60 s bound.
        let stale = OracleQuote {
            publish_time: fresh_quote().publish_time - 300,
            ..fresh_quote()
        };
        let err = build(Some(stale)).resolve_rate(&sol).await.unwrap_err();
        assert!(matches!(err, WalletError::Forbidden(_)), "{err:?}");
        // Wide: conf/price = 1.0, over the 0.01 bound.
        let wide = OracleQuote {
            conf: 20_493_000_000,
            ..fresh_quote()
        };
        let err = build(Some(wide)).resolve_rate(&sol).await.unwrap_err();
        assert!(matches!(err, WalletError::Forbidden(_)), "{err:?}");
        // The oracle answers nothing — refused, never static.
        let err = build(None).resolve_rate(&sol).await.unwrap_err();
        assert!(matches!(err, WalletError::Forbidden(_)), "{err:?}");
        // `Oracle` pricing with no oracle bound is a server bug, not a market
        // state: Misconfigured, still never a silent rate.
        let unbound = SolanaRailVerifier::with_pricing(
            std::sync::Arc::new(NoChain),
            terms(),
            oracle_pricing(),
            None,
        );
        let err = unbound.resolve_rate(&sol).await.unwrap_err();
        assert!(matches!(err, WalletError::Misconfigured(_)), "{err:?}");
    }

    /// The chain lookup the verifier tests need when no real lookup matters —
    /// `find_reference`/`validate_transfer` are never called in these cases;
    /// only the trait's presence is required to build a verifier.
    #[derive(Debug)]
    struct NoChain;

    impl ChainLookup for NoChain {
        fn find_reference<'a>(
            &'a self,
            _reference: &'a str,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<Vec<String>, LookupError>> + Send + 'a>,
        > {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn validate_transfer<'a>(
            &'a self,
            _signature: &'a str,
            _expected: &'a ExpectedTransfer,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<Option<ValidatedTransfer>, LookupError>>
                    + Send
                    + 'a,
            >,
        > {
            Box::pin(async { Ok(None) })
        }
    }
}
