//! Staff transport for sale books, official pricing presets, and bulk markup
//! derivation. Core owns authority, timelines and exact integer rating.

use std::time::Duration;

use crate::AppState;
use crate::error::{ApiError, ApiJson, ApiQuery};
use crate::routes::{ApiResult, ok};
use axum::extract::{Path, State};
use oxsum_core::{
    BusinessCapability, PricingPreset, PricingPresetFetchPreview, SaleBookHistory, SaleBookPage,
    SaleBulkDeriveRequest, SaleBulkDeriveResult, SaleChangeRequest, SaleMutationResult,
    SalePreviewRequest, SalePricePreview, SaleSchedule,
};
use oxsum_integrations::provider_http::ProviderHttpError;
use serde::Deserialize;
use uuid::Uuid;

const MAX_PRESET_FEED_BYTES: usize = 2 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Page {
    after: Option<Uuid>,
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PresetQuery {
    provider: Option<String>,
    q: Option<String>,
}

pub(crate) async fn presets(
    State(state): State<AppState>,
    axum::Extension(token): axum::Extension<crate::auth::PersonalToken>,
    ApiQuery(query): ApiQuery<PresetQuery>,
) -> ApiResult<Vec<PricingPreset>> {
    state
        .db
        .business_capability(&token, BusinessCapability::OverviewRead)
        .await?;
    ok(oxsum_core::list_presets(
        query.provider.as_deref(),
        query.q.as_deref(),
    ))
}

pub(crate) async fn fetch_presets(
    State(state): State<AppState>,
    axum::Extension(token): axum::Extension<crate::auth::PersonalToken>,
) -> ApiResult<PricingPresetFetchPreview> {
    state
        .db
        .business_capability(&token, BusinessCapability::CatalogWrite)
        .await?;
    let url = state.config.pricing_preset_url().ok_or_else(|| {
        ApiError::ServiceUnavailable("pricing preset feed URL is not configured".into())
    })?;
    let req = state
        .provider_http
        .request_with_read_timeout(
            reqwest::Method::GET,
            url,
            state.config.pricing_preset_policy(),
            &[],
            Some(Duration::from_secs(15)),
        )
        .await
        .map_err(|err| match err {
            ProviderHttpError::Blocked => {
                ApiError::Forbidden("pricing preset feed destination is blocked by policy".into())
            }
            ProviderHttpError::Unreachable => ApiError::ServiceUnavailable(
                "pricing preset feed destination is unreachable".into(),
            ),
        })?;
    let response = req
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|_| ApiError::ServiceUnavailable("pricing preset feed request failed".into()))?;
    if !response.status().is_success() {
        return Err(ApiError::ServiceUnavailable(format!(
            "pricing preset feed returned HTTP {}",
            response.status().as_u16()
        )));
    }
    if response
        .content_length()
        .is_some_and(|len| len > MAX_PRESET_FEED_BYTES as u64)
    {
        return Err(ApiError::Validation(
            "pricing preset feed exceeds 2 MiB limit".into(),
        ));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|_| ApiError::ServiceUnavailable("failed reading pricing preset feed".into()))?;
    if bytes.len() > MAX_PRESET_FEED_BYTES {
        return Err(ApiError::Validation(
            "pricing preset feed exceeds 2 MiB limit".into(),
        ));
    }
    ok(oxsum_core::preview_fetched_presets(&bytes)?)
}

pub(crate) async fn bulk_derive(
    State(state): State<AppState>,
    axum::Extension(token): axum::Extension<crate::auth::PersonalToken>,
    ApiJson(request): ApiJson<SaleBulkDeriveRequest>,
) -> ApiResult<SaleBulkDeriveResult> {
    ok(state.db.bulk_derive_sale_terms(&token, &request).await?)
}

pub(crate) async fn books(
    State(state): State<AppState>,
    axum::Extension(token): axum::Extension<crate::auth::PersonalToken>,
    ApiQuery(page): ApiQuery<Page>,
) -> ApiResult<SaleBookPage> {
    ok(state
        .db
        .sale_books(&token, page.after, page.limit.unwrap_or(50))
        .await?)
}
pub(crate) async fn history(
    State(state): State<AppState>,
    axum::Extension(token): axum::Extension<crate::auth::PersonalToken>,
    Path(id): Path<Uuid>,
) -> ApiResult<SaleBookHistory> {
    ok(state.db.sale_book_history(&token, id).await?)
}
pub(crate) async fn customer(
    State(state): State<AppState>,
    axum::Extension(token): axum::Extension<crate::auth::PersonalToken>,
    Path(id): Path<Uuid>,
) -> ApiResult<Vec<SaleSchedule>> {
    ok(state.db.customer_sale_terms(&token, id).await?)
}
pub(crate) async fn change(
    State(state): State<AppState>,
    axum::Extension(token): axum::Extension<crate::auth::PersonalToken>,
    ApiJson(request): ApiJson<SaleChangeRequest>,
) -> ApiResult<SaleMutationResult> {
    ok(state.db.change_sale_terms(&token, &request).await?)
}
pub(crate) async fn preview(
    State(state): State<AppState>,
    axum::Extension(token): axum::Extension<crate::auth::PersonalToken>,
    ApiJson(request): ApiJson<SalePreviewRequest>,
) -> ApiResult<SalePricePreview> {
    ok(state.db.preview_sale_price(&token, &request).await?)
}
