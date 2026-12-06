//! Solana for config.
use super::providers::SolanaCustody;
use super::types;

use std::sync::Arc;

/// Validates `OXSUM_SOLANA_PAY_TO` against the Squads v4 multisig
/// `OXSUM_SOLANA_MULTISIG_ACCOUNT` names (issues #1143, #1189). When the
/// multisig is configured, the boot derives its `vault index 0` PDA and
/// requires `payTo` to equal it — a mismatch means the receiving address is
/// not the vault the multisig implies (a pasted hot-wallet, a vault of
/// another index, or a multisig that was re-created), and startup refuses.
/// When the multisig is unset, a non-mainnet rail still boots — a plain
/// wallet is a legitimate devnet `payTo` — but the warn marks it as
/// unverified custody, never silently. A **mainnet-beta** rail refuses to
/// start without the multisig pin: a hot wallet holding real customer funds
/// is a custody risk, so the only way past is the deliberate
/// `OXSUM_SOLANA_ALLOW_HOT_WALLET=1` opt-out — the same explicit-opt-out
/// pattern the sanctions gate holds — which boots with an even louder warn.
/// `mainnet_beta` is the boot's resolved `cluster == MainnetBeta` (issue
/// #1207: the gates read the resolved cluster, not a URL keyword).
///
/// This is a derivation check only, deliberately: it proves `payTo` equals
/// the PDA the multisig account implies, not that the multisig's
/// threshold/members are the intended signers. Reading the multisig's policy
/// on-chain is the residual `docs/self-hosted-solana-multisig.md` records.
pub(super) fn solana_custody_of(
    multisig_account: Option<&str>,
    pay_to: &str,
    mainnet_beta: bool,
    allow_hot_wallet: bool,
) -> Result<SolanaCustody, String> {
    let Some(multisig_account) = multisig_account else {
        if mainnet_beta && !allow_hot_wallet {
            return Err(
                "OXSUM_SOLANA_MULTISIG_ACCOUNT is unset but the rail resolves to \
                 mainnet-beta — deposits would land on an unverified \
                 hot wallet holding real funds. Set OXSUM_SOLANA_MULTISIG_ACCOUNT \
                 to the Squads v4 multisig account whose vault index 0 is PAY_TO \
                 (docs/self-hosted-solana-multisig.md), or set \
                 OXSUM_SOLANA_ALLOW_HOT_WALLET=1 to deliberately run an unverified \
                 hot wallet"
                    .into(),
            );
        }
        if mainnet_beta {
            // The explicit opt-out: the operator asked for the hot wallet,
            // so the warn that records it is louder than the devnet one —
            // mainnet real-funds custody is a deliberate risk acceptance,
            // never a quiet default.
            tracing::warn!(
                pay_to,
                "OXSUM_SOLANA_ALLOW_HOT_WALLET=1 on a mainnet-beta rail: \
                 the Solana rail's payTo is an UNVERIFIED HOT WALLET holding real \
                 customer funds — no multisig threshold protects it. Set \
                 OXSUM_SOLANA_MULTISIG_ACCOUNT to a Squads v4 multisig account so \
                 the boot can prove payTo is its vault index 0"
            );
        } else {
            tracing::warn!(
                pay_to,
                "OXSUM_SOLANA_MULTISIG_ACCOUNT is unset: the Solana rail's payTo is \
                 NOT verified as a multisig vault — it is a hot wallet. A devnet loop \
                 may keep this, but a production deployment should receive into a \
                 Squads v4 multisig's vault PDA; set OXSUM_SOLANA_MULTISIG_ACCOUNT to \
                 the multisig account so the boot can prove payTo is its vault index 0"
            );
        }
        return Ok(SolanaCustody::UnverifiedHotWallet);
    };
    let vault = oxsum_integrations::squads::MultisigVault {
        multisig_account,
        vault_index: 0,
    };
    oxsum_integrations::squads::check_pay_to_is_vault(vault, pay_to).map_err(|e| match e {
        oxsum_integrations::squads::VaultCheckError::PayToIsNotVault {
            derived,
            configured,
        } => {
            format!(
                "OXSUM_SOLANA_PAY_TO ({configured}) is not the vault OXSUM_SOLANA_MULTISIG_ACCOUNT \
                 implies — the multisig's vault index 0 derives to {derived}. Point PAY_TO at that \
                 vault, or unset OXSUM_SOLANA_MULTISIG_ACCOUNT to run an unverified hot wallet"
            )
        }
        other => format!("OXSUM_SOLANA_MULTISIG_ACCOUNT could not be verified: {other}"),
    })?;
    Ok(SolanaCustody::VerifiedMultisigVault)
}

/// One whitelist entry `solana_of` resolved from the environment — the
/// asset's key, the mint its deposits pay (`None` for native SOL) and the
/// rate its intents lock. `asset_decimals` is the declared figure under the
/// legacy single-mint form; under `OXSUM_SOLANA_ASSETS` the boot replaces it
/// with the mint's own on-chain decimals, so the value here is a placeholder
/// for SPL entries.
pub(super) struct SolanaAssetSpec {
    key: String,
    mint: Option<String>,
    asset_decimals: u32,
    rate_micro: i64,
}

/// Parses the asset whitelist `OXSUM_SOLANA_ASSETS` declares (issue #1140).
/// The list is comma-separated lowercase keys — `sol` (native, always
/// accepted) plus SPL keys like `usdc` whose mint rides in
/// `OXSUM_SOLANA_MINT_<KEY>` (required for every non-`sol` entry; `usdt` is
/// the opt-in #1151 key — `solana_usdt_gate` refuses it unless
/// `OXSUM_SOLANA_USDT_ENABLED` is on). Every SPL asset locks the fixed USD
/// parity rate — it is a stablecoin by contract, so `RATE_MICRO` prices only
/// volatile `sol`. Key order is display order.
///
/// The **legacy** form — `OXSUM_SOLANA_SPL_TOKEN_MINT` without
/// `OXSUM_SOLANA_ASSETS` — still parses so an existing devnet config boots:
/// it yields the single `spl` asset the mint names (locked at `RATE_MICRO`,
/// decimals from the still-required `OXSUM_SOLANA_DECIMALS`, which the boot
/// cross-checks on-chain like before). Set both and the whitelist wins, with
/// the legacy pair ignored — the two forms describing one rail would only
/// disagree. `legacy` marks the form: a legacy deployment always prices its
/// one asset statically (a native-SOL legacy deployment is devnet by
/// construction — the oracle gate `OXSUM_SOLANA_DEVNET_STATIC_RATE` guards
/// only the whitelist `sol` key, issue #1139).
pub(super) fn simple_mode_of(raw: Option<String>) -> Result<bool, String> {
    match raw.as_deref() {
        Some("1") | Some("true") => Ok(true),
        None | Some("0") | Some("false") => Ok(false),
        Some(_) => Err("OXSUM_SOLANA_SIMPLE_MODE must be 1/true or 0/false".into()),
    }
}

pub(super) fn solana_asset_specs(
    rate_micro: i64,
    declared_decimals: Option<u32>,
    simple_mode: bool,
) -> Result<Vec<SolanaAssetSpec>, String> {
    let legacy_mint = types::var("OXSUM_SOLANA_SPL_TOKEN_MINT").filter(|m| !m.is_empty());
    let raw_assets = types::var("OXSUM_SOLANA_ASSETS")
        .or_else(|| (simple_mode && legacy_mint.is_none()).then(|| "usdc".to_owned()));
    match raw_assets {
        None => {
            // The legacy single-asset deployment: native SOL, or one SPL
            // mint under the `spl` key — the shape the rail held before the
            // whitelist. A legacy deployment always prices its one asset
            // statically: `solana_of` keys `SolanaPricing::Static` off the
            // form, not the asset, so an oracle gate never fires here
            // (issue #1139 — the gate guards only the whitelist `sol` key).
            Ok(match legacy_mint {
                Some(mint) => vec![SolanaAssetSpec {
                    key: "spl".to_owned(),
                    mint: Some(mint),
                    asset_decimals: declared_decimals.ok_or(
                        "OXSUM_SOLANA_DECIMALS must be set when \
                         OXSUM_SOLANA_SPL_TOKEN_MINT is — it is checked against \
                         the mint's on-chain decimals at startup",
                    )?,
                    rate_micro,
                }],
                None => vec![SolanaAssetSpec {
                    key: "sol".to_owned(),
                    mint: None,
                    asset_decimals: 9,
                    rate_micro,
                }],
            })
        }
        Some(raw) => {
            let mut specs = Vec::new();
            for entry in raw.split(',').map(str::trim).filter(|k| !k.is_empty()) {
                let key = entry.to_ascii_lowercase();
                if !key
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                {
                    return Err(format!(
                        "OXSUM_SOLANA_ASSETS entry {entry:?} must be a lowercase \
                         alphanumeric key"
                    ));
                }
                if specs.iter().any(|s: &SolanaAssetSpec| s.key == key) {
                    return Err(format!(
                        "OXSUM_SOLANA_ASSETS names {key:?} twice — a key is one mint"
                    ));
                }
                if key == "sol" {
                    // Native SOL: the only entry with no mint — and the only
                    // volatile asset, so it is the one the #1139 oracle prices
                    // at open (the static `rate_micro` carried here is the
                    // `Static`-policy/devnet fallback the open locks when the
                    // oracle is not the rail's pricing).
                    specs.push(SolanaAssetSpec {
                        key,
                        mint: None,
                        asset_decimals: 9,
                        rate_micro,
                    });
                    continue;
                }
                let mint = types::var(&format!("OXSUM_SOLANA_MINT_{}", key.to_uppercase()))
                    .filter(|m| !m.is_empty())
                    .or_else(|| {
                        (simple_mode && key == "usdc").then(|| {
                            // Canonical Circle USDC mainnet SPL mint.
                            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".to_owned()
                        })
                    })
                    .ok_or_else(|| {
                        format!(
                            "OXSUM_SOLANA_MINT_{} must be set — {key:?} is on \
                             OXSUM_SOLANA_ASSETS and is not `sol`",
                            key.to_uppercase()
                        )
                    })?;
                // An SPL asset on the whitelist is a USD stablecoin: it locks
                // the fixed parity rate, never the volatile `RATE_MICRO` — and
                // never an oracle call: a pegged asset's rate is a constant of
                // the deployment (issue #1139).
                specs.push(SolanaAssetSpec {
                    key,
                    mint: Some(mint),
                    asset_decimals: 0, // the boot replaces it with the mint's own
                    rate_micro: oxsum_core::USD_PEGGED_RATE_MICRO,
                });
            }
            if specs.is_empty() {
                return Err("OXSUM_SOLANA_ASSETS must name at least one asset".into());
            }
            Ok(specs)
        }
    }
}

/// The `OXSUM_SOLANA_USDT_ENABLED` flag's raw value → the boolean (issue
/// #1151). `1`/`true` turns the `usdt` whitelist key on, `0`/`false`/unset is
/// off — off is the default so an existing `usdc`-only config changes
/// nothing — and an unparseable value is a startup error rather than a
/// silent off (the operator meant *something* by setting it), the same parse
/// shape `OXSUM_SOLANA_SANCTIONS_ENABLED` holds.
pub(super) fn usdt_enabled_of(raw: Option<String>) -> Result<bool, String> {
    match raw.as_deref() {
        Some("1") | Some("true") => Ok(true),
        None | Some("0") | Some("false") => Ok(false),
        Some(_) => Err("OXSUM_SOLANA_USDT_ENABLED must be 1/true or 0/false".into()),
    }
}

/// Whether the operator's environment reaches for USDT at all — a `usdt`
/// entry on the `OXSUM_SOLANA_ASSETS` list, or `OXSUM_SOLANA_MINT_USDT` set.
/// The raw list scan mirrors `solana_asset_specs`' entry normalization
/// (trim, lowercase) without running the whole parse.
pub(super) fn solana_usdt_declared(assets_raw: Option<&str>, mint_usdt_set: bool) -> bool {
    mint_usdt_set
        || assets_raw.is_some_and(|raw| {
            raw.split(',')
                .map(str::trim)
                .any(|entry| entry.eq_ignore_ascii_case("usdt"))
        })
}

/// The USDT enablement gate (issue #1151). USDT is a first-class whitelist
/// key — same USD-pegged parity and on-chain mint audit as `usdc` — but it
/// only exists behind `OXSUM_SOLANA_USDT_ENABLED`, a dedicated opt-in: the
/// mint is the highest-value wrong-config a mainnet operator can paste (a
/// look-alike USDT mint would settle worthless tokens at parity), so
/// enablement is deliberate and the boot refuses the half-config in both
/// directions. `declared` is `solana_usdt_declared`'s answer — the environment
/// reaches for USDT somewhere; `whitelisted` is whether the parsed
/// `SolanaAssetSpec`s actually carry a `usdt` entry — the two diverge under
/// the legacy form, which has no `ASSETS` list to hold the key.
///
/// - flag off + USDT declared (either direction) → startup error naming the
///   flag, never a silently-accepted or silently-dropped asset;
/// - flag on + `MINT_USDT` without `usdt` on the whitelist → startup error —
///   the mint names an asset the whitelist does not carry;
/// - flag on + `usdt` on the whitelist → accepted; the per-key mint
///   requirement `solana_asset_specs` already runs covers the missing
///   `MINT_USDT`.
///
/// `solana_of` calls it twice: once before the rail-presence early return
/// (passing `declared` for `whitelisted` — nothing parsed yet, so only the
/// flag-off arm can fire), and again with the parsed specs.
pub(super) fn solana_usdt_gate(
    enabled: bool,
    declared: bool,
    whitelisted: bool,
) -> Result<(), String> {
    if !enabled && declared {
        return Err(
            "OXSUM_SOLANA_USDT_ENABLED is off but USDT is configured — remove the \
             `usdt` OXSUM_SOLANA_ASSETS entry / OXSUM_SOLANA_MINT_USDT, or set \
             OXSUM_SOLANA_USDT_ENABLED=1 to accept USDT deposits"
                .into(),
        );
    }
    if enabled && declared && !whitelisted {
        return Err(
            "OXSUM_SOLANA_MINT_USDT names an asset OXSUM_SOLANA_ASSETS does not \
             carry — add `usdt` to the whitelist, or unset the mint"
                .into(),
        );
    }
    Ok(())
}

/// The `OXSUM_SOLANA_INTENT_TTL_SECS` parse: seconds a `pending` intent stays
/// payable before the poll expires it. Unset defaults to 900 — the 15-minute
/// window the mainnet-readiness decision (issue #1117) recorded; the code
/// and `.env.example` long drifted to 600 under it (issue #1185). An explicit
/// value passes through — deployments that pinned a TTL keep it.
pub(super) fn solana_intent_ttl_secs_of(raw: Option<String>) -> Result<i64, String> {
    raw.map(|v| v.parse::<i64>())
        .transpose()
        .map_err(|_| "OXSUM_SOLANA_INTENT_TTL_SECS must be an integer".to_owned())
        .map(|parsed| parsed.unwrap_or(oxsum_core::DEFAULT_INTENT_TTL_SECS))
}

/// The endpoint list `solana_of` builds the client pool from (issue #1145):
/// `OXSUM_SOLANA_RPC_URLS` wins when both variables are set — a deployment
/// migrating to the plural name must not silently double its pool — and
/// `OXSUM_SOLANA_RPC_URL` stays as the single-endpoint fallback, its own
/// commas splitting too so an operator can upgrade in place. Either variable
/// is a comma-separated list of full JSON-RPC URLs; blank entries drop.
pub(super) fn solana_rpc_urls_of(plural: Option<&str>, singular: Option<&str>) -> Vec<String> {
    plural
        .or(singular)
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|entry| !entry.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The cluster an endpoint list's *shape* implies (issue #1181): every URL
/// that names `devnet` implies `devnet`, `testnet` implies `testnet`, and a
/// localhost-style host (`localhost`, `127.0.0.1`, `[::1]`, or the e2e
/// `http://*:8899` validator) implies `devnet` too — a local validator is a
/// development network by construction. Anything else implies `mainnet-beta`:
/// an unannotated provider (Helius `mainnet.helius-rpc.com`, Triton, a bare
/// IP) is treated as production because assuming the safer cluster is never
/// the failure the money needs. A *mixed* pool — one endpoint devnet-shaped
/// and another mainnet-shaped — resolves `None`: the pool itself disagrees,
/// and the caller turns that into a startup error rather than let one
/// endpoint's word speak for all of them.
pub(super) fn solana_cluster_of_endpoints(
    rpc_urls: &[String],
) -> Option<oxsum_core::SolanaCluster> {
    let mut implied: Option<oxsum_core::SolanaCluster> = None;
    for url in rpc_urls {
        let lower = url.to_ascii_lowercase();
        let endpoint = if lower.contains("devnet")
            || lower.contains("localhost")
            || lower.contains("127.0.0.1")
            || lower.contains("[::1]")
        {
            oxsum_core::SolanaCluster::Devnet
        } else if lower.contains("testnet") {
            oxsum_core::SolanaCluster::Testnet
        } else {
            oxsum_core::SolanaCluster::MainnetBeta
        };
        match implied {
            None => implied = Some(endpoint),
            Some(known) if known == endpoint => {}
            // A pool that mixes devnet and mainnet/testnet endpoints cannot
            // name one cluster — the boot refuses it below rather than pin a
            // `cluster` half the endpoints contradict.
            Some(_) => return None,
        }
    }
    implied
}

/// Resolves the cluster the rail pays on (issue #1181): `OXSUM_SOLANA_CLUSTER`
/// when the operator declares it — `mainnet-beta`, `devnet` or `testnet` —
/// else the shape the endpoint pool implies (`solana_cluster_of_endpoints`).
/// A declared value that disagrees with the endpoints' shape is a startup
/// error, never a warn-and-serve: the `cluster` the open intent answers is
/// the page's only network hint, so a wrong declaration would send wallets
/// to a different cluster than the verifier reads — the exact silent-mainnet
/// failure the issue names.
pub(super) fn solana_cluster_of(
    declared: Option<&str>,
    rpc_urls: &[String],
) -> Result<oxsum_core::SolanaCluster, String> {
    let implied = solana_cluster_of_endpoints(rpc_urls);
    let declared = declared.map(str::trim).filter(|v| !v.is_empty());
    if implied.is_none() && !rpc_urls.is_empty() {
        // A mixed pool has no shape to agree with — no declaration can pin
        // a cluster half the endpoints contradict, and the failover would
        // verify on both networks. Refused outright; a private mainnet fork
        // on a local validator is served by listing *only* its endpoints.
        return Err(
            "OXSUM_SOLANA_RPC_URLS mixes devnet and mainnet/testnet endpoints — \
             the pool cannot name one cluster; list only endpoints on the rail's \
             own network"
                .into(),
        );
    }
    match declared {
        Some(raw) => {
            let declared_cluster = oxsum_core::SolanaCluster::parse(raw).ok_or_else(|| {
                format!(
                    "OXSUM_SOLANA_CLUSTER {raw:?} is not a Solana cluster — expected \
                     mainnet-beta, devnet or testnet"
                )
            })?;
            if let Some(implied_cluster) = implied
                && implied_cluster != declared_cluster
            {
                return Err(format!(
                    "OXSUM_SOLANA_CLUSTER={} disagrees with the RPC endpoints — \
                     the URLs imply {}. Point OXSUM_SOLANA_RPC_URLS at the {} \
                     network, or unset OXSUM_SOLANA_CLUSTER and let the endpoints \
                     declare it",
                    declared_cluster.as_str(),
                    implied_cluster.as_str(),
                    implied_cluster.as_str(),
                ));
            }
            Ok(declared_cluster)
        }
        None => Ok(implied.unwrap_or(oxsum_core::SolanaCluster::MainnetBeta)),
    }
}

/// Parses the Solana deposit rail (issues #1117, #1139, #1140, #1145, #1151,
/// #1181, #1189). The complete set is `OXSUM_SOLANA_RPC_URLS` (or
/// `OXSUM_SOLANA_RPC_URL`) plus `OXSUM_SOLANA_PAY_TO`, plus a rate source —
/// a Pyth oracle a `sol` whitelist intent prices at open (issue #1139) or
/// the static `OXSUM_SOLANA_RATE_MICRO` a devnet deployment pins behind
/// `OXSUM_SOLANA_DEVNET_STATIC_RATE=1` (and the figure the legacy
/// single-asset form always locks). `OXSUM_SOLANA_ASSETS` +
/// `OXSUM_SOLANA_MINT_<KEY>` / `OXSUM_SOLANA_DEFAULT_ASSET` /
/// `OXSUM_SOLANA_COMMITMENT` / `OXSUM_SOLANA_INTENT_TTL_SECS` /
/// `OXSUM_SOLANA_RPC_AUTH_HEADER` optional — the requireds or none, a subset
/// is a startup error like the Stripe trio. The `usdt` whitelist key is
/// opt-in (issue #1151): `OXSUM_SOLANA_USDT_ENABLED` gates it, and the boot
/// refuses either half of a mismatch — USDT configured with the flag off, or
/// `MINT_USDT` beside a whitelist that does not carry `usdt`. Custody is
/// pinned by `OXSUM_SOLANA_MULTISIG_ACCOUNT` (issue #1143): on a
/// mainnet-shaped endpoint it is required — the boot refuses an unpinned
/// `payTo` unless the deliberate `OXSUM_SOLANA_ALLOW_HOT_WALLET=1` opt-out is
/// set (issue #1189) — and stays optional-but-warned on devnet. Unset and
/// the rail is absent: `POST /api/v1/topups/solana` answers 503 and the
/// `solana-deposits` job schedules nothing.
///
/// The endpoint set is a pool (issue #1145): `OXSUM_SOLANA_RPC_URLS` is the
/// comma-separated list a mainnet deployment fills with its authenticated
/// providers — Helius (`https://mainnet.helius-rpc.com/?api-key=…`), Triton
/// or any JSON-RPC origin, the API key inside each URL so no bespoke auth
/// header is needed. `OXSUM_SOLANA_RPC_URL` stays as the single-endpoint
/// spelling and also accepts a comma-separated list; when both are set the
/// plural wins and the singular is ignored (a deployment migrating variable
/// names must not silently double its pool).
pub(super) fn solana_of() -> Result<Option<Arc<oxsum_core::SolanaRailVerifier>>, String> {
    let simple_mode = simple_mode_of(types::var("OXSUM_SOLANA_SIMPLE_MODE"))?;
    let rpc_urls = solana_rpc_urls_of(
        types::var("OXSUM_SOLANA_RPC_URLS").as_deref(),
        types::var("OXSUM_SOLANA_RPC_URL").as_deref(),
    );
    let pay_to = types::var("OXSUM_SOLANA_PAY_TO");
    let rate_micro = types::var("OXSUM_SOLANA_RATE_MICRO");
    let spl_token_mint = types::var("OXSUM_SOLANA_SPL_TOKEN_MINT");
    let assets_declared = types::var("OXSUM_SOLANA_ASSETS");
    // The USDT opt-in (issue #1151) parses before the rail-presence check: a
    // malformed flag is a startup error whatever else is set, and a declared
    // USDT with the flag off is refused here — not silently dropped — even
    // when `MINT_USDT` is the rail's only variable. The flag-on half of the
    // gate runs below, once the parsed specs exist.
    let usdt_enabled = usdt_enabled_of(types::var("OXSUM_SOLANA_USDT_ENABLED"))?;
    let usdt_declared = solana_usdt_declared(
        assets_declared.as_deref(),
        types::var("OXSUM_SOLANA_MINT_USDT").is_some(),
    );
    solana_usdt_gate(usdt_enabled, usdt_declared, usdt_declared)?;
    // The hot-wallet opt-out (issue #1189) parses up here for the same reason:
    // an unparseable value is a startup error whatever else is set — the
    // operator meant *something* by setting it, and a silent guess is worse.
    // The flag itself only gates inside the custody check below, once the
    // endpoint set's shape is known.
    let allow_hot_wallet = match types::var("OXSUM_SOLANA_ALLOW_HOT_WALLET").as_deref() {
        Some("1") | Some("true") => true,
        None | Some("0") | Some("false") => false,
        Some(_) => {
            return Err("OXSUM_SOLANA_ALLOW_HOT_WALLET must be 1/true or 0/false".into());
        }
    };
    let devnet_static = types::var("OXSUM_SOLANA_DEVNET_STATIC_RATE")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let present = [
        usize::from(!rpc_urls.is_empty()),
        usize::from(pay_to.is_some()),
        usize::from(rate_micro.is_some()),
    ]
    .iter()
    .sum::<usize>();
    // Any PYTH_* knob or the devnet flag also counts as "the operator meant
    // the rail" — a lone `OXSUM_SOLANA_PYTH_*` must not be silently ignored.
    // A declared USDT counts the same way: `MINT_USDT` set with the flag on
    // but no endpoints/pay_to is the rail half-config, not a no-op.
    let pyth_touched = [
        "OXSUM_SOLANA_PYTH_URL",
        "OXSUM_SOLANA_PYTH_FEED_ID",
        "OXSUM_SOLANA_PYTH_MAX_AGE_SECS",
        "OXSUM_SOLANA_PYTH_MAX_CONF_RATIO",
    ]
    .iter()
    .any(|k| types::var(k).is_some());
    if present == 0
        && !simple_mode
        && spl_token_mint.is_none()
        && assets_declared.is_none()
        && !devnet_static
        && !pyth_touched
        && !usdt_declared
    {
        return Ok(None);
    }
    if present < 2 || pay_to.is_none() || rpc_urls.is_empty() {
        return Err(
            "OXSUM_SOLANA_RPC_URLS (or OXSUM_SOLANA_RPC_URL) and OXSUM_SOLANA_PAY_TO are set \
             together, or none"
                .into(),
        );
    }
    let Some(pay_to) = pay_to else {
        return Ok(None);
    };
    if rpc_urls.is_empty() {
        return Ok(None);
    }
    // The rate source (issue #1139): a `sol` whitelist intent is oracle-priced
    // by default — `RATE_MICRO` is the devnet stand-in and is only read
    // behind the explicit `OXSUM_SOLANA_DEVNET_STATIC_RATE=1` opt-in. The
    // legacy single-asset form keeps its static `RATE_MICRO` unconditionally
    // (a native-SOL legacy deployment is devnet by construction); a whitelist
    // `sol` entry that sets it without the flag is a startup error, never a
    // silent mainnet fallback.
    let rate_micro: i64 = match rate_micro {
        Some(raw) => {
            let v: i64 = raw
                .parse()
                .map_err(|_| "OXSUM_SOLANA_RATE_MICRO must be an integer".to_owned())?;
            if v <= 0 {
                return Err("OXSUM_SOLANA_RATE_MICRO must be positive".into());
            }
            v
        }
        // Under the whitelist a `sol` entry may price entirely off the
        // oracle — no static figure to carry; a legacy deployment still
        // needs it (checked below, where the form is known).
        None => 0,
    };
    // Default finalized for mainnet-grade finality; a devnet deployment sets
    // `OXSUM_SOLANA_COMMITMENT=confirmed` explicitly for latency. The wrong
    // direction is the dangerous one — a `confirmed` default would silently
    // under-protect a mainnet cut (issue #1129).
    let commitment =
        types::var("OXSUM_SOLANA_COMMITMENT").unwrap_or_else(|| "finalized".to_owned());
    if commitment != "confirmed" && commitment != "finalized" {
        return Err("OXSUM_SOLANA_COMMITMENT must be confirmed or finalized".into());
    }
    // The legacy decimals declaration: still required beside
    // `OXSUM_SOLANA_SPL_TOKEN_MINT` under the single-mint form (the boot
    // cross-checks it on-chain); under `OXSUM_SOLANA_ASSETS` the mint's own
    // decimals are authoritative and the declaration is ignored.
    let declared_decimals = types::var("OXSUM_SOLANA_DECIMALS")
        .map(|v| {
            v.parse::<u32>()
                .map_err(|_| "OXSUM_SOLANA_DECIMALS must be a non-negative integer".to_owned())
        })
        .transpose()?;
    let mut specs = solana_asset_specs(rate_micro, declared_decimals, simple_mode)?;
    let legacy_form = assets_declared.is_none() && !simple_mode;
    // The gate's flag-on half (issue #1151): `MINT_USDT` beside a whitelist
    // — or legacy form — that does not carry `usdt` is a half-config. The
    // flag-off arm already fired above; a `usdt` entry missing its mint
    // failed inside `solana_asset_specs` like any other key.
    solana_usdt_gate(
        usdt_enabled,
        usdt_declared,
        specs.iter().any(|s| s.key == "usdt"),
    )?;
    // The rate-source gate (issue #1139): the legacy form always prices
    // statically — its `spl` or `sol` single asset locks `RATE_MICRO`, so a
    // legacy deployment without the figure is a startup error. Under the
    // whitelist the oracle prices `sol` unless `DEVNET_STATIC_RATE=1` pins
    // the static figure instead — a whitelist `sol` carrying `RATE_MICRO`
    // without the flag is refused, the dangerous direction being a mainnet
    // silently pricing SOL at a hand-set figure.
    if legacy_form && rate_micro == 0 {
        return Err(
            "OXSUM_SOLANA_RATE_MICRO must be set under the legacy single-asset form — \
             the rail's one asset locks it statically"
                .into(),
        );
    }
    let whitelist_sol = !legacy_form && specs.iter().any(|s| s.mint.is_none());
    if whitelist_sol && rate_micro != 0 && !devnet_static {
        return Err(
            "OXSUM_SOLANA_RATE_MICRO may only price a `sol` whitelist intent behind \
             OXSUM_SOLANA_DEVNET_STATIC_RATE=1 — a mainnet SOL intent is \
             oracle-priced and this would silently pin a static rate"
                .into(),
        );
    }
    if whitelist_sol && devnet_static && rate_micro == 0 {
        return Err(
            "OXSUM_SOLANA_DEVNET_STATIC_RATE=1 pins a `sol` whitelist intent to \
             OXSUM_SOLANA_RATE_MICRO — set it too (a zero rate would open \
             zero-amount intents)"
                .into(),
        );
    }
    // `OXSUM_SOLANA_DEFAULT_ASSET`: the key an `asset`-less open resolves.
    // Unset, the whitelist's first SPL entry wins when present — a
    // stablecoin default cannot be under-priced by SOL's drift — else `sol`.
    let default_asset = match types::var("OXSUM_SOLANA_DEFAULT_ASSET") {
        Some(key) => {
            let key = key.trim().to_ascii_lowercase();
            if !specs.iter().any(|s| s.key == key) {
                return Err(format!(
                    "OXSUM_SOLANA_DEFAULT_ASSET {key:?} is not in OXSUM_SOLANA_ASSETS"
                ));
            }
            key
        }
        None => specs
            .iter()
            .find(|s| s.mint.is_some())
            .unwrap_or(&specs[0])
            .key
            .clone(),
    };
    let intent_ttl_secs = solana_intent_ttl_secs_of(types::var("OXSUM_SOLANA_INTENT_TTL_SECS"))?;
    // The open-intent surface's bounds (issue #1130): per-call amount limits
    // and a per-organization opens-per-minute cap. Defaults keep today's
    // behavior (min 1, unbounded max, unbounded rate) — a deployment tightens
    // them deliberately.
    let min_amount_minor = types::var("OXSUM_SOLANA_MIN_MINOR")
        .map(|v| v.parse::<i64>())
        .transpose()
        .map_err(|_| "OXSUM_SOLANA_MIN_MINOR must be an integer".to_owned())?
        .unwrap_or(1);
    let max_amount_minor = types::var("OXSUM_SOLANA_MAX_MINOR")
        .map(|v| v.parse::<i64>())
        .transpose()
        .map_err(|_| "OXSUM_SOLANA_MAX_MINOR must be an integer".to_owned())?
        .unwrap_or(i64::MAX);
    let opens_per_minute = types::var("OXSUM_SOLANA_OPENS_PER_MINUTE")
        .map(|v| v.parse::<i64>())
        .transpose()
        .map_err(|_| "OXSUM_SOLANA_OPENS_PER_MINUTE must be an integer".to_owned())?
        .unwrap_or(0);
    // The endpoint set must parse before the custody gate reads its shape
    // (issue #1189): a hostless entry is neither devnet- nor mainnet-shaped —
    // it is malformed, and surfaces its own `OXSUM_SOLANA_RPC_URLS` error
    // rather than reading as mainnet and tripping the multisig refusal.
    // `SolanaRpcClient::try_new` below re-checks the same shape when it builds
    // the endpoints; this early pass only orders the two refusals correctly.
    for rpc_url in &rpc_urls {
        let parses = reqwest::Url::parse(rpc_url)
            .ok()
            .and_then(|url| url.host_str().map(|host| host.to_owned()));
        if parses.is_none() {
            return Err(format!(
                "OXSUM_SOLANA_RPC_URLS: an RPC endpoint has no host: {rpc_url}"
            ));
        }
    }
    // The cluster the rail pays on (issue #1181): `OXSUM_SOLANA_CLUSTER`
    // explicit, else the endpoints' shape — validated consistent, so a
    // `devnet` declaration over mainnet-shaped endpoints refuses to boot
    // rather than answer intents wallets would send on the wrong network.
    // Resolved *here*, before the custody gate: every mainnet gate below
    // reads this one answer (`cluster == MainnetBeta`) instead of re-deriving
    // the network from the URLs (issue #1207).
    let cluster = solana_cluster_of(types::var("OXSUM_SOLANA_CLUSTER").as_deref(), &rpc_urls)?;

    // Custody check (issues #1143, #1189): when `OXSUM_SOLANA_MULTISIG_ACCOUNT`
    // names the Squads v4 multisig the deployment receives into, `PAY_TO` must
    // be that multisig's `vault index 0` PDA — the derivation is run offline
    // and a mismatch is a startup error, so a pasted hot-wallet can never
    // masquerade as the vault. Unset, the answer depends on the resolved
    // cluster: a devnet loop keeps multisig optional (warn-only); a
    // mainnet-beta rail refuses to start, because a hot wallet holding real
    // funds is a custody risk — unless the operator explicitly opted out
    // with `OXSUM_SOLANA_ALLOW_HOT_WALLET`, parsed above on the sanctions
    // gate's boolean shape, and then boots under an even louder warn.
    solana_custody_of(
        types::var("OXSUM_SOLANA_MULTISIG_ACCOUNT").as_deref(),
        &pay_to,
        cluster == oxsum_core::SolanaCluster::MainnetBeta,
        allow_hot_wallet,
    )?;

    // A provider whose credential cannot ride inside the URL (rare — Helius
    // and Triton both key auth in the URL) sets the verbatim `Name: value`
    // header applied to every endpoint's calls (issue #1145). A value with no
    // `Name: ` colon can never parse into a header — refuse it at boot rather
    // than silently sending nothing on every call.
    let rpc_auth_header = types::var("OXSUM_SOLANA_RPC_AUTH_HEADER");
    if let Some(header) = &rpc_auth_header
        && !header.contains(':')
    {
        return Err("OXSUM_SOLANA_RPC_AUTH_HEADER must be a `Name: value` header".into());
    }
    let whitelist: Vec<oxsum_integrations::solana::MintWhitelistEntry> = specs
        .iter()
        .map(|s| oxsum_integrations::solana::MintWhitelistEntry {
            key: s.key.clone(),
            mint: s.mint.clone(),
        })
        .collect();
    let config = oxsum_integrations::solana::SolanaConfig {
        rpc_urls: rpc_urls.clone(),
        pay_to: pay_to.clone(),
        mints: whitelist.clone(),
        commitment,
        rpc_auth_header,
    };
    let client = oxsum_integrations::solana::SolanaRpcClient::try_new(
        rpc_urls.clone(),
        crate::jobs::http_client(),
        config,
    )
    .map_err(|error| format!("OXSUM_SOLANA_RPC_URLS: {}", error.0))?;
    // One endpoint is one opinion (issue #1183): a credit decision rests on
    // two agreeing `getTransaction` answers whenever the pool can supply them.
    // A lone endpoint cannot cross-confirm — acceptable on a devnet loop, a
    // deliberate downgrade on a mainnet-beta rail, so the boot says so.
    if rpc_urls.len() == 1 && cluster == oxsum_core::SolanaCluster::MainnetBeta {
        tracing::warn!(
            "the solana rail has a single mainnet-shaped RPC endpoint — a \
             credit decision trusts one node's word; configure \
             OXSUM_SOLANA_RPC_URLS with a second provider for \
             cross-confirmation (recommended on mainnet)"
        );
    }
    // Under the whitelist the boot still must verify each mint's decimals —
    // but the declared figure is gone, so the on-chain value fills the spec
    // in `main` (the verifier's `verify_mints` audit). The terms are built
    // here with the declared-or-placeholder decimals; the audit replaces
    // them before serving.
    let terms = oxsum_core::SolanaTerms::new(
        pay_to,
        specs
            .drain(..)
            .map(|s| oxsum_core::AssetTerms {
                key: s.key,
                spl_token_mint: s.mint,
                asset_decimals: s.asset_decimals,
                rate_micro: s.rate_micro,
            })
            .collect(),
        default_asset,
        intent_ttl_secs,
        min_amount_minor,
        max_amount_minor,
        opens_per_minute,
    )
    .with_cluster(cluster);
    // The pricing the verifier resolves at open (issue #1139): `Static` for
    // the legacy single-asset form and for a `sol` whitelist behind
    // `DEVNET_STATIC_RATE=1`; the Pyth oracle for a `sol` whitelist entry
    // otherwise. A `sol`-only whitelist still builds the oracle client —
    // pegged assets never call it, so an oracle-less `usdc` deployment
    // costs nothing.
    let (pricing, oracle) = if legacy_form || devnet_static || !whitelist_sol {
        (oxsum_core::SolanaPricing::Static, None)
    } else {
        let feed_id = types::var("OXSUM_SOLANA_PYTH_FEED_ID")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| oxsum_integrations::pyth::DEFAULT_SOL_USD_FEED_ID.to_owned());
        let max_quote_age_secs = types::var("OXSUM_SOLANA_PYTH_MAX_AGE_SECS")
            .map(|v| v.parse::<i64>())
            .transpose()
            .map_err(|_| "OXSUM_SOLANA_PYTH_MAX_AGE_SECS must be an integer".to_owned())?
            .unwrap_or(60);
        let max_conf_ratio = types::var("OXSUM_SOLANA_PYTH_MAX_CONF_RATIO")
            .map(|v| v.parse::<f64>())
            .transpose()
            .map_err(|_| "OXSUM_SOLANA_PYTH_MAX_CONF_RATIO must be a number".to_owned())?
            .unwrap_or(0.01);
        let pyth_url = types::var("OXSUM_SOLANA_PYTH_URL")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "https://hermes.pyth.network".to_owned());
        let pyth = oxsum_integrations::pyth::PythClient::new(pyth_url, crate::jobs::http_client());
        (
            oxsum_core::SolanaPricing::Oracle {
                feed_id,
                max_quote_age_secs,
                max_conf_ratio,
            },
            Some(Arc::new(pyth) as Arc<dyn oxsum_core::PriceOracle>),
        )
    };
    let mut verifier =
        oxsum_core::SolanaRailVerifier::with_pricing(Arc::new(client), terms, pricing, oracle);
    // Pre-credit sanctions screening (issues #1144, #1179): the gate parses
    // the flag and then applies the mainnet-shaped-endpoint posture — on
    // mainnet the operator must choose screening on or explicitly off, never
    // inherit the off default.
    let sanctions_flag = sanctions_enabled_of(types::var("OXSUM_SOLANA_SANCTIONS_ENABLED"))?
        .or((simple_mode && cluster == oxsum_core::SolanaCluster::MainnetBeta).then_some(true));
    if solana_sanctions_gate(
        sanctions_flag,
        cluster == oxsum_core::SolanaCluster::MainnetBeta,
    )? {
        let screen = oxsum_integrations::sanctions::CompositeSanctions::try_new(
            crate::jobs::http_client(),
            types::var("OXSUM_SOLANA_SANCTIONS_API_KEY"),
            types::var("OXSUM_SOLANA_SDN_LIST_PATH").as_deref(),
        )?;
        verifier = verifier.with_sanctions(Arc::new(screen));
    } else if types::var("OXSUM_SOLANA_SANCTIONS_API_KEY").is_some()
        || types::var("OXSUM_SOLANA_SDN_LIST_PATH").is_some()
    {
        // A key or list path without the gate is a half-config: the operator
        // meant screening to run, and a silent ignore would mask it.
        tracing::warn!(
            "OXSUM_SOLANA_SANCTIONS_API_KEY / _SDN_LIST_PATH is set but \
             OXSUM_SOLANA_SANCTIONS_ENABLED is off — the payer screen is not \
             running"
        );
    }
    Ok(Some(Arc::new(verifier)))
}

/// Parses `OXSUM_SOLANA_HELIUS_WEBHOOK_SECRET` (issue #1150): the shared secret
/// a Helius webhook echoes in `Authorization` on every delivery — the only
/// credential the push path carries, verified constant-time. `rail` is whether
/// `solana_of` built a rail: set beside no rail the secret is a half-config the
/// boot warns about and drops, because polling stays the default and an orphan
/// receiver would only confuse a deployment that meant the rail to be off.
/// Unset answers `None` — polling stays the rail's only confirm path.
pub(super) fn solana_helius_webhook_secret_of(rail: bool) -> Result<Option<String>, String> {
    let secret = types::var("OXSUM_SOLANA_HELIUS_WEBHOOK_SECRET")
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    match (secret, rail) {
        (Some(secret), true) => Ok(Some(secret)),
        (Some(_), false) => {
            // Warn rather than refuse: the rail being off is the deliberate
            // posture — a secret beside it is inert, and a startup error over
            // an optional accelerator would be a deployment footgun.
            tracing::warn!(
                "OXSUM_SOLANA_HELIUS_WEBHOOK_SECRET is set but the solana rail is \
                 not configured — the webhook receiver is not mounted"
            );
            Ok(None)
        }
        (None, _) => Ok(None),
    }
}

/// The `OXSUM_SOLANA_SANCTIONS_ENABLED` flag's raw value → the choice the
/// operator made (issue #1144). `1`/`true` is on, `0`/`false` is explicitly
/// off, unset is `None` — a tri-state, not a boolean, because on a
/// mainnet-shaped endpoint unset is a startup error (issue #1179): screening
/// real money must be a deliberate posture, not a default the operator never
/// saw. An unparseable value is a startup error rather than a silent off —
/// the operator meant *something* by setting it, the same parse shape
/// `OXSUM_SOLANA_USDT_ENABLED` holds.
pub(super) fn sanctions_enabled_of(raw: Option<String>) -> Result<Option<bool>, String> {
    match raw.as_deref() {
        Some("1") | Some("true") => Ok(Some(true)),
        Some("0") | Some("false") => Ok(Some(false)),
        None => Ok(None),
        Some(_) => Err("OXSUM_SOLANA_SANCTIONS_ENABLED must be 1/true or 0/false".into()),
    }
}

/// The `OXSUM_SOLANA_SANCTIONS_*` gate (issues #1144, #1179). `enabled` is
/// `sanctions_enabled_of`'s tri-state; `mainnet` is the rail's resolved
/// cluster — `cluster == MainnetBeta` (issue #1207: the gates read the one
/// boot-resolved cluster, never re-derive the network from URLs) — and it
/// decides what unset means:
///
/// - `Some(true)` → screening on, everywhere — the local SDN list always,
///   Chainalysis when `SANCTIONS_API_KEY` is set (that composition is the
///   SDN-floor rule, issue #1176: mainnet-enabled applies list+API rules —
///   this gate only decides whether the screen is built at all);
/// - `Some(false)` → explicitly off. On a mainnet-beta rail the boot warns
///   loudly that payer screening is not running — the operator chose it,
///   and the warn is how that choice stays observable; on devnet/testnet it
///   stays quiet;
/// - `None` + mainnet-beta → a startup error naming the required choice:
///   `1` (recommended) or an explicit `0`. Real money must never credit
///   unscreened because the variable was left out;
/// - `None` + non-mainnet → off, silently — a local loop screens nothing.
pub(super) fn solana_sanctions_gate(enabled: Option<bool>, mainnet: bool) -> Result<bool, String> {
    match enabled {
        Some(true) => Ok(true),
        Some(false) => {
            if mainnet {
                tracing::warn!(
                    "the solana rail resolves to mainnet-beta and \
                     OXSUM_SOLANA_SANCTIONS_ENABLED=0 — payer screening is off \
                     by explicit choice (recommended on mainnet: =1)"
                );
            }
            Ok(false)
        }
        None => {
            if mainnet {
                return Err("the solana rail resolves to mainnet-beta but \
                     OXSUM_SOLANA_SANCTIONS_ENABLED is unset — set =1 to screen \
                     payer addresses before credit (recommended on mainnet), or \
                     =0 to run unscreened by explicit choice"
                    .into());
            }
            Ok(false)
        }
    }
}
