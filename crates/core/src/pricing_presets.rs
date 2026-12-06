//! Embedded official model pricing presets and safe remote feed diffing.
//!
//! Presets use exact integer minor units (`1 credit = 1_000_000`) and are
//! validated with [`Price::validate`] before surfacing to operators. Remote
//! feed previews never mutate database state automatically.

use crate::{BillingMode, Price, WalletError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;

const EMBEDDED_PRESETS_JSON: &str = include_str!("../assets/model_pricing_presets.json");

/// One embedded or fetched official model pricing preset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PricingPreset {
    /// Upstream family label (`openai`, `anthropic`, `gemini`, `deepseek`, `bedrock`, `vertex`, `azure`).
    pub provider: String,
    /// Canonical model identifier.
    pub model: String,
    /// Billing surface mode (`chat`, `embeddings`, `rerank`, `event`).
    pub billing_mode: BillingMode,
    /// Descriptive capability tags (`text`, `tools`, `vision`, `audio`, `image`, `cache`, `reasoning`, `embeddings`).
    pub modalities: Vec<String>,
    /// Validated integer pricing rates.
    pub price: Price,
    /// Public documentation URL where the rates were sourced.
    pub source_url: String,
    /// ISO date (`YYYY-MM-DD`) of the preset snapshot.
    pub updated_at: String,
}

/// Field-level difference preview between an embedded preset and an incoming preset feed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PricingPresetDiff {
    /// Preset provider family.
    pub provider: String,
    /// Model identifier.
    pub model: String,
    /// Whether this model is `added` or `updated` relative to the built-in catalog.
    pub change: String,
    /// Built-in preset price, when updating an existing model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_price: Option<Price>,
    /// Proposed preset from the fetched feed.
    pub proposed: PricingPreset,
}

/// Summary returned by previewing a fetched official pricing preset feed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PricingPresetFetchPreview {
    /// Total valid presets parsed from the feed.
    pub total_presets: usize,
    /// Count of presets identical to the embedded catalog.
    pub unchanged_count: usize,
    /// Added or changed presets for operator review.
    pub diffs: Vec<PricingPresetDiff>,
}

static PRESETS: OnceLock<Vec<PricingPreset>> = OnceLock::new();

#[allow(clippy::expect_used)] // Static embedded JSON verified by unit tests.
fn embedded_presets() -> &'static [PricingPreset] {
    PRESETS.get_or_init(|| {
        let parsed: Vec<PricingPreset> = serde_json::from_str(EMBEDDED_PRESETS_JSON)
            .expect("embedded model_pricing_presets.json must deserialize");
        for preset in &parsed {
            preset
                .price
                .validate()
                .expect("embedded pricing preset must pass Price::validate");
        }
        parsed
    })
}

/// Lists built-in pricing presets, optionally filtered by `provider`
/// (case-insensitive exact match) and substring `query` against `model` or `provider`.
#[must_use]
pub fn list_presets(provider: Option<&str>, query: Option<&str>) -> Vec<PricingPreset> {
    let provider_filter = provider.map(str::trim).filter(|s| !s.is_empty());
    let query_filter = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    embedded_presets()
        .iter()
        .filter(|p| {
            provider_filter.is_none_or(|prov| p.provider.eq_ignore_ascii_case(prov))
                && query_filter.as_deref().is_none_or(|q| {
                    p.model.to_ascii_lowercase().contains(q)
                        || p.provider.to_ascii_lowercase().contains(q)
                })
        })
        .cloned()
        .collect()
}

/// Finds a built-in pricing preset by exact model identifier.
#[must_use]
pub fn find_preset(model: &str) -> Option<PricingPreset> {
    let trimmed = model.trim();
    embedded_presets()
        .iter()
        .find(|p| p.model == trimmed)
        .cloned()
}

/// Strictly validates a fetched JSON preset feed against `Price::validate` and
/// returns a read-only diff preview relative to the embedded presets.
///
/// # Errors
///
/// Refuses malformed JSON, empty feeds, duplicate model names, or any preset
/// failing [`Price::validate`].
pub fn preview_fetched_presets(raw_json: &[u8]) -> Result<PricingPresetFetchPreview, WalletError> {
    let incoming: Vec<PricingPreset> = serde_json::from_slice(raw_json)
        .map_err(|e| WalletError::InvalidInput(format!("invalid pricing preset feed JSON: {e}")))?;
    if incoming.is_empty() || incoming.len() > 500 {
        return Err(WalletError::InvalidInput(
            "pricing preset feed must contain 1 to 500 models".into(),
        ));
    }
    let current_map: BTreeMap<&str, &PricingPreset> = embedded_presets()
        .iter()
        .map(|p| (p.model.as_str(), p))
        .collect();
    let mut seen = BTreeMap::new();
    let mut unchanged_count = 0usize;
    let mut diffs = Vec::new();
    for preset in incoming {
        if preset.provider.trim().is_empty() || preset.model.trim().is_empty() {
            return Err(WalletError::InvalidInput(
                "preset provider and model cannot be empty".into(),
            ));
        }
        if preset.billing_mode != preset.price.mode {
            return Err(WalletError::InvalidInput(format!(
                "preset {} billingMode disagrees with price.mode",
                preset.model
            )));
        }
        preset
            .price
            .validate()
            .map_err(|e| WalletError::InvalidInput(format!("preset {}: {e}", preset.model)))?;
        if seen.insert(preset.model.clone(), ()).is_some() {
            return Err(WalletError::InvalidInput(format!(
                "duplicate preset model {}",
                preset.model
            )));
        }
        match current_map.get(preset.model.as_str()) {
            None => diffs.push(PricingPresetDiff {
                provider: preset.provider.clone(),
                model: preset.model.clone(),
                change: "added".into(),
                current_price: None,
                proposed: preset,
            }),
            Some(existing) if existing.price == preset.price => {
                unchanged_count += 1;
            }
            Some(existing) => diffs.push(PricingPresetDiff {
                provider: preset.provider.clone(),
                model: preset.model.clone(),
                change: "updated".into(),
                current_price: Some(existing.price.clone()),
                proposed: preset,
            }),
        }
    }
    Ok(PricingPresetFetchPreview {
        total_presets: seen.len(),
        unchanged_count,
        diffs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_presets_validate_and_filter() -> Result<(), Box<dyn std::error::Error>> {
        let all = list_presets(None, None);
        assert!(all.len() >= 20);
        for p in &all {
            assert_eq!(p.billing_mode, p.price.mode);
            p.price.validate()?;
        }
        assert!(find_preset("gpt-4o").is_some());
        assert!(find_preset("claude-sonnet-4-5").is_some());
        assert!(find_preset("gemini-2.5-pro").is_some());
        let anthropic = list_presets(Some("Anthropic"), None);
        assert!(!anthropic.is_empty());
        assert!(anthropic.iter().all(|p| p.provider == "anthropic"));
        let searched = list_presets(None, Some("flash"));
        assert!(searched.iter().any(|p| p.model == "gemini-2.5-flash"));
        Ok(())
    }

    #[test]
    fn preview_fetched_presets_detects_added_updated_and_invalid()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut feed = list_presets(Some("deepseek"), None);
        feed[0].price.input_price_per_million += 10_000;
        let mut added = feed[0].clone();
        added.model = "deepseek-v4-test".into();
        feed.push(added);
        let bytes = serde_json::to_vec(&feed)?;
        let preview = preview_fetched_presets(&bytes)?;
        assert_eq!(preview.total_presets, 3);
        assert_eq!(preview.unchanged_count, 1);
        assert_eq!(preview.diffs.len(), 2);

        feed[0].price.input_price_per_million = -1;
        let bad = serde_json::to_vec(&feed)?;
        assert!(preview_fetched_presets(&bad).is_err());
        Ok(())
    }
}
