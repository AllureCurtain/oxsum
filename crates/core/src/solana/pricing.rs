//! Pricing for solana.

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
pub(super) const SOLANA_EXPIRY_GRACE_SECS: i64 = 120;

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
