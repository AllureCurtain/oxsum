//! Tests for config.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::evm::evm_sanctions_gate;
use super::policy::hold_timeout_of;
use super::providers::SolanaCustody;
use super::rails::{MerchantEnvConfigs, rails_intent_of, self_register_intent_of};
use super::settings::Config;
use super::solana::{
    sanctions_enabled_of, simple_mode_of, solana_asset_specs, solana_cluster_of,
    solana_cluster_of_endpoints, solana_custody_of, solana_intent_ttl_secs_of, solana_rpc_urls_of,
    solana_sanctions_gate, solana_usdt_declared, solana_usdt_gate, usdt_enabled_of,
};
use super::types::{Gateway, RateLimitBackend, Signup};
use super::witness::{admin_token_of, head_signing_seed_of, session_cookie_secure_of};
use oxsum_core::{PriceBook, SecretKey};
use std::str::FromStr;

fn book() -> PriceBook {
    PriceBook::from_json(
        "c",
        r#"{"m":{"inputPricePerMillion":1,"outputPricePerMillion":1,"maxOutputTokens":8}}"#,
    )
    .expect("the test's own price book parses")
}

#[test]
fn parses_signup_modes() {
    assert_eq!(Signup::parse("open"), Ok(Signup::Open));
    assert_eq!(Signup::parse(" Open "), Ok(Signup::Open));
    assert_eq!(Signup::parse("invite"), Ok(Signup::Invite));
    assert!(Signup::parse("yes").is_err());
}

#[test]
fn the_head_signing_seed_is_32_base64_bytes() {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode([9u8; 32]);
    assert_eq!(
        head_signing_seed_of(encoded),
        Ok([9u8; 32]),
        "whitespace is trimmed like the other secrets"
    );
    let short = base64::engine::general_purpose::STANDARD.encode([1u8; 16]);
    let err = head_signing_seed_of(short).unwrap_err();
    assert!(err.contains("OXSUM_HEAD_SIGNING_KEY"), "{err}");
    let err = head_signing_seed_of("not base64!!".into()).unwrap_err();
    assert!(err.contains("OXSUM_HEAD_SIGNING_KEY"), "{err}");
}

#[test]
fn a_channel_drops_the_trailing_slash_and_keeps_its_book() {
    let gateway = Gateway::new("http://127.0.0.1:9/v1/", "secret", book());
    assert_eq!(gateway.base_url(), "http://127.0.0.1:9/v1");
    assert_eq!(gateway.api_key(), "secret");
    assert!(gateway.book().get("m").is_some());
}

#[test]
fn configuration_carries_its_bootstrap_channel_and_its_secrets() {
    let config = Config::new(
        Signup::Open,
        Some(Gateway::new("http://127.0.0.1:9/v1", "k", book())),
    );
    assert_eq!(config.signup(), Signup::Open);
    assert!(config.bootstrap().is_some());
    assert!(config.secret().is_none());
    assert!(config.admin_token().is_none());
    let config = config
        .with_secret(SecretKey::from_bytes([1; 32]))
        .with_admin_token("operator-token-1234");
    assert!(config.secret().is_some());
    assert_eq!(config.admin_token(), Some("operator-token-1234"));
    assert_eq!(config.clone().signup(), Signup::Open);
    assert!(Config::new(Signup::Invite, None).bootstrap().is_none());
    // A token short enough to guess is refused where it is read, not accepted quietly.
    assert!(config_from_token("short").is_err());
    assert!(config_from_token("long-enough-token").is_ok());
}

/// A configuration built the way `from_env` builds the operator token.
fn config_from_token(token: &str) -> Result<Config, String> {
    admin_token_of(token.to_owned())
        .map(|token| Config::new(Signup::Invite, None).with_admin_token(&token))
}

#[test]
fn the_hold_timeout_defaults_to_thirty_minutes_and_parses_suffixes() {
    use std::time::Duration;

    assert_eq!(
        Config::new(Signup::Invite, None).hold_timeout(),
        Duration::from_secs(30 * 60)
    );
    assert_eq!(
        hold_timeout_of("90s".to_owned()).expect("seconds parse"),
        Duration::from_secs(90)
    );
    assert_eq!(
        hold_timeout_of("30m".to_owned()).expect("minutes parse"),
        Duration::from_secs(30 * 60)
    );
    assert_eq!(
        hold_timeout_of("2h".to_owned()).expect("hours parse"),
        Duration::from_secs(2 * 3600)
    );
    assert_eq!(
        hold_timeout_of("3600".to_owned()).expect("a bare number is seconds"),
        Duration::from_secs(3600)
    );
    assert_eq!(
        hold_timeout_of(" 45m ".to_owned()).expect("surrounding space is trimmed"),
        Duration::from_secs(45 * 60)
    );
}

#[test]
fn a_hold_timeout_that_is_not_a_sane_duration_is_refused() {
    // Not a number at all.
    assert!(hold_timeout_of("soon".to_owned()).is_err());
    assert!(hold_timeout_of("30x".to_owned()).is_err());
    assert!(hold_timeout_of("".to_owned()).is_err());
    // Zero is not a timeout.
    assert!(hold_timeout_of("0".to_owned()).is_err());
    assert!(hold_timeout_of("0m".to_owned()).is_err());
    // Below a minute the timeout races legitimate requests rather than backing them up,
    // including the classic `30s`-for-`30m` typo.
    assert!(hold_timeout_of("30s".to_owned()).is_err());
    assert!(hold_timeout_of("59s".to_owned()).is_err());
    assert!(hold_timeout_of("60s".to_owned()).is_ok());
}

#[test]
fn the_rails_declaration_must_match_the_configured_rails() {
    let empty = MerchantEnvConfigs::default();
    // Undeclared intent: any configured set is fine — the default.
    assert!(rails_intent_of(None, None, None, None, None, None, None, &empty).is_ok());

    // A declared rail without credentials names the rail.
    let err =
        rails_intent_of(Some("stripe"), None, None, None, None, None, None, &empty).unwrap_err();
    assert!(err.contains("stripe"), "{err}");
    assert!(err.contains("OXSUM_STRIPE"), "{err}");

    let err =
        rails_intent_of(Some("creem"), None, None, None, None, None, None, &empty).unwrap_err();
    assert!(err.contains("creem"), "{err}");
    assert!(err.contains("OXSUM_CREEM"), "{err}");

    let err = rails_intent_of(
        Some("nowpayments"),
        None,
        None,
        None,
        None,
        None,
        None,
        &empty,
    )
    .unwrap_err();
    assert!(err.contains("nowpayments"), "{err}");
    assert!(err.contains("OXSUM_NOWPAYMENTS"), "{err}");

    let err = rails_intent_of(
        Some("crypto-evm"),
        None,
        None,
        None,
        None,
        None,
        None,
        &empty,
    )
    .unwrap_err();
    assert!(err.contains("crypto-evm"), "{err}");
    assert!(err.contains("OXSUM_EVM"), "{err}");

    // A rail that is not a rail is a typo, not a config.
    assert!(
        rails_intent_of(Some("paypal"), None, None, None, None, None, None, &empty)
            .unwrap_err()
            .contains("not a deposit rail")
    );

    // A configured rail the list omits is the other half of the same
    // contradiction — covered at the binary level by the --check-config
    // test in tests/install_ops.rs (the rails need real structs here).
}

#[test]
fn self_registration_intent_requires_the_mailer() {
    let err = self_register_intent_of(Some("true"), None).unwrap_err();
    assert!(err.contains("OXSUM_CUSTOMER_SELF_REGISTER"), "{err}");
    assert!(err.contains("OXSUM_SMTP_URL"), "{err}");
    assert!(self_register_intent_of(Some("false"), None).is_ok());
    // `1` is `true` — it fails on the mailer, not on the parse.
    let err = self_register_intent_of(Some("1"), None).unwrap_err();
    assert!(err.contains("needs the mailer"), "{err}");
    // A non-boolean value is the parse failure instead.
    let err = self_register_intent_of(Some("yes"), None).unwrap_err();
    assert!(err.contains("must be true or false"), "{err}");
    assert!(self_register_intent_of(None, None).is_ok());
}

#[test]
fn the_session_cookie_secure_flag_defaults_to_off_and_parses_booleans() {
    assert!(!Config::new(Signup::Invite, None).session_cookie_secure());
    assert!(
        Config::new(Signup::Invite, None)
            .with_session_cookie_secure(true)
            .session_cookie_secure()
    );
    assert_eq!(session_cookie_secure_of("true".to_owned()), Ok(true));
    assert_eq!(session_cookie_secure_of("1".to_owned()), Ok(true));
    assert_eq!(session_cookie_secure_of("false".to_owned()), Ok(false));
    assert_eq!(session_cookie_secure_of(" True ".to_owned()), Ok(true));
    // Anything else refuses to start rather than guess.
    assert!(session_cookie_secure_of("yes".to_owned()).is_err());
    assert!(session_cookie_secure_of("".to_owned()).is_err());
}

#[test]
fn the_solana_endpoint_list_prefers_the_plural_and_splits_commas() {
    // Neither variable: no endpoints — the rail stays absent.
    assert!(solana_rpc_urls_of(None, None).is_empty());
    // The singular alone is the pre-#1145 shape, still accepted.
    assert_eq!(
        solana_rpc_urls_of(None, Some("https://api.devnet.solana.com")),
        vec!["https://api.devnet.solana.com".to_owned()]
    );
    // A comma-separated singular upgrades in place.
    assert_eq!(
        solana_rpc_urls_of(None, Some("https://a.example.com , https://b.example.com")),
        vec![
            "https://a.example.com".to_owned(),
            "https://b.example.com".to_owned()
        ]
    );
    // The plural wins when both are set — a migration must not double
    // the pool.
    assert_eq!(
        solana_rpc_urls_of(
            Some("https://plural.example.com"),
            Some("https://singular.example.com")
        ),
        vec!["https://plural.example.com".to_owned()]
    );
    // Blank entries drop rather than reaching the client's host check.
    assert_eq!(
        solana_rpc_urls_of(Some(" , https://only.example.com,,"), None),
        vec!["https://only.example.com".to_owned()]
    );
}

/// Issue #1185: the intent-TTL default is the 15-minute window the
/// mainnet-readiness decision recorded — unset resolves 900, an explicit
/// value stands, a non-integer is a startup error.
#[test]
fn the_solana_intent_ttl_defaults_to_fifteen_minutes() {
    assert_eq!(solana_intent_ttl_secs_of(None).unwrap(), 900);
    // An explicit deployment figure is its own — only the default moved.
    assert_eq!(
        solana_intent_ttl_secs_of(Some("600".to_owned())).unwrap(),
        600
    );
    assert_eq!(
        solana_intent_ttl_secs_of(Some("1800".to_owned())).unwrap(),
        1800
    );
    let err = solana_intent_ttl_secs_of(Some("soon".to_owned())).unwrap_err();
    assert!(err.contains("OXSUM_SOLANA_INTENT_TTL_SECS"), "{err}");
}

/// The Squads v4 multisig/vault pair `getVaultPda` pins (issue #1143):
/// multisig `C46NEXuBLRJjJhfAsKBUxUYdxSBQUPc3SXQFRBTXfupC` derives vault
/// index 0 = `65kaU3KWZJCEz11vrCQfUZMc5AWSTzkFybwKD5BckLH8`.
const TEST_MULTISIG: &str = "C46NEXuBLRJjJhfAsKBUxUYdxSBQUPc3SXQFRBTXfupC";
const TEST_VAULT_0: &str = "65kaU3KWZJCEz11vrCQfUZMc5AWSTzkFybwKD5BckLH8";

#[test]
fn solana_custody_accepts_a_matching_vault() {
    for mainnet in [true, false] {
        assert_eq!(
            solana_custody_of(Some(TEST_MULTISIG), TEST_VAULT_0, mainnet, false).unwrap(),
            SolanaCustody::VerifiedMultisigVault,
            "mainnet={mainnet}"
        );
    }
}

#[test]
fn solana_custody_refuses_a_mismatched_pay_to() {
    // A payTo that is not the derived vault is a startup error naming
    // both halves — a pasted hot-wallet can never masquerade as the vault.
    let err = solana_custody_of(Some(TEST_MULTISIG), TEST_MULTISIG, false, false).unwrap_err();
    assert!(err.contains("OXSUM_SOLANA_PAY_TO"), "{err}");
    assert!(err.contains(TEST_VAULT_0), "{err}");
}

#[test]
fn solana_custody_marks_an_unset_multisig_as_unverified() {
    // Unset multisig on a devnet-shaped endpoint is not an error — a
    // devnet hot wallet is allowed — but the answer records the
    // unverified branch so it is never silent.
    assert_eq!(
        solana_custody_of(None, TEST_VAULT_0, false, false).unwrap(),
        SolanaCustody::UnverifiedHotWallet
    );
}

/// Issue #1189: a mainnet-shaped endpoint with no multisig pin refuses to
/// start — a hot wallet holding real funds is a custody risk, so the only
/// way past is the deliberate `ALLOW_HOT_WALLET` opt-out, and a matching
/// vault still verifies.
#[test]
fn solana_custody_gates_the_mainnet_hot_wallet() {
    // No multisig, no opt-out → startup error naming both the missing pin
    // and the opt-out.
    let err = solana_custody_of(None, TEST_VAULT_0, true, false).unwrap_err();
    assert!(err.contains("OXSUM_SOLANA_MULTISIG_ACCOUNT"), "{err}");
    assert!(err.contains("OXSUM_SOLANA_ALLOW_HOT_WALLET"), "{err}");
    // The explicit opt-out boots anyway — the louder warn records the
    // accepted risk — and still answers UnverifiedHotWallet.
    assert_eq!(
        solana_custody_of(None, TEST_VAULT_0, true, true).unwrap(),
        SolanaCustody::UnverifiedHotWallet
    );
    // A matching vault verifies on mainnet exactly as on devnet.
    assert_eq!(
        solana_custody_of(Some(TEST_MULTISIG), TEST_VAULT_0, true, false).unwrap(),
        SolanaCustody::VerifiedMultisigVault
    );
    // The opt-out beside a configured multisig is harmless — the pin
    // wins, so the flag is never a silent skip of the derivation.
    assert_eq!(
        solana_custody_of(Some(TEST_MULTISIG), TEST_VAULT_0, true, true).unwrap(),
        SolanaCustody::VerifiedMultisigVault
    );
}

#[test]
fn solana_custody_refuses_a_malformed_multisig() {
    let err = solana_custody_of(Some("not-base58!!!"), TEST_VAULT_0, false, false).unwrap_err();
    assert!(err.contains("OXSUM_SOLANA_MULTISIG_ACCOUNT"), "{err}");
}

/// Issue #1151: the USDT flag parses like the sanctions gate's — `1`/
/// `true` on, unset/`0`/`false` off, anything else a startup error rather
/// than a silent off.
#[test]
fn the_usdt_flag_parses_booleans_and_refuses_garbage() {
    assert_eq!(usdt_enabled_of(None), Ok(false));
    assert_eq!(usdt_enabled_of(Some("0".to_owned())), Ok(false));
    assert_eq!(usdt_enabled_of(Some("false".to_owned())), Ok(false));
    assert_eq!(usdt_enabled_of(Some("1".to_owned())), Ok(true));
    assert_eq!(usdt_enabled_of(Some("true".to_owned())), Ok(true));
    let err = usdt_enabled_of(Some("yes".to_owned())).unwrap_err();
    assert!(err.contains("OXSUM_SOLANA_USDT_ENABLED"), "{err}");
    assert!(usdt_enabled_of(Some("2".to_owned())).is_err());
}

/// Issue #1181: the endpoint pool's *shape* implies a cluster — devnet
/// URLs, testnet URLs and localhost-style validators each name their own,
/// and an unannotated provider is mainnet because the money's danger is
/// the unmarked production direction, never the reverse.
#[test]
fn solana_endpoints_imply_their_cluster() {
    use oxsum_core::SolanaCluster;
    let urls = |raw: &[&str]| raw.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    // Devnet: the public cluster endpoint, plus a local validator's
    // localhost/127.0.0.1/::1 spellings — a local validator is a dev
    // network by construction.
    assert_eq!(
        solana_cluster_of_endpoints(&urls(&["https://api.devnet.solana.com"])),
        Some(SolanaCluster::Devnet)
    );
    assert_eq!(
        solana_cluster_of_endpoints(&urls(&["http://127.0.0.1:8899"])),
        Some(SolanaCluster::Devnet)
    );
    assert_eq!(
        solana_cluster_of_endpoints(&urls(&["http://localhost:8899"])),
        Some(SolanaCluster::Devnet)
    );
    assert_eq!(
        solana_cluster_of_endpoints(&urls(&["http://[::1]:8899"])),
        Some(SolanaCluster::Devnet)
    );
    // Testnet names itself; mainnet is the else — an unannotated provider
    // (Helius, Triton, a bare IP) is production by default.
    assert_eq!(
        solana_cluster_of_endpoints(&urls(&["https://api.testnet.solana.com"])),
        Some(SolanaCluster::Testnet)
    );
    assert_eq!(
        solana_cluster_of_endpoints(&urls(&["https://mainnet.helius-rpc.com/?api-key=x"])),
        Some(SolanaCluster::MainnetBeta)
    );
    assert_eq!(
        solana_cluster_of_endpoints(&urls(&["https://api.mainnet-beta.solana.com"])),
        Some(SolanaCluster::MainnetBeta)
    );
    // A homogeneous pool resolves; a mixed one answers None — the boot
    // refuses it rather than let one endpoint's shape speak for all.
    assert_eq!(
        solana_cluster_of_endpoints(&urls(&["https://a.example.com", "https://b.example.com"])),
        Some(SolanaCluster::MainnetBeta)
    );
    assert_eq!(
        solana_cluster_of_endpoints(&urls(&[
            "https://mainnet.helius-rpc.com/?api-key=x",
            "https://api.devnet.solana.com"
        ])),
        None
    );
    assert_eq!(
        solana_cluster_of_endpoints(&urls(&[
            "https://api.devnet.solana.com",
            "https://api.testnet.solana.com"
        ])),
        None
    );
    // An empty pool has no shape — `solana_of` never reaches here without
    // endpoints, but the helper stays honest.
    assert_eq!(solana_cluster_of_endpoints(&[]), None);
}

/// Issue #1181: `OXSUM_SOLANA_CLUSTER` wins when it agrees with the
/// endpoints, is a startup error when it disagrees — and a mixed pool
/// without a declaration is a startup error too, because the `cluster`
/// the intent answers must be the same network the rail verifies.
#[test]
fn solana_cluster_declared_must_match_the_endpoint_shape() {
    use oxsum_core::SolanaCluster;
    let urls = |raw: &[&str]| raw.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let devnet = urls(&["https://api.devnet.solana.com"]);
    let mainnet = urls(&["https://api.mainnet-beta.solana.com"]);
    // A declaration consistent with the shape stands.
    assert_eq!(
        solana_cluster_of(Some("devnet"), &devnet),
        Ok(SolanaCluster::Devnet)
    );
    assert_eq!(
        solana_cluster_of(Some("mainnet-beta"), &mainnet),
        Ok(SolanaCluster::MainnetBeta)
    );
    // Shorthand spellings parse — the operator writes `devnet`, never a
    // constant only the code knows.
    assert_eq!(
        solana_cluster_of(Some("mainnet"), &mainnet),
        Ok(SolanaCluster::MainnetBeta)
    );
    assert_eq!(
        solana_cluster_of(Some(" devnet "), &devnet),
        Ok(SolanaCluster::Devnet)
    );
    // A disagreement — either direction — is a startup error, never a
    // warn-and-serve: the page's `cluster` is its only network hint.
    let err = solana_cluster_of(Some("devnet"), &mainnet).unwrap_err();
    assert!(err.contains("OXSUM_SOLANA_CLUSTER"), "{err}");
    let err = solana_cluster_of(Some("mainnet-beta"), &devnet).unwrap_err();
    assert!(err.contains("OXSUM_SOLANA_CLUSTER"), "{err}");
    let err = solana_cluster_of(Some("testnet"), &devnet).unwrap_err();
    assert!(err.contains("OXSUM_SOLANA_CLUSTER"), "{err}");
    // An unparseable declaration names itself.
    let err = solana_cluster_of(Some("eclipse"), &devnet).unwrap_err();
    assert!(err.contains("OXSUM_SOLANA_CLUSTER"), "{err}");
    // No declaration: the endpoints' own shape answers; a mixed pool
    // refuses because it cannot name one cluster.
    assert_eq!(solana_cluster_of(None, &devnet), Ok(SolanaCluster::Devnet));
    assert_eq!(
        solana_cluster_of(None, &mainnet),
        Ok(SolanaCluster::MainnetBeta)
    );
    let mixed = urls(&[
        "https://mainnet.helius-rpc.com/?api-key=x",
        "https://api.devnet.solana.com",
    ]);
    let err = solana_cluster_of(None, &mixed).unwrap_err();
    assert!(err.contains("OXSUM_SOLANA"), "{err}");
    // A declared cluster cannot rescue a mixed pool either — the failover
    // would still verify on both networks; only a homogeneous endpoint
    // list stands.
    let err = solana_cluster_of(Some("mainnet-beta"), &mixed).unwrap_err();
    assert!(err.contains("OXSUM_SOLANA"), "{err}");
}

/// Issue #1179: the sanctions flag parses to a tri-state — `1`/`true` on,
/// `0`/`false` explicitly off, unset `None` — and garbage is a startup
/// error rather than a silent off.
#[test]
fn the_sanctions_flag_parses_a_tri_state_and_refuses_garbage() {
    assert_eq!(sanctions_enabled_of(None), Ok(None));
    assert_eq!(sanctions_enabled_of(Some("0".to_owned())), Ok(Some(false)));
    assert_eq!(
        sanctions_enabled_of(Some("false".to_owned())),
        Ok(Some(false))
    );
    assert_eq!(sanctions_enabled_of(Some("1".to_owned())), Ok(Some(true)));
    assert_eq!(
        sanctions_enabled_of(Some("true".to_owned())),
        Ok(Some(true))
    );
    let err = sanctions_enabled_of(Some("yes".to_owned())).unwrap_err();
    assert!(err.contains("OXSUM_SOLANA_SANCTIONS_ENABLED"), "{err}");
    assert!(sanctions_enabled_of(Some("2".to_owned())).is_err());
}

/// Issues #1179, #1207: on a mainnet-beta rail unset is a startup error
/// naming the required choice — `1` recommended, `0` the explicit off —
/// while `1` and an explicit `0` both boot (the explicit off's observability
/// is its boot warn, asserted at the binary level in the `--check-config`
/// test). Devnet/testnet/localhost keep the off default silently. The gate
/// reads the resolved `cluster == MainnetBeta`, the same figure the custody
/// gate and the intents' `cluster` answer — never a URL keyword.
#[test]
fn the_sanctions_gate_requires_a_choice_on_mainnet() {
    // Resolve the rail's cluster the way the boot does, then hand the gate
    // the `cluster == MainnetBeta` figure it now reads.
    let mainnet_of = |urls: &[&str]| {
        solana_cluster_of(
            None,
            &urls.iter().map(|u| u.to_string()).collect::<Vec<_>>(),
        ) == Ok(oxsum_core::SolanaCluster::MainnetBeta)
    };
    // Unset on mainnet refuses — the error names the flag and both arms
    // of the required choice.
    let err = solana_sanctions_gate(
        None,
        mainnet_of(&["https://mainnet.helius-rpc.com/?api-key=x"]),
    )
    .unwrap_err();
    assert!(err.contains("OXSUM_SOLANA_SANCTIONS_ENABLED"), "{err}");
    assert!(err.contains("=1"), "{err}");
    assert!(err.contains("=0"), "{err}");
    // `1` screens on; an explicit `0` boots (and warns — the deliberate
    // off must stay observable, but it must not refuse the boot).
    assert_eq!(solana_sanctions_gate(Some(true), true), Ok(true));
    assert_eq!(solana_sanctions_gate(Some(false), true), Ok(false));
    // Unset on devnet/testnet stays the silent off default.
    for url in [
        "https://api.devnet.solana.com",
        "https://api.testnet.solana.com",
        "http://localhost:8899",
        "http://127.0.0.1:8899",
    ] {
        assert_eq!(
            solana_sanctions_gate(None, mainnet_of(&[url])),
            Ok(false),
            "{url}"
        );
    }
    // An empty endpoint set resolves to mainnet (the safe direction), so
    // unset is a refusal there too — the gate reads the resolved cluster.
    assert!(solana_sanctions_gate(None, true).is_err());
    // A mixed pool never reaches the gate — `solana_cluster_of` refuses
    // it before any gate reads the network.
    let mixed = vec![
        "https://api.devnet.solana.com".to_owned(),
        "https://mainnet.helius-rpc.com/?api-key=x".to_owned(),
    ];
    assert!(solana_cluster_of(None, &mixed).is_err());
}

/// Issue #1151: `usdt` is "declared" by either a whitelist entry or the
/// mint variable alone — the raw-list scan trims and lowercases like the
/// real parse, so `USDT`, ` usdt ` and `sol,usdt` all reach for it.
#[test]
fn usdt_is_declared_by_the_whitelist_entry_or_the_mint_alone() {
    assert!(!solana_usdt_declared(None, false));
    assert!(!solana_usdt_declared(Some("sol,usdc"), false));
    assert!(solana_usdt_declared(Some("usdt"), false));
    assert!(solana_usdt_declared(Some("sol, usdt"), false));
    assert!(solana_usdt_declared(Some("SOL,USDT"), false));
    assert!(solana_usdt_declared(None, true));
    assert!(solana_usdt_declared(Some("usdc"), true));
}

/// Issue #1151: the gate refuses both half-config directions — USDT
/// declared with the flag off, and `MINT_USDT` beside a whitelist (or
/// legacy form) that carries no `usdt` — and accepts the complete pair.
#[test]
fn the_usdt_gate_refuses_either_half_of_a_mismatch() {
    // Off + declared: a startup error naming the flag — never silently
    // accepted, never silently dropped.
    for declared_by_mint in [true, false] {
        let err = solana_usdt_gate(false, true, declared_by_mint).unwrap_err();
        assert!(err.contains("OXSUM_SOLANA_USDT_ENABLED"), "{err}");
    }
    // Off + nothing declared: the usdc-only deployment today — unchanged.
    assert!(solana_usdt_gate(false, false, false).is_ok());
    // On + mint without the whitelist entry (or under the legacy form,
    // which cannot carry it): the other half-config.
    let err = solana_usdt_gate(true, true, false).unwrap_err();
    assert!(err.contains("OXSUM_SOLANA_MINT_USDT"), "{err}");
    assert!(err.contains("OXSUM_SOLANA_ASSETS"), "{err}");
    // On + the complete pair: accepted — a `usdt` entry missing its mint
    // already failed inside `solana_asset_specs` before the gate runs.
    assert!(solana_usdt_gate(true, true, true).is_ok());
    // On + nothing USDT at all: the flag alone is harmless.
    assert!(solana_usdt_gate(true, false, false).is_ok());
}

#[test]
fn from_str_and_parse_agree() {
    for raw in ["invite", "open", " OPEN "] {
        assert_eq!(
            Signup::from_str(raw).ok(),
            Signup::parse(raw).ok(),
            "{raw:?}"
        );
    }
    assert!(Signup::from_str("other").is_err());
    assert!(Signup::parse("other").is_err());
    for raw in ["memory", "postgres", " Postgres "] {
        assert_eq!(
            RateLimitBackend::from_str(raw).ok(),
            RateLimitBackend::parse(raw).ok(),
            "{raw:?}"
        );
    }
    assert!(RateLimitBackend::from_str("other").is_err());
    assert!(RateLimitBackend::parse("other").is_err());
}

#[test]
fn solana_simple_mode_defaults_usdc_without_rate_micro() {
    assert_eq!(simple_mode_of(None), Ok(false));
    assert_eq!(simple_mode_of(Some("1".into())), Ok(true));
    assert_eq!(simple_mode_of(Some("true".into())), Ok(true));
    assert!(simple_mode_of(Some("maybe".into())).is_err());

    let specs = solana_asset_specs(0, None, true).unwrap();
    assert_eq!(specs.len(), 1);
}

#[test]
fn evm_sanctions_gate_requires_explicit_choice_on_mainnet() {
    assert!(evm_sanctions_gate(None, true).is_err());
    assert_eq!(evm_sanctions_gate(Some(true), true), Ok(true));
    assert_eq!(evm_sanctions_gate(Some(false), true), Ok(false));
    assert_eq!(evm_sanctions_gate(None, false), Ok(false));
}
