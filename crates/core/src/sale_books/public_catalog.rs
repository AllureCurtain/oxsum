//! Unauthenticated public model pricing catalog derived from active default sale terms.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::Row;
use time::OffsetDateTime;

use crate::{BillingMode, Db, Price, PublicBusinessProfile, SaleModelMap, SalePrice, WalletError};

/// Public seller branding subset exposed on the unauthenticated catalog endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicPricingBusiness {
    /// Business display name.
    pub name: String,
    /// Optional logo URL.
    pub logo_url: Option<String>,
    /// Optional hex accent color.
    pub accent_color: Option<String>,
    /// Optional support / help URL.
    pub help_url: Option<String>,
}

/// One publicly listed model entry with customer sale terms (zero supplier costs).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicPricingModel {
    /// Public model identifier.
    pub model: String,
    /// Billing mode applied to requests for this model.
    pub billing_mode: BillingMode,
    /// Enabled input/output modalities advertised for this model.
    pub modalities: Vec<String>,
    /// Customer retail price structure (`upstream` is strictly absent).
    pub sale_price: SalePrice,
    /// When the active published sale version was published.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// Complete response for `GET /api/v1/public/pricing`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicPricingCatalog {
    /// Public seller metadata.
    pub business: PublicPricingBusiness,
    /// Display & settlement unit currency code (`USD`).
    pub currency: String,
    /// Models in the active default published sale book.
    pub models: Vec<PublicPricingModel>,
}

/// Derives deterministic sorted modalities from a [`Price`]'s billing mode and media block.
#[must_use]
pub fn modalities_for_price(price: &Price) -> Vec<String> {
    let mut set = BTreeSet::new();
    match price.mode {
        BillingMode::Chat => {
            set.insert("text".to_owned());
        }
        BillingMode::Embeddings => {
            set.insert("embeddings".to_owned());
        }
        BillingMode::Rerank => {
            set.insert("rerank".to_owned());
        }
        BillingMode::Event => {
            set.insert("event".to_owned());
        }
    }
    if let Some(media) = &price.media {
        if media.image_input || media.image_output {
            set.insert("image".to_owned());
        }
        if media.audio_input || media.audio_output {
            set.insert("audio".to_owned());
        }
        if media.document_input {
            set.insert("document".to_owned());
        }
    }
    set.into_iter().collect()
}

impl Db {
    /// Reads the unauthenticated public pricing catalog if `public_catalog_enabled` is true.
    ///
    /// Returns `Ok(None)` when disabled so the server can answer `404 Not Found`.
    /// Never exposes supplier upstream costs, channel names, credentials, or internal IDs.
    ///
    /// # Errors
    ///
    /// Returns [`WalletError::Misconfigured`] if stored sale snapshots fail strict sale validation,
    /// or database query errors.
    pub async fn public_pricing_catalog(
        &self,
        defaults: &PublicBusinessProfile,
    ) -> Result<Option<PublicPricingCatalog>, WalletError> {
        let profile = self.public_business_profile(defaults).await?;
        if !profile.public_catalog_enabled {
            return Ok(None);
        }

        let row = sqlx::query(
            "SELECT v.published_at, d.models \
             FROM oxsum.sale_schedules s \
             JOIN oxsum.businesses b ON b.business_id = s.business_id AND b.singleton \
             LEFT JOIN oxsum.sale_schedule_ends e USING (schedule_id) \
             JOIN oxsum.sale_versions v ON v.business_id = s.business_id \
                 AND v.book_id = s.book_id AND v.version = s.version \
             JOIN oxsum.sale_drafts d ON d.book_id = v.book_id AND d.revision = v.draft_revision \
             WHERE s.kind = 'default' \
               AND s.effective_from <= clock_timestamp() \
               AND (COALESCE(e.effective_until, s.scheduled_until) IS NULL \
                    OR COALESCE(e.effective_until, s.scheduled_until) > clock_timestamp()) \
             ORDER BY s.effective_from DESC, s.schedule_id DESC \
             LIMIT 1",
        )
        .fetch_optional(self.pool())
        .await?;

        let models = match row {
            None => Vec::new(),
            Some(row) => {
                let updated_at: OffsetDateTime = row.try_get("published_at")?;
                let raw: Value = row.try_get("models")?;
                let map: SaleModelMap = super::stored(raw)?;
                map.into_iter()
                    .map(|(model, terms)| PublicPricingModel {
                        model,
                        billing_mode: terms.price.price().mode,
                        modalities: modalities_for_price(terms.price.price()),
                        sale_price: terms.price,
                        updated_at,
                    })
                    .collect()
            }
        };

        Ok(Some(PublicPricingCatalog {
            business: PublicPricingBusiness {
                name: profile.name,
                logo_url: profile.logo_url,
                accent_color: profile.accent_color,
                help_url: profile.help_url,
            },
            currency: "USD".into(),
            models,
        }))
    }
}
