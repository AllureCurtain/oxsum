//! Rails for config.

use super::types;
use crate::airwallex::Airwallex;
use crate::antibot::Turnstile;
use crate::hyperswitch::Hyperswitch;
use crate::mail::Mailer;
use crate::stripe::Stripe;
use std::sync::Arc;

/// Environment-configured merchant version inputs for rails managed exclusively
/// through the `merchants` / `orders` tables (Creem, Dodo, EPay, NOWPayments).
#[derive(Default)]
pub(super) struct MerchantEnvConfigs {
    pub(super) creem: Option<oxsum_core::MerchantVersionInput>,
    pub(super) dodo: Option<oxsum_core::MerchantVersionInput>,
    pub(super) epay: Option<oxsum_core::MerchantVersionInput>,
    pub(super) nowpayments: Option<oxsum_core::MerchantVersionInput>,
}

fn mor_env_config(
    prefix: &str,
    default_api_url: &str,
) -> Result<Option<oxsum_core::MerchantVersionInput>, String> {
    let api_key = types::var(&format!("{prefix}_API_KEY"));
    let webhook_secret = types::var(&format!("{prefix}_WEBHOOK_SECRET"));
    if api_key.is_none() && webhook_secret.is_none() {
        return Ok(None);
    }
    let public_url = types::var("OXSUM_PUBLIC_URL");
    let (Some(api_key), Some(webhook_secret), Some(_public_url)) =
        (api_key, webhook_secret, public_url)
    else {
        return Err(format!(
            "{prefix}_API_KEY, {prefix}_WEBHOOK_SECRET and OXSUM_PUBLIC_URL \
             are set together, or none of them"
        ));
    };
    let api_url =
        types::var(&format!("{prefix}_API_URL")).unwrap_or_else(|| default_api_url.to_owned());
    let mut rail_options = serde_json::Map::new();
    if let Some(product_id) = types::var(&format!("{prefix}_PRODUCT_ID")) {
        rail_options.insert(
            "defaultProductId".to_owned(),
            serde_json::Value::String(product_id),
        );
    }
    Ok(Some(oxsum_core::MerchantVersionInput {
        api_url,
        api_key,
        webhook_secret,
        client_id: None,
        publishable_key: None,
        sdk_url: None,
        checkout_url: None,
        destination_policy: oxsum_core::ProviderDestinationPolicy::default(),
        rail_options: serde_json::Value::Object(rail_options),
        min_order_minor: None,
    }))
}

fn epay_env_config() -> Result<Option<oxsum_core::MerchantVersionInput>, String> {
    let base_url = types::var("OXSUM_EPAY_BASE_URL");
    let pid = types::var("OXSUM_EPAY_PID");
    let key = types::var("OXSUM_EPAY_KEY");
    if base_url.is_none() && pid.is_none() && key.is_none() {
        return Ok(None);
    }
    let public_url = types::var("OXSUM_PUBLIC_URL");
    let (Some(api_url), Some(pid), Some(key), Some(_public_url)) = (base_url, pid, key, public_url)
    else {
        return Err(
            "OXSUM_EPAY_BASE_URL, OXSUM_EPAY_PID, OXSUM_EPAY_KEY and OXSUM_PUBLIC_URL \
             are set together, or none of them"
                .into(),
        );
    };
    let mut rail_options = serde_json::Map::new();
    if let Some(mode) = types::var("OXSUM_EPAY_SUBMIT_MODE") {
        let mode = mode.trim();
        if !matches!(mode, "mapi" | "submit") {
            return Err("OXSUM_EPAY_SUBMIT_MODE must be mapi or submit".into());
        }
        rail_options.insert(
            "submitMode".to_owned(),
            serde_json::Value::String(mode.to_owned()),
        );
    }
    if let Some(raw) = types::var("OXSUM_EPAY_VERIFY_BY_QUERY") {
        let verified = match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => true,
            "false" | "0" => false,
            _ => return Err("OXSUM_EPAY_VERIFY_BY_QUERY must be true or false".into()),
        };
        rail_options.insert(
            "verifyByQuery".to_owned(),
            serde_json::Value::Bool(verified),
        );
    }
    if let Some(channels) = types::var("OXSUM_EPAY_ALLOWED_CHANNELS") {
        let list: Vec<serde_json::Value> = channels
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| serde_json::Value::String(s.to_owned()))
            .collect();
        if !list.is_empty() {
            rail_options.insert("allowedChannels".to_owned(), serde_json::Value::Array(list));
        }
    }
    Ok(Some(oxsum_core::MerchantVersionInput {
        api_url,
        api_key: key.clone(),
        webhook_secret: key,
        client_id: Some(pid),
        publishable_key: None,
        sdk_url: None,
        checkout_url: None,
        destination_policy: oxsum_core::ProviderDestinationPolicy::default(),
        rail_options: serde_json::Value::Object(rail_options),
        min_order_minor: None,
    }))
}

fn nowpayments_env_config() -> Result<Option<oxsum_core::MerchantVersionInput>, String> {
    let api_key = types::var("OXSUM_NOWPAYMENTS_API_KEY");
    let ipn_secret = types::var("OXSUM_NOWPAYMENTS_IPN_SECRET");
    if api_key.is_none() && ipn_secret.is_none() {
        return Ok(None);
    }
    let public_url = types::var("OXSUM_PUBLIC_URL");
    let (Some(api_key), Some(ipn_secret), Some(_public_url)) = (api_key, ipn_secret, public_url)
    else {
        return Err(
            "OXSUM_NOWPAYMENTS_API_KEY, OXSUM_NOWPAYMENTS_IPN_SECRET and OXSUM_PUBLIC_URL \
             are set together, or none of them"
                .into(),
        );
    };
    let api_url = types::var("OXSUM_NOWPAYMENTS_API_URL")
        .unwrap_or_else(|| "https://api.nowpayments.io".to_owned());
    let mut rail_options = serde_json::Map::new();
    if let Some(currencies) = types::var("OXSUM_NOWPAYMENTS_PAY_CURRENCIES") {
        let list: Vec<serde_json::Value> = currencies
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .map(serde_json::Value::String)
            .collect();
        if !list.is_empty() {
            rail_options.insert(
                "payCurrencyWhitelist".to_owned(),
                serde_json::Value::Array(list),
            );
        }
    }
    Ok(Some(oxsum_core::MerchantVersionInput {
        api_url,
        api_key,
        webhook_secret: ipn_secret,
        client_id: None,
        publishable_key: None,
        sdk_url: None,
        checkout_url: None,
        destination_policy: oxsum_core::ProviderDestinationPolicy::default(),
        rail_options: serde_json::Value::Object(rail_options),
        min_order_minor: None,
    }))
}

pub(super) fn merchant_env_configs_of() -> Result<MerchantEnvConfigs, String> {
    Ok(MerchantEnvConfigs {
        creem: mor_env_config("OXSUM_CREEM", "https://api.creem.io")?,
        dodo: mor_env_config("OXSUM_DODO", "https://live.dodopayments.com")?,
        epay: epay_env_config()?,
        nowpayments: nowpayments_env_config()?,
    })
}

/// Cross-checks `OXSUM_RAILS` (issue #619): the comma-separated deposit rails
/// the operator declares — `stripe`, `airwallex`, `hyperswitch`, `creem`,
/// `dodo`, `epay`, `nowpayments`, `x402`, `solana`, `crypto-evm` — must match
/// the rails the environment actually completes.
#[allow(clippy::too_many_arguments)]
pub(super) fn rails_intent_of(
    raw: Option<&str>,
    stripe: Option<&Stripe>,
    airwallex: Option<&Airwallex>,
    hyperswitch: Option<&Hyperswitch>,
    x402: Option<&Arc<dyn oxsum_core::RailVerifier>>,
    solana: Option<&Arc<oxsum_core::SolanaRailVerifier>>,
    evm: Option<&Arc<oxsum_core::EvmRailVerifier>>,
    extra: &MerchantEnvConfigs,
) -> Result<(), String> {
    let Some(raw) = raw else {
        return Ok(());
    };
    let configured: [(&str, &str, bool); 10] = [
        ("stripe", "OXSUM_STRIPE", stripe.is_some()),
        ("airwallex", "OXSUM_AIRWALLEX", airwallex.is_some()),
        ("hyperswitch", "OXSUM_HYPERSWITCH", hyperswitch.is_some()),
        ("creem", "OXSUM_CREEM", extra.creem.is_some()),
        ("dodo", "OXSUM_DODO", extra.dodo.is_some()),
        ("epay", "OXSUM_EPAY", extra.epay.is_some()),
        (
            "nowpayments",
            "OXSUM_NOWPAYMENTS",
            extra.nowpayments.is_some(),
        ),
        ("x402", "OXSUM_X402", x402.is_some()),
        ("solana", "OXSUM_SOLANA", solana.is_some()),
        ("crypto-evm", "OXSUM_EVM", evm.is_some()),
    ];
    let declared: Vec<&str> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    for rail in &declared {
        let Some((_, prefix, on)) = configured.iter().find(|(name, _, _)| name == rail) else {
            return Err(format!(
                "OXSUM_RAILS entry {rail:?} is not a deposit rail: \
                 expected stripe, airwallex, hyperswitch, creem, dodo, epay, nowpayments, x402, solana or crypto-evm"
            ));
        };
        if !on {
            return Err(format!(
                "OXSUM_RAILS declares {rail:?} but its {prefix} set is not complete"
            ));
        }
    }
    for (name, prefix, on) in configured {
        if on && !declared.contains(&name) {
            return Err(format!(
                "{prefix} is configured but OXSUM_RAILS does not declare {name:?} — \
                 add it to the list or remove the credentials"
            ));
        }
    }
    Ok(())
}

/// Cross-checks `OXSUM_CUSTOMER_SELF_REGISTER` (issue #619): whether the
/// deployment intends customers to register themselves once the business
/// enables open registration. `true`/`1` requires the mailer — a registration
/// that cannot send its verification mail only fails inside the request, the
/// failure shape this check exists to move to boot. `false`/`0` and absence
/// declare nothing and check nothing.
pub(super) fn self_register_intent_of(
    raw: Option<&str>,
    mailer: Option<&Mailer>,
) -> Result<(), String> {
    let Some(raw) = raw else {
        return Ok(());
    };
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" if mailer.is_none() => Err(
            "OXSUM_CUSTOMER_SELF_REGISTER=true needs the mailer — OXSUM_SMTP_URL, \
             OXSUM_MAIL_FROM and OXSUM_PUBLIC_URL — a self-registering customer \
             must receive the verification mail"
                .into(),
        ),
        "true" | "1" | "false" | "0" => Ok(()),
        other => Err(format!(
            "OXSUM_CUSTOMER_SELF_REGISTER must be true or false, got {other:?}"
        )),
    }
}

/// Parses the Turnstile pair: `OXSUM_TURNSTILE_SITE_KEY` and
/// `OXSUM_TURNSTILE_SECRET_KEY` together or not at all — a lone key is a
/// startup error, because a half-configured check only fails inside a
/// registration. `OXSUM_TURNSTILE_VERIFY_URL` overrides the siteverify
/// endpoint; nothing but a test points it anywhere else.
pub(super) fn turnstile_of() -> Result<Option<Turnstile>, String> {
    let site_key = types::var("OXSUM_TURNSTILE_SITE_KEY");
    let secret_key = types::var("OXSUM_TURNSTILE_SECRET_KEY");
    if site_key.is_none() && secret_key.is_none() {
        return Ok(None);
    }
    let (Some(site_key), Some(secret_key)) = (site_key, secret_key) else {
        return Err(
            "OXSUM_TURNSTILE_SITE_KEY and OXSUM_TURNSTILE_SECRET_KEY are set together, \
             or neither"
                .into(),
        );
    };
    let verify_url = types::var("OXSUM_TURNSTILE_VERIFY_URL")
        .unwrap_or_else(|| "https://challenges.cloudflare.com/turnstile/v0/siteverify".to_owned());
    Ok(Some(Turnstile::new(site_key, secret_key, verify_url)))
}

/// Environment credentials need explicit merchant identity and mode before
/// they can start new payments. This is a one-time bootstrap, not an override.
pub(super) fn merchant_bootstraps_of(
    stripe: Option<&Stripe>,
    airwallex: Option<&Airwallex>,
    hyperswitch: Option<&Hyperswitch>,
    extra: &MerchantEnvConfigs,
) -> Result<Vec<oxsum_core::MerchantBootstrap>, String> {
    let mut result = Vec::new();
    for (prefix, configured) in [
        ("OXSUM_STRIPE", stripe.is_some()),
        ("OXSUM_AIRWALLEX", airwallex.is_some()),
        ("OXSUM_HYPERSWITCH", hyperswitch.is_some()),
        ("OXSUM_CREEM", extra.creem.is_some()),
        ("OXSUM_DODO", extra.dodo.is_some()),
        ("OXSUM_EPAY", extra.epay.is_some()),
        ("OXSUM_NOWPAYMENTS", extra.nowpayments.is_some()),
    ] {
        let account = types::var(&format!("{prefix}_MERCHANT_ACCOUNT_ID"));
        let mode = types::var(&format!("{prefix}_MERCHANT_MODE"));
        if account.is_none() && mode.is_none() {
            continue;
        }
        if !configured {
            return Err(format!(
                "{prefix} merchant bootstrap requires rail credentials"
            ));
        }
        let (Some(account), Some(mode)) = (account, mode) else {
            return Err(format!(
                "{prefix}_MERCHANT_ACCOUNT_ID and {prefix}_MERCHANT_MODE are set together"
            ));
        };
        let mode = match mode.as_str() {
            "test" => oxsum_core::MerchantMode::Test,
            "live" => oxsum_core::MerchantMode::Live,
            _ => return Err(format!("{prefix}_MERCHANT_MODE must be test or live")),
        };
        let policy = types::var(&format!("{prefix}_MERCHANT_DESTINATION_POLICY"))
            .map(|v| {
                serde_json::from_str::<oxsum_core::ProviderDestinationPolicy>(&v)
                    .map_err(|_| format!("{prefix}_MERCHANT_DESTINATION_POLICY is invalid"))
            })
            .transpose()?
            .unwrap_or_default();
        let bootstrap = match prefix {
            "OXSUM_STRIPE" => stripe.map(|s| s.merchant_bootstrap(account, mode, policy)),
            "OXSUM_AIRWALLEX" => airwallex.map(|s| s.merchant_bootstrap(account, mode, policy)),
            "OXSUM_HYPERSWITCH" => hyperswitch.map(|s| s.merchant_bootstrap(account, mode, policy)),
            "OXSUM_CREEM" => extra.creem.as_ref().map(|c| {
                let mut config = c.clone();
                config.destination_policy = policy;
                oxsum_core::MerchantBootstrap {
                    rail: oxsum_core::MerchantRail::Creem,
                    mode,
                    account_id: account,
                    config,
                }
            }),
            "OXSUM_DODO" => extra.dodo.as_ref().map(|c| {
                let mut config = c.clone();
                config.destination_policy = policy;
                oxsum_core::MerchantBootstrap {
                    rail: oxsum_core::MerchantRail::Dodo,
                    mode,
                    account_id: account,
                    config,
                }
            }),
            "OXSUM_EPAY" => extra.epay.as_ref().map(|c| {
                let mut config = c.clone();
                config.destination_policy = policy;
                oxsum_core::MerchantBootstrap {
                    rail: oxsum_core::MerchantRail::Epay,
                    mode,
                    account_id: account,
                    config,
                }
            }),
            _ => extra.nowpayments.as_ref().map(|c| {
                let mut config = c.clone();
                config.destination_policy = policy;
                oxsum_core::MerchantBootstrap {
                    rail: oxsum_core::MerchantRail::Nowpayments,
                    mode,
                    account_id: account,
                    config,
                }
            }),
        };
        if let Some(bootstrap) = bootstrap {
            result.push(bootstrap);
        }
    }
    Ok(result)
}
