//! Unauthenticated public model pricing catalog endpoint.

use axum::extract::State;
use oxsum_core::PublicPricingCatalog;

use crate::AppState;
use crate::error::ApiError;
use crate::routes::{ApiResult, ok};

pub(crate) async fn pricing(State(state): State<AppState>) -> ApiResult<PublicPricingCatalog> {
    let Some(catalog) = state
        .db
        .public_pricing_catalog(state.config.branding())
        .await?
    else {
        return Err(ApiError::NotFound(
            "public pricing catalog is disabled".into(),
        ));
    };
    ok(catalog)
}
