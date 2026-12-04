//! Book for billing.
use super::records::HoldRecord;
use super::rules::Price;
use crate::error::WalletError;
use std::collections::BTreeMap;

/// The hold entry's description: which request froze the credit, for which model, and how much.
///
/// # Errors
///
/// As [`Settlement::description`].
pub fn hold_description(
    request: &str,
    model: &str,
    freeze_minor: i64,
) -> Result<String, WalletError> {
    serde_json::to_string(&HoldRecord {
        request,
        model,
        freeze: freeze_minor,
        kind: "hold",
    })
    .map_err(|error| WalletError::InvalidInput(format!("hold record: {error}")))
}

// ── the price book ───────────────────────────────────────────────────────────

/// The models this deployment serves, and the channel behind them.
///
/// In v1 one model maps to exactly one channel (product.md), so this is a flat map. TODO item 3
/// replaces the source with versioned rows and an admin UI; the gateway depends on this value rather
/// than on the environment, so that is a change of source rather than a rewrite.
#[derive(Debug, Clone)]
pub struct PriceBook {
    channel: String,
    models: BTreeMap<String, Price>,
}

impl PriceBook {
    /// Builds a book around models already in hand.
    #[must_use]
    pub fn new(channel: &str, models: BTreeMap<String, Price>) -> Self {
        Self {
            channel: channel.to_owned(),
            models,
        }
    }

    /// Parses `OXSUM_MODELS`: `{"model": {"inputPricePerMillion": …, "outputPricePerMillion": …,
    /// "maxOutputTokens": …}}`, with prices in minor units.
    ///
    /// # Errors
    ///
    /// Refuses malformed JSON, an unknown field, no models at all, an empty model name, and any
    /// price [`Price::validate`] refuses. The server refuses to start rather than guess a price.
    pub fn from_json(channel: &str, json: &str) -> Result<Self, String> {
        let models: BTreeMap<String, Price> = serde_json::from_str(json)
            .map_err(|error| format!("OXSUM_MODELS is not a model-to-price object: {error}"))?;
        if models.is_empty() {
            return Err("OXSUM_MODELS must configure at least one model".into());
        }
        for (model, price) in &models {
            if model.trim().is_empty() {
                return Err("OXSUM_MODELS has an empty model name".into());
            }
            price
                .validate()
                .map_err(|error| format!("model {model}: {error}"))?;
        }
        Ok(Self::new(channel, models))
    }

    /// The price of a model, or `None` when this deployment does not serve it.
    #[must_use]
    pub fn get(&self, model: &str) -> Option<&Price> {
        self.models.get(model)
    }

    /// The models, by name, in a stable order.
    pub fn models(&self) -> impl Iterator<Item = (&str, &Price)> {
        self.models
            .iter()
            .map(|(name, price)| (name.as_str(), price))
    }

    /// The channel's name, as `/v1/models` reports it in `owned_by`.
    #[must_use]
    pub fn channel(&self) -> &str {
        &self.channel
    }
}
