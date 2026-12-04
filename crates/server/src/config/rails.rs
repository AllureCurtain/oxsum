//! Rails for config.

use super::types;
use crate::airwallex::Airwallex;
use crate::antibot::Turnstile;
use crate::hyperswitch::Hyperswitch;
use crate::mail::Mailer;
use crate::stripe::Stripe;
use std::sync::Arc;

/// Cross-checks `OXSUM_RAILS` (issue #619): the comma-separated deposit rails
/// the operator declares — `stripe`, `airwallex`, `hyperswitch`, `x402` — must
/// match the rails the environment actually completes. Naming a rail whose
/// `OXSUM_<RAIL>_*` set is absent or partial fails the boot with the rail
/// named, and *configuring* a rail the list omits also fails: a rail that is
/// on without the operator meaning it is the worse half of the same
/// contradiction. `None` means no declaration — every configured rail stands,
/// the single-binary default.
pub(super) fn rails_intent_of(
    raw: Option<&str>,
    stripe: Option<&Stripe>,
    airwallex: Option<&Airwallex>,
    hyperswitch: Option<&Hyperswitch>,
    x402: Option<&Arc<dyn oxsum_core::RailVerifier>>,
    solana: Option<&Arc<oxsum_core::SolanaRailVerifier>>,
) -> Result<(), String> {
    let Some(raw) = raw else {
        return Ok(());
    };
    let configured: [(&str, bool); 5] = [
        ("stripe", stripe.is_some()),
        ("airwallex", airwallex.is_some()),
        ("hyperswitch", hyperswitch.is_some()),
        ("x402", x402.is_some()),
        ("solana", solana.is_some()),
    ];
    let declared: Vec<&str> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    for rail in &declared {
        let Some((_, on)) = configured.iter().find(|(name, _)| name == rail) else {
            return Err(format!(
                "OXSUM_RAILS entry {rail:?} is not a deposit rail: \
                 expected stripe, airwallex, hyperswitch, x402 or solana"
            ));
        };
        if !on {
            return Err(format!(
                "OXSUM_RAILS declares {rail:?} but its OXSUM_{} set is not complete",
                rail.to_uppercase()
            ));
        }
    }
    for (name, on) in configured {
        if on && !declared.contains(&name) {
            return Err(format!(
                "OXSUM_{} is configured but OXSUM_RAILS does not declare {name:?} — \
                 add it to the list or remove the credentials",
                name.to_uppercase()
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
) -> Result<Vec<oxsum_core::MerchantBootstrap>, String> {
    let mut result = Vec::new();
    for (prefix, configured) in [
        ("OXSUM_STRIPE", stripe.is_some()),
        ("OXSUM_AIRWALLEX", airwallex.is_some()),
        ("OXSUM_HYPERSWITCH", hyperswitch.is_some()),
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
            _ => hyperswitch.map(|s| s.merchant_bootstrap(account, mode, policy)),
        };
        if let Some(bootstrap) = bootstrap {
            result.push(bootstrap);
        }
    }
    Ok(result)
}
