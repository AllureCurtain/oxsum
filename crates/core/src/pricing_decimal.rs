//! Exact integer-only decimal parsing and basis-point markup derivation.
//!
//! Money and pricing rates never touch floating point. Human-friendly
//! `"2.50"` USD-per-1M-token strings parse into integer minor units
//! (`1 credit = 1_000_000`), and bulk sale-book derivations scale rates by
//! integer basis points (`10_000` = `1.00x`).

use crate::{Price, PriceRule, PriceSet, SalePrice, WalletError};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Minor units in one credit (`1 credit = 1_000_000`).
const MINOR_PER_CREDIT: i64 = 1_000_000;
/// Basis points representing `1.00x` (`100%`).
pub const BPS_SCALE: i64 = 10_000;
/// Maximum allowed markup multiplier in basis points (`100.00x`).
pub const MAX_MARKUP_BPS: i64 = 1_000_000;

/// Rounding policy applied when scaling supplier/preset prices by `markup_bps`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MarkupRoundingMode {
    /// Round upward so a markup never loses fractional minor units (default).
    #[default]
    Ceil,
    /// Round downward toward zero.
    Floor,
    /// Round half-up (`>= 0.5` rounds up).
    HalfUp,
}

/// Parses an unsigned ASCII decimal USD/credit amount with up to 6 decimal
/// places into integer minor units (`1 credit = 1_000_000`).
///
/// # Errors
///
/// Refuses whitespace, signs, currency symbols, scientific notation, empty
/// components, more than 6 fractional digits, or `i64` overflow.
pub fn parse_usd_per_million_to_minor(input: &str) -> Result<i64, WalletError> {
    if input.is_empty() || !input.is_ascii() {
        return Err(WalletError::InvalidInput(
            "decimal price must be a non-empty ASCII decimal string".into(),
        ));
    }
    if input.bytes().any(|b| !b.is_ascii_digit() && b != b'.') {
        return Err(WalletError::InvalidInput(
            "decimal price may contain only ASCII digits and at most one decimal point".into(),
        ));
    }
    let mut parts = input.split('.');
    let whole_str = parts.next().unwrap_or("");
    let frac_str = parts.next();
    if parts.next().is_some() || whole_str.is_empty() {
        return Err(WalletError::InvalidInput(
            "decimal price has an invalid format".into(),
        ));
    }
    let whole: i64 = whole_str
        .parse()
        .map_err(|_| WalletError::InvalidInput("decimal price whole part overflows i64".into()))?;
    let frac: i64 = match frac_str {
        None => 0,
        Some(f) if f.is_empty() || f.len() > 6 => {
            return Err(WalletError::InvalidInput(
                "decimal price fractional part must have 1 to 6 digits".into(),
            ));
        }
        Some(f) => {
            let parsed: i64 = f.parse().map_err(|_| {
                WalletError::InvalidInput("decimal price fractional part is invalid".into())
            })?;
            let scale = 10_i64.pow(6 - f.len() as u32);
            parsed.checked_mul(scale).ok_or_else(|| {
                WalletError::InvalidInput("decimal price fractional part overflows".into())
            })?
        }
    };
    whole
        .checked_mul(MINOR_PER_CREDIT)
        .and_then(|w| w.checked_add(frac))
        .ok_or_else(|| WalletError::InvalidInput("decimal price overflows i64 minor units".into()))
}

/// Formats non-negative minor units (`1 credit = 1_000_000`) as a decimal string
/// with at least 2 fractional digits and no trailing zeros beyond 2 decimals.
#[must_use]
pub fn format_minor_as_usd_per_million(minor: i64) -> String {
    if minor < 0 {
        return format!(
            "-{}",
            format_minor_as_usd_per_million(minor.saturating_neg())
        );
    }
    let whole = minor / MINOR_PER_CREDIT;
    let frac = minor % MINOR_PER_CREDIT;
    let padded = format!("{frac:06}");
    let trimmed = padded.trim_end_matches('0');
    let decimals = if trimmed.len() < 2 {
        &padded[..2]
    } else {
        trimmed
    };
    format!("{whole}.{decimals}")
}

/// Scales a non-negative integer rate by `markup_bps` (`10_000` = `1.00x`).
///
/// # Errors
///
/// Refuses negative `base_minor`, `markup_bps` outside `1..=1_000_000`, or
/// `i64` overflow.
pub fn apply_markup_bps(
    base_minor: i64,
    markup_bps: i64,
    rounding: MarkupRoundingMode,
) -> Result<i64, WalletError> {
    if base_minor < 0 {
        return Err(WalletError::InvalidInput(
            "base price cannot be negative".into(),
        ));
    }
    if !(1..=MAX_MARKUP_BPS).contains(&markup_bps) {
        return Err(WalletError::InvalidInput(
            "markupBps must be between 1 and 1000000".into(),
        ));
    }
    let product = i128::from(base_minor)
        .checked_mul(i128::from(markup_bps))
        .ok_or_else(|| WalletError::InvalidInput("scaled price overflow".into()))?;
    let scale = i128::from(BPS_SCALE);
    let scaled = match rounding {
        MarkupRoundingMode::Ceil => (product + (scale - 1)) / scale,
        MarkupRoundingMode::Floor => product / scale,
        MarkupRoundingMode::HalfUp => (product + (scale / 2)) / scale,
    };
    i64::try_from(scaled)
        .map_err(|_| WalletError::InvalidInput("scaled price overflows i64 minor units".into()))
}

fn scale_opt(
    value: Option<i64>,
    markup_bps: i64,
    rounding: MarkupRoundingMode,
) -> Result<Option<i64>, WalletError> {
    value
        .map(|v| apply_markup_bps(v, markup_bps, rounding))
        .transpose()
}

/// Extracts a pure customer-side [`Price`] from a channel/preset price: uses
/// the explicit `upstream` block when present (falling back to the base rates
/// for dimensions not itemized in `upstream` only when `upstream` itself is
/// absent), and strips all supplier cost blocks.
#[must_use]
pub fn supplier_base_price(price: &Price) -> Price {
    let mut base = price.clone();
    if let Some(up) = &price.upstream {
        base.input_price_per_million = up.input_price_per_million.unwrap_or(0);
        base.output_price_per_million = up.output_price_per_million.unwrap_or(0);
        base.cache_read_price_per_million = up.cache_read_price_per_million;
        base.cache_write_5m_price_per_million = up.cache_write_5m_price_per_million;
        base.cache_write_1h_price_per_million = up.cache_write_1h_price_per_million;
        base.reasoning_price_per_million = up.reasoning_price_per_million;
        base.cost_per_request = up.cost_per_request;
    }
    base.upstream = None;
    for rule in &mut base.rules {
        if let Some(up) = &rule.price.upstream {
            rule.price.input_price_per_million = up.input_price_per_million.unwrap_or(0);
            rule.price.output_price_per_million = up.output_price_per_million.unwrap_or(0);
            rule.price.cache_read_price_per_million = up.cache_read_price_per_million;
            rule.price.cache_write_5m_price_per_million = up.cache_write_5m_price_per_million;
            rule.price.cache_write_1h_price_per_million = up.cache_write_1h_price_per_million;
            rule.price.reasoning_price_per_million = up.reasoning_price_per_million;
            rule.price.cost_per_request = up.cost_per_request;
        }
        rule.price.upstream = None;
    }
    base
}

/// Derives validated [`SalePrice`] terms from a base [`Price`] scaled by
/// `markup_bps`, stripping any supplier `upstream` blocks.
///
/// # Errors
///
/// Refuses invalid `markup_bps`, overflow, or derived terms that fail
/// [`SalePrice::try_new`].
pub fn derive_sale_price(
    base: &Price,
    markup_bps: i64,
    rounding: MarkupRoundingMode,
) -> Result<SalePrice, WalletError> {
    let mut rules = Vec::with_capacity(base.rules.len());
    for rule in &base.rules {
        rules.push(PriceRule {
            cond: rule.cond.clone(),
            price: PriceSet {
                input_price_per_million: apply_markup_bps(
                    rule.price.input_price_per_million,
                    markup_bps,
                    rounding,
                )?,
                output_price_per_million: apply_markup_bps(
                    rule.price.output_price_per_million,
                    markup_bps,
                    rounding,
                )?,
                max_output_tokens: rule.price.max_output_tokens,
                cache_read_price_per_million: scale_opt(
                    rule.price.cache_read_price_per_million,
                    markup_bps,
                    rounding,
                )?,
                cache_write_5m_price_per_million: scale_opt(
                    rule.price.cache_write_5m_price_per_million,
                    markup_bps,
                    rounding,
                )?,
                cache_write_1h_price_per_million: scale_opt(
                    rule.price.cache_write_1h_price_per_million,
                    markup_bps,
                    rounding,
                )?,
                reasoning_price_per_million: scale_opt(
                    rule.price.reasoning_price_per_million,
                    markup_bps,
                    rounding,
                )?,
                cost_per_request: scale_opt(rule.price.cost_per_request, markup_bps, rounding)?,
                upstream: None,
            },
        });
    }
    let derived = Price {
        input_price_per_million: apply_markup_bps(
            base.input_price_per_million,
            markup_bps,
            rounding,
        )?,
        output_price_per_million: apply_markup_bps(
            base.output_price_per_million,
            markup_bps,
            rounding,
        )?,
        max_output_tokens: base.max_output_tokens,
        cache_read_price_per_million: scale_opt(
            base.cache_read_price_per_million,
            markup_bps,
            rounding,
        )?,
        cache_write_5m_price_per_million: scale_opt(
            base.cache_write_5m_price_per_million,
            markup_bps,
            rounding,
        )?,
        cache_write_1h_price_per_million: scale_opt(
            base.cache_write_1h_price_per_million,
            markup_bps,
            rounding,
        )?,
        reasoning_price_per_million: scale_opt(
            base.reasoning_price_per_million,
            markup_bps,
            rounding,
        )?,
        cost_per_request: scale_opt(base.cost_per_request, markup_bps, rounding)?,
        upstream: None,
        mode: base.mode,
        media: base.media.clone(),
        rules,
    };
    SalePrice::try_new(derived)
}

/// Computes exact integer gross margin in basis points (`(sale - base) / sale * 10_000`)
/// over the primary input rate, or `None` when `sale_rate <= 0`.
#[must_use]
pub fn estimated_margin_bps(base_rate: i64, sale_rate: i64) -> Option<i64> {
    if sale_rate <= 0 {
        return None;
    }
    let margin = (i128::from(sale_rate) - i128::from(base_rate))
        .checked_mul(i128::from(BPS_SCALE))?
        / i128::from(sale_rate);
    i64::try_from(margin).ok()
}

/// Resolves optional human-friendly `*UsdPerMillion` / `costPerRequestUsd` fields
/// inside a price JSON object into exact integer minor-unit fields before `Price`
/// deserialization. Disagreements when both forms are present are rejected.
pub(crate) fn normalize_price_json_decimals(map: &mut Map<String, Value>) -> Result<(), String> {
    const PAIRS: [(&str, &str); 7] = [
        ("inputPricePerMillion", "inputUsdPerMillion"),
        ("outputPricePerMillion", "outputUsdPerMillion"),
        ("cacheReadPricePerMillion", "cacheReadUsdPerMillion"),
        ("cacheWrite5mPricePerMillion", "cacheWrite5mUsdPerMillion"),
        ("cacheWrite1hPricePerMillion", "cacheWrite1hUsdPerMillion"),
        ("reasoningPricePerMillion", "reasoningUsdPerMillion"),
        ("costPerRequest", "costPerRequestUsd"),
    ];
    for (int_key, dec_key) in PAIRS {
        let Some(raw) = map.remove(dec_key) else {
            continue;
        };
        let dec_str = raw
            .as_str()
            .ok_or_else(|| format!("{dec_key} must be a decimal string"))?;
        let minor =
            parse_usd_per_million_to_minor(dec_str).map_err(|e| format!("{dec_key}: {e}"))?;
        if let Some(existing) = map.get(int_key) {
            let existing_i64 = existing
                .as_i64()
                .ok_or_else(|| format!("{int_key} must be an integer"))?;
            if existing_i64 != minor {
                return Err(format!(
                    "{int_key} ({existing_i64}) disagrees with {dec_key} ({dec_str})"
                ));
            }
        } else {
            map.insert(int_key.into(), Value::Number(minor.into()));
        }
    }
    if let Some(Value::Object(up)) = map.get_mut("upstream") {
        normalize_price_json_decimals(up)?;
    }
    if let Some(Value::Array(rules)) = map.get_mut("rules") {
        for rule in rules {
            if let Some(rule_obj) = rule.as_object_mut()
                && let Some(Value::Object(price_obj)) = rule_obj.get_mut("price")
            {
                normalize_price_json_decimals(price_obj)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BillingMode;

    #[test]
    fn parses_strict_decimal_strings() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(parse_usd_per_million_to_minor("0")?, 0);
        assert_eq!(parse_usd_per_million_to_minor("2.5")?, 2_500_000);
        assert_eq!(parse_usd_per_million_to_minor("0.075")?, 75_000);
        assert_eq!(parse_usd_per_million_to_minor("15.00")?, 15_000_000);
        assert_eq!(parse_usd_per_million_to_minor("0.000001")?, 1);
        for bad in [
            "",
            "-1",
            "+1",
            "$2.50",
            " 1.0",
            "1.0 ",
            "1e3",
            ".5",
            "1.",
            "0.1234567",
            "abc",
            "99999999999999",
        ] {
            assert!(
                parse_usd_per_million_to_minor(bad).is_err(),
                "expected error for {bad:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn formats_minor_units_without_floats() {
        assert_eq!(format_minor_as_usd_per_million(0), "0.00");
        assert_eq!(format_minor_as_usd_per_million(2_500_000), "2.50");
        assert_eq!(format_minor_as_usd_per_million(75_000), "0.075");
        assert_eq!(format_minor_as_usd_per_million(1), "0.000001");
    }

    #[test]
    fn scales_markup_with_exact_integer_rounding() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(apply_markup_bps(1, 12_000, MarkupRoundingMode::Ceil)?, 2);
        assert_eq!(apply_markup_bps(1, 12_000, MarkupRoundingMode::Floor)?, 1);
        assert_eq!(apply_markup_bps(1, 15_000, MarkupRoundingMode::HalfUp)?, 2);
        assert_eq!(apply_markup_bps(1, 14_999, MarkupRoundingMode::HalfUp)?, 1);
        assert_eq!(
            apply_markup_bps(2_500_000, 12_000, MarkupRoundingMode::Ceil)?,
            3_000_000
        );
        assert!(apply_markup_bps(100, 0, MarkupRoundingMode::Ceil).is_err());
        assert!(apply_markup_bps(-1, 10_000, MarkupRoundingMode::Ceil).is_err());
        assert!(apply_markup_bps(i64::MAX, 20_000, MarkupRoundingMode::Ceil).is_err());
        Ok(())
    }

    #[test]
    fn margin_bps_computes_exact_integer_ratio() {
        assert_eq!(estimated_margin_bps(2_000_000, 2_500_000), Some(2000));
        assert_eq!(estimated_margin_bps(3_000_000, 2_500_000), Some(-2000));
        assert_eq!(estimated_margin_bps(100, 0), None);
    }

    #[test]
    fn derive_sale_price_strips_upstream() -> Result<(), Box<dyn std::error::Error>> {
        let base = Price {
            input_price_per_million: 1_000_000,
            output_price_per_million: 2_000_000,
            max_output_tokens: 4096,
            cache_read_price_per_million: Some(250_000),
            cache_write_5m_price_per_million: None,
            cache_write_1h_price_per_million: None,
            reasoning_price_per_million: None,
            cost_per_request: None,
            upstream: Some(crate::UpstreamPrices {
                input_price_per_million: Some(1_000_000),
                ..Default::default()
            }),
            mode: BillingMode::Chat,
            media: None,
            rules: Vec::new(),
        };
        let derived = derive_sale_price(&base, 12_000, MarkupRoundingMode::Ceil)?;
        assert_eq!(derived.price().input_price_per_million, 1_200_000);
        assert_eq!(derived.price().output_price_per_million, 2_400_000);
        assert_eq!(derived.price().cache_read_price_per_million, Some(300_000));
        assert!(derived.price().upstream.is_none());
        Ok(())
    }
}
