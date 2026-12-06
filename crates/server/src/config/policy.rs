//! Policy for config.
use super::types;
use super::types::{Branding, RateLimitBackend};
use oxsum_core::SecretKey;
use std::sync::Arc;
use std::time::Duration;

/// Parses `OXSUM_UPSTREAM_PRICE_SYNC`: whether the `SYNC_UPSTREAM_PRICES`
/// periodic job probes each channel's live catalog for drift (issue #222).
///
/// `true`/`1` enable it, `false`/`0` (and absence) leave the stored upstream
/// rates unprobed — the default, matching the other opt-in switches. Anything
/// else refuses to start rather than guess.
pub(super) fn upstream_price_sync_of(raw: String) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        other => Err(format!(
            "OXSUM_UPSTREAM_PRICE_SYNC must be true or false, got {other:?}"
        )),
    }
}

/// Parses `OXSUM_EVIDENCE_UPSTREAM_COST` (issue #616): whether evidence
/// bundles export `upstreamCostMinor` on usage records. `true`/`1` opt in;
/// `false`/`0`/absent keep the platform's supplier cost redacted — the
/// default. Anything else refuses to start rather than guess.
pub(super) fn evidence_upstream_cost_of() -> Result<bool, String> {
    types::var("OXSUM_EVIDENCE_UPSTREAM_COST")
        .map(|raw| match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Ok(true),
            "false" | "0" => Ok(false),
            other => Err(format!(
                "OXSUM_EVIDENCE_UPSTREAM_COST must be true or false, got {other:?}"
            )),
        })
        .transpose()
        .map(|opt| opt.unwrap_or(false))
}

/// Parses `OXSUM_RATE_LIMIT_BACKEND` (issue #498) — `memory`/`postgres`, absent
/// meaning `memory` so the single-binary story is unchanged.
pub(super) fn rate_limit_backend_of() -> Result<RateLimitBackend, String> {
    types::var("OXSUM_RATE_LIMIT_BACKEND")
        .map(|raw| RateLimitBackend::parse(&raw))
        .transpose()
        .map(|opt| opt.unwrap_or_default())
}

/// Parses the provider the `upstream-bill-sync` job reconciles through (issue
/// #283). `OXSUM_UPSTREAM_BILL_SYNC` is the gate — `true`/`1` mounts the OpenAI
/// Costs implementation, `false`/`0`/absent schedules no bill pass — and the
/// whole thing needs `OXSUM_SECRET_KEY`, because `billable_channels` unseals
/// every channel's `bill_key_sealed` under it before the provider is asked.
/// Enabling without a sealing key is a startup error, the same shape
/// `OXSUM_UPSTREAM_PRICE_SYNC` takes: a half-configured pass only fails at the
/// first fetch, inside the worker.
pub(super) fn bill_provider_of(
    secret: Option<&SecretKey>,
) -> Result<Option<Arc<dyn oxsum_core::UpstreamBillProvider>>, String> {
    let enabled = types::var("OXSUM_UPSTREAM_BILL_SYNC")
        .map(|raw| match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Ok(true),
            "false" | "0" => Ok(false),
            other => Err(format!(
                "OXSUM_UPSTREAM_BILL_SYNC must be true or false, got {other:?}"
            )),
        })
        .transpose()?
        .unwrap_or(false);
    if !enabled {
        return Ok(None);
    }
    if secret.is_none() {
        return Err(
            "OXSUM_UPSTREAM_BILL_SYNC needs OXSUM_SECRET_KEY — billable_channels \
             unseals every channel's bill_key_sealed under it"
                .into(),
        );
    }
    Ok(Some(Arc::new(
        oxsum_integrations::bill_providers::CompositeBillProvider::new(vec![
            Arc::new(oxsum_integrations::openai_costs::OpenAiBillProvider::new(
                oxsum_integrations::provider_http::ProviderHttp::default(),
            )),
            Arc::new(
                oxsum_integrations::anthropic_costs::AnthropicBillProvider::new(
                    oxsum_integrations::provider_http::ProviderHttp::default(),
                ),
            ),
        ]),
    )))
}

/// Parses the deployment-wide display currency (issue #257):
/// `OXSUM_DISPLAY_CURRENCY` (a three-letter code) plus
/// `OXSUM_DISPLAY_RATE_PER_CREDIT` (a decimal literal — what one credit
/// renders as in that unit) and the optional `OXSUM_DISPLAY_DECIMALS`
/// (default 2). Either both of the first two are set, or neither: a rate
/// without a unit and a unit without a rate are both half-configured.
pub(super) fn display_currency_of() -> Result<Option<oxsum_core::Display>, String> {
    let code = types::var("OXSUM_DISPLAY_CURRENCY");
    let rate = types::var("OXSUM_DISPLAY_RATE_PER_CREDIT");
    let decimals = types::var("OXSUM_DISPLAY_DECIMALS")
        .map(|raw| {
            raw.trim()
                .parse::<u8>()
                .map_err(|_| format!("OXSUM_DISPLAY_DECIMALS must be a small integer, got {raw:?}"))
        })
        .transpose()?
        .unwrap_or(2);
    oxsum_core::display_currency(code.as_deref(), rate.as_deref(), decimals)
        .map_err(|error| format!("OXSUM_DISPLAY_CURRENCY / OXSUM_DISPLAY_RATE_PER_CREDIT: {error}"))
}

/// Parses the `OXSUM_BUSINESS_NAME` / `OXSUM_BRAND_*` set (issue #614, T23).
/// Each field is independently optional — a deployment dresses the surfaces it
/// cares about and leaves the rest at the compiled-in default. The accent is
/// validated as `#rrggbb` so a typo fails at startup, not as a broken CSS
/// custom property on every page.
pub(super) fn branding_of() -> Result<Branding, String> {
    let name = types::var("OXSUM_BUSINESS_NAME").unwrap_or_else(|| "oxsum".to_owned());
    if name.chars().count() > 80 {
        return Err(format!(
            "OXSUM_BUSINESS_NAME must be at most 80 characters, got {name:?}"
        ));
    }
    let logo_url = types::var("OXSUM_BRAND_LOGO_URL");
    let accent_color = types::var("OXSUM_BRAND_ACCENT_COLOR")
        .map(|raw| {
            let ok = raw.len() == 7
                && raw.starts_with('#')
                && raw[1..].chars().all(|c| c.is_ascii_hexdigit());
            if ok { Ok(raw) } else { Err(raw) }
        })
        .transpose()
        .map_err(|raw| format!("OXSUM_BRAND_ACCENT_COLOR must be a #rrggbb color, got {raw:?}"))?;
    Branding {
        name,
        logo_url,
        accent_color,
        contact_email: None,
        help_url: None,
        public_catalog_enabled: false,
    }
    .validated()
    .map_err(|error| error.to_string())
}

/// Parses one `OXSUM_RETENTION_*` variable: a positive day count — `0` would
/// erase history the retention spec calls permanent.
pub(super) fn retention_days(name: &str) -> Result<Option<i64>, String> {
    types::var(name)
        .map(|raw| {
            raw.trim()
                .parse::<i64>()
                .ok()
                .filter(|days| *days > 0)
                .ok_or_else(|| format!("{name} must be a positive number of days, got {raw:?}"))
        })
        .transpose()
}

/// Parses `OXSUM_SIGNUP_BONUS_MINOR`: the credits a new organization starts with, in minor
/// units.
///
/// A non-negative integer, and absent or `0` grants nothing — the default keeps registration
/// from touching the ledger at all. A negative or unparsable value refuses to start rather
/// than quietly grant or charge the wrong thing.
pub(super) fn signup_bonus_of(raw: String) -> Result<i64, String> {
    match raw.trim().parse::<i64>() {
        Ok(minor) if minor >= 0 => Ok(minor),
        _ => Err(format!(
            "OXSUM_SIGNUP_BONUS_MINOR must be a non-negative integer of minor units, got {raw:?}"
        )),
    }
}

/// Parses `OXSUM_HOLD_TIMEOUT`: how long a hold may sit unsettled before the background sweeper
/// releases it.
///
/// A number with an `s`, `m` or `h` suffix, or a bare number of seconds. Refused at startup when
/// it does not parse or is below a minute: a timeout that short stops being a crash
/// backstop and starts racing legitimate requests — including the classic `30s`-for-`30m` typo —
/// so the server does not start rather than sweep with a timeout it had to guess.
pub(super) fn hold_timeout_of(raw: String) -> Result<Duration, String> {
    /// Below a minute the timeout is a hazard rather than a backstop (docs/product.md: it must
    /// exceed the longest possible single request).
    const MIN_HOLD_TIMEOUT: Duration = Duration::from_secs(60);
    let text = raw.trim();
    let (number, factor) = match text.strip_suffix(['s', 'm', 'h']) {
        Some(number) => {
            let factor = match text.chars().last() {
                Some('s') => 1,
                Some('m') => 60,
                Some('h') => 3600,
                _ => unreachable!("the suffix was just stripped"),
            };
            (number, factor)
        }
        None => (text, 1),
    };
    let seconds: u64 = number.parse().map_err(|_| {
        format!("OXSUM_HOLD_TIMEOUT must be a number of seconds with an optional s/m/h suffix, got {raw:?}")
    })?;
    let timeout = seconds
        .checked_mul(factor)
        .map(Duration::from_secs)
        .filter(|timeout| !timeout.is_zero())
        .ok_or_else(|| format!("OXSUM_HOLD_TIMEOUT must be a positive duration, got {raw:?}"))?;
    if timeout < MIN_HOLD_TIMEOUT {
        return Err(format!(
            "OXSUM_HOLD_TIMEOUT must be at least {} seconds, got {raw:?}",
            MIN_HOLD_TIMEOUT.as_secs()
        ));
    }
    Ok(timeout)
}

/// Parses `OXSUM_PRICING_PRESET_URL`: optional allowlisted feed URL for
/// operator-triggered official pricing preset preview fetches.
pub(super) fn pricing_preset_url_of() -> Result<Option<String>, String> {
    let Some(raw) = types::var("OXSUM_PRICING_PRESET_URL") else {
        return Ok(None);
    };
    let parsed = reqwest::Url::parse(&raw)
        .map_err(|_| format!("OXSUM_PRICING_PRESET_URL must be an http(s) URL, got {raw:?}"))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
    {
        return Err(format!(
            "OXSUM_PRICING_PRESET_URL must be an http(s) URL without credentials or fragment, got {raw:?}"
        ));
    }
    Ok(Some(raw))
}

/// Parses `OXSUM_GATEWAY_PUBLIC_URL`: optional public origin advertised by
/// `GET /api/v1/gateway/connect-info` for one-click client configuration.
pub(super) fn gateway_public_url_of() -> Result<Option<String>, String> {
    let Some(raw) = types::var("OXSUM_GATEWAY_PUBLIC_URL") else {
        return Ok(None);
    };
    let parsed = reqwest::Url::parse(&raw)
        .map_err(|_| format!("OXSUM_GATEWAY_PUBLIC_URL must be an http(s) URL, got {raw:?}"))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
    {
        return Err(format!(
            "OXSUM_GATEWAY_PUBLIC_URL must be an http(s) URL without credentials or fragment, got {raw:?}"
        ));
    }
    Ok(Some(raw.trim_end_matches('/').to_owned()))
}
