//! Business-scoped batch redemption code minting (JSON or CSV) and inspection.

use axum::extract::{Extension, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use oxsum_core::{
    BusinessMintRedemptionRequest, BusinessRedemptionList, BusinessRedemptionListQuery,
    RedemptionCodeStatus,
};
use serde::Deserialize;
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;

use crate::AppState;
use crate::auth::PersonalToken;
use crate::error::{ApiError, ApiJson};
use crate::routes::{ApiResult, ok};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MintQuery {
    format: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListQuery {
    batch_id: Option<Uuid>,
    status: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

pub(crate) async fn mint(
    State(state): State<AppState>,
    Extension(token): Extension<PersonalToken>,
    Query(params): Query<MintQuery>,
    ApiJson(request): ApiJson<BusinessMintRedemptionRequest>,
) -> Result<Response, ApiError> {
    let format = params.format.as_deref().unwrap_or("json");
    if !matches!(format, "json" | "csv") {
        return Err(ApiError::Validation(format!(
            "unsupported format `{format}`; expected json or csv"
        )));
    }
    let result = state
        .db
        .business_mint_redemption_codes(&token, &request)
        .await?;
    if format == "csv" {
        if result.replayed {
            return Err(ApiError::Conflict(
                "plaintext codes are only returned on initial mint; use format=json for batch metadata"
                    .into(),
            ));
        }
        let expiry = result
            .expires_at
            .and_then(|ts| ts.format(&Rfc3339).ok())
            .unwrap_or_default();
        let mut csv = String::from("code,amount_minor,expires_at\n");
        for code in &result.codes {
            csv.push_str(code);
            csv.push(',');
            csv.push_str(&result.amount_minor.to_string());
            csv.push(',');
            csv.push_str(&expiry);
            csv.push('\n');
        }
        let disposition = format!(
            "attachment; filename=\"redemption-codes-{}.csv\"",
            result.batch_id
        );
        return Ok((
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_owned()),
                (header::CONTENT_DISPOSITION, disposition),
            ],
            csv,
        )
            .into_response());
    }
    Ok(ok(result)?.into_response())
}

pub(crate) async fn list(
    State(state): State<AppState>,
    Extension(token): Extension<PersonalToken>,
    Query(params): Query<ListQuery>,
) -> ApiResult<BusinessRedemptionList> {
    let status = match params.status.as_deref() {
        None => None,
        Some("active") => Some(RedemptionCodeStatus::Active),
        Some("redeemed") => Some(RedemptionCodeStatus::Redeemed),
        Some("expired") => Some(RedemptionCodeStatus::Expired),
        Some(other) => {
            return Err(ApiError::Validation(format!(
                "unsupported code status `{other}`; expected active, redeemed, or expired"
            )));
        }
    };
    ok(state
        .db
        .business_list_redemption_codes(
            &token,
            &BusinessRedemptionListQuery {
                batch_id: params.batch_id,
                status,
                limit: params.limit,
                offset: params.offset,
            },
        )
        .await?)
}
