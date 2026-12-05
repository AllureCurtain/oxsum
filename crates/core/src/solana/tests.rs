//! Tests for solana.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::arithmetic::{asset_units_to_credits, credits_to_asset_units};
use super::chain::{ChainLookup, ExpectedTransfer, LookupError, ValidatedTransfer};
use super::pricing::{
    AssetTerms, LockedRate, OracleQuote, PriceOracle, SPL_TOKEN_PROGRAM_ID, SolanaCluster,
    SolanaPricing, TOKEN_2022_PROGRAM_ID, USD_PEGGED_RATE_MICRO,
};
use super::terms::{SolanaRailVerifier, SolanaTerms};
use crate::error::WalletError;
use serde_json::json;

// The tests may unwrap: a panic here is a failing test, which is what a
// test is for.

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
pub(super) fn locked_asset_terms_reads_the_intents_meta() {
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
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + 'a>> {
        let owner = self.owner.clone();
        Box::pin(async move { owner })
    }
    fn genesis_hash<'a>(
        &'a self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + 'a>> {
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
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<OracleQuote>> + Send + 'a>> {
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
