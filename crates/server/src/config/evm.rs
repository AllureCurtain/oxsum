//! Configuration for the direct non-custodial EVM deposit rail (`crypto-evm`).

use super::types;
use oxsum_core::{
    DEFAULT_EVM_INTENT_TTL_SECS, EvmAddressDeriver, EvmAssetTerms, EvmChainClient, EvmChainTerms,
    EvmRailVerifier, EvmTerms, SanctionsScreen,
};
use oxsum_integrations::evm::{MultiChainEvmClient, find_canonical_chain};
use oxsum_integrations::evm_hd::EvmXpub;
use oxsum_integrations::sanctions::CompositeSanctions;
use std::collections::BTreeMap;
use std::sync::Arc;

fn parse_optional_flag(raw: Option<&str>, var_name: &str) -> Result<Option<bool>, String> {
    match raw.map(str::trim) {
        Some("1") | Some("true") => Ok(Some(true)),
        Some("0") | Some("false") => Ok(Some(false)),
        None | Some("") => Ok(None),
        Some(_) => Err(format!("{var_name} must be 1/true or 0/false")),
    }
}

pub(super) fn evm_sanctions_gate(enabled: Option<bool>, has_mainnet: bool) -> Result<bool, String> {
    match enabled {
        Some(true) => Ok(true),
        Some(false) => {
            if has_mainnet {
                tracing::warn!(
                    "the evm rail includes mainnet chains and \
                     OXSUM_EVM_SANCTIONS_ENABLED=0 — payer screening is off by explicit choice"
                );
            }
            Ok(false)
        }
        None => {
            if has_mainnet {
                return Err("the evm rail includes mainnet chains but \
                     OXSUM_EVM_SANCTIONS_ENABLED is unset — set =1 to screen payer \
                     addresses before credit (recommended), or =0 to opt out explicitly"
                    .into());
            }
            Ok(false)
        }
    }
}

fn default_public_rpc_for(chain: &str) -> Option<&'static str> {
    match chain {
        "base" => Some("https://mainnet.base.org"),
        "arbitrum" => Some("https://arb1.arbitrum.io/rpc"),
        "polygon" => Some("https://polygon-rpc.com"),
        "optimism" => Some("https://mainnet.optimism.io"),
        "bsc" => Some("https://bsc-dataseed.binance.org"),
        "ethereum" => Some("https://ethereum-rpc.publicnode.com"),
        _ => None,
    }
}

fn normalize_evm_address(raw: &str, var_name: &str) -> Result<String, String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let hex = trimmed.strip_prefix("0x").unwrap_or("");
    if hex.len() != 40 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "{var_name} must be a 0x-prefixed 20-byte EVM address"
        ));
    }
    Ok(trimmed)
}

/// Parses `OXSUM_EVM_*` environment configuration into an [`EvmRailVerifier`].
pub(super) fn evm_of() -> Result<Option<Arc<EvmRailVerifier>>, String> {
    let xpub_raw = types::var("OXSUM_EVM_XPUB");
    let chains_raw = types::var("OXSUM_EVM_CHAINS");
    let assets_raw = types::var("OXSUM_EVM_ASSETS");
    let enabled_hint = xpub_raw.is_some() || chains_raw.is_some() || assets_raw.is_some();
    if !enabled_hint {
        return Ok(None);
    }
    let xpub_str = xpub_raw.ok_or_else(|| {
        "OXSUM_EVM_XPUB must be set when OXSUM_EVM_CHAINS or OXSUM_EVM_ASSETS is configured"
            .to_owned()
    })?;
    let xpub = EvmXpub::parse(&xpub_str).map_err(|e| format!("OXSUM_EVM_XPUB: {e}"))?;

    let chains_list: Vec<String> = chains_raw
        .unwrap_or_else(|| "base,arbitrum,bsc".to_owned())
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if chains_list.is_empty() {
        return Err("OXSUM_EVM_CHAINS must name at least one chain".into());
    }

    let asset_keys: Vec<String> = assets_raw
        .unwrap_or_else(|| "usdc,usdt".to_owned())
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if asset_keys.is_empty() {
        return Err("OXSUM_EVM_ASSETS must name at least one stablecoin asset".into());
    }

    let intent_ttl_secs = types::var("OXSUM_EVM_INTENT_TTL_SECS")
        .map(|v| v.parse::<i64>())
        .transpose()
        .map_err(|_| "OXSUM_EVM_INTENT_TTL_SECS must be an integer".to_owned())?
        .unwrap_or(DEFAULT_EVM_INTENT_TTL_SECS);
    if intent_ttl_secs <= 0 {
        return Err("OXSUM_EVM_INTENT_TTL_SECS must be positive".into());
    }
    let min_amount_minor = types::var("OXSUM_EVM_MIN_MINOR")
        .map(|v| v.parse::<i64>())
        .transpose()
        .map_err(|_| "OXSUM_EVM_MIN_MINOR must be an integer".to_owned())?
        .unwrap_or(1);
    let max_amount_minor = types::var("OXSUM_EVM_MAX_MINOR")
        .map(|v| v.parse::<i64>())
        .transpose()
        .map_err(|_| "OXSUM_EVM_MAX_MINOR must be an integer".to_owned())?
        .unwrap_or(i64::MAX);
    if min_amount_minor <= 0 || max_amount_minor < min_amount_minor {
        return Err("OXSUM_EVM_MIN_MINOR / OXSUM_EVM_MAX_MINOR bounds are invalid".into());
    }
    let opens_per_minute = types::var("OXSUM_EVM_OPENS_PER_MINUTE")
        .map(|v| v.parse::<i64>())
        .transpose()
        .map_err(|_| "OXSUM_EVM_OPENS_PER_MINUTE must be an integer".to_owned())?
        .unwrap_or(0);

    let mut chain_terms = BTreeMap::new();
    let mut rpc_pools = BTreeMap::new();
    let mut has_mainnet = false;

    for chain_key in chains_list {
        if chain_terms.contains_key(&chain_key) {
            return Err(format!("OXSUM_EVM_CHAINS lists {chain_key:?} twice"));
        }
        let upper = chain_key.to_ascii_uppercase();
        let canonical = find_canonical_chain(&chain_key);
        let chain_id = match types::var(&format!("OXSUM_EVM_CHAIN_ID_{upper}")) {
            Some(raw) => raw
                .parse::<u64>()
                .map_err(|_| format!("OXSUM_EVM_CHAIN_ID_{upper} must be an integer"))?,
            None => canonical.map(|c| c.chain_id).ok_or_else(|| {
                format!("unsupported EVM chain {chain_key:?}; set OXSUM_EVM_CHAIN_ID_{upper}")
            })?,
        };
        let min_confirmations = match types::var(&format!("OXSUM_EVM_MIN_CONFIRMATIONS_{upper}")) {
            Some(raw) => raw
                .parse::<i32>()
                .map_err(|_| format!("OXSUM_EVM_MIN_CONFIRMATIONS_{upper} must be an integer"))?,
            None => canonical.map_or(12, |c| c.default_min_confirmations),
        };
        if min_confirmations <= 0 {
            return Err(format!(
                "OXSUM_EVM_MIN_CONFIRMATIONS_{upper} must be positive"
            ));
        }

        let rpc_urls: Vec<String> = match types::var(&format!("OXSUM_EVM_RPC_URLS_{upper}"))
            .or_else(|| types::var(&format!("OXSUM_EVM_{upper}_RPC_URLS")))
        {
            Some(raw) => raw
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            None => default_public_rpc_for(&chain_key)
                .map(|u| vec![u.to_owned()])
                .unwrap_or_default(),
        };
        if rpc_urls.is_empty() {
            return Err(format!(
                "OXSUM_EVM_RPC_URLS_{upper} must configure at least one JSON-RPC URL"
            ));
        }
        let is_mainnet = canonical.is_some();
        if is_mainnet {
            has_mainnet = true;
        }

        let mut assets = BTreeMap::new();
        for asset_key in &asset_keys {
            let asset_upper = asset_key.to_ascii_uppercase();
            let contract_var = format!("OXSUM_EVM_TOKEN_{upper}_{asset_upper}");
            let dec_var = format!("OXSUM_EVM_DECIMALS_{upper}_{asset_upper}");
            let explicit_contract = types::var(&contract_var);
            let default_asset = canonical.and_then(|c| match asset_key.as_str() {
                "usdc" => Some(c.usdc),
                "usdt" => c.usdt,
                _ => None,
            });
            let (token_contract, default_decimals) = match (explicit_contract, default_asset) {
                (Some(addr), d) => (
                    normalize_evm_address(&addr, &contract_var)?,
                    d.map_or(6, |(_, dec)| dec),
                ),
                (None, Some((addr, dec))) => (addr.to_owned(), dec),
                (None, None) => continue,
            };
            let token_decimals = match types::var(&dec_var) {
                Some(raw) => raw
                    .parse::<u8>()
                    .map_err(|_| format!("{dec_var} must be an integer 0..=18"))?,
                None => default_decimals,
            };
            assets.insert(
                asset_key.clone(),
                EvmAssetTerms {
                    key: asset_key.clone(),
                    token_contract,
                    token_decimals,
                },
            );
        }
        if assets.is_empty() {
            return Err(format!(
                "EVM chain {chain_key:?} has no whitelisted tokens matching OXSUM_EVM_ASSETS"
            ));
        }
        chain_terms.insert(
            chain_key.clone(),
            EvmChainTerms {
                key: chain_key.clone(),
                chain_id,
                min_confirmations,
                is_mainnet,
                assets,
            },
        );
        rpc_pools.insert(chain_key, rpc_urls);
    }

    let client = MultiChainEvmClient::try_new(crate::jobs::http_client(), rpc_pools)
        .map_err(|e| format!("OXSUM_EVM_RPC_URLS: {e}"))?;
    let terms = EvmTerms {
        chains: chain_terms,
        intent_ttl_secs,
        min_amount_minor,
        max_amount_minor,
        opens_per_minute,
    };
    let mut verifier = EvmRailVerifier::new(
        Arc::new(client) as Arc<dyn EvmChainClient>,
        Arc::new(xpub) as Arc<dyn EvmAddressDeriver>,
        terms,
    );

    let sanctions_flag = parse_optional_flag(
        types::var("OXSUM_EVM_SANCTIONS_ENABLED").as_deref(),
        "OXSUM_EVM_SANCTIONS_ENABLED",
    )?;
    if evm_sanctions_gate(sanctions_flag, has_mainnet)? {
        let screen = CompositeSanctions::try_new_evm(
            crate::jobs::http_client(),
            types::var("OXSUM_EVM_SANCTIONS_API_KEY"),
            types::var("OXSUM_EVM_SDN_LIST_PATH").as_deref(),
        )?;
        verifier = verifier.with_sanctions(Arc::new(screen) as Arc<dyn SanctionsScreen>);
    }

    Ok(Some(Arc::new(verifier)))
}
