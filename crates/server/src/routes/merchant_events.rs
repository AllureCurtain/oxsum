//! Merchant callback transport. Signature verification precedes normalization.

use super::{ApiResult, ok};
use crate::AppState;
use crate::error::{ApiError, ApiQuery};
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use oxsum_core::{MerchantEventKind, MerchantEventPage, MerchantRail, MerchantSigningContext};
use oxsum_integrations::epay::{self, EpayQueryError, EpayQueryVerdict};
use oxsum_integrations::merchant_events;
use serde::Deserialize;
use std::collections::BTreeMap;
use uuid::Uuid;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Page {
    after: Option<Uuid>,
    limit: Option<i64>,
}
pub(crate) async fn events(
    State(state): State<AppState>,
    axum::Extension(token): axum::Extension<crate::auth::PersonalToken>,
    Path(merchant): Path<Uuid>,
    ApiQuery(page): ApiQuery<Page>,
) -> ApiResult<MerchantEventPage> {
    ok(state
        .db
        .business_merchant_events(&token, merchant, page.after, page.limit.unwrap_or(50))
        .await?)
}
fn signed(context: &MerchantSigningContext, headers: &HeaderMap, body: &[u8]) -> bool {
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    if context.rail == MerchantRail::Dodo {
        let webhook_id = headers
            .get("webhook-id")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let webhook_ts = headers
            .get("webhook-timestamp")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let webhook_sig = headers
            .get("webhook-signature")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        return merchant_events::verify_dodo(
            context,
            webhook_id,
            webhook_ts,
            webhook_sig,
            body,
            now,
        );
    }
    let name = match context.rail {
        MerchantRail::Hyperswitch => "x-webhook-signature-512",
        MerchantRail::Stripe => "stripe-signature",
        MerchantRail::Airwallex => "x-signature",
        MerchantRail::Creem => "creem-signature",
        MerchantRail::Nowpayments => "x-nowpayments-sig",
        MerchantRail::Dodo | MerchantRail::Epay => return false,
    };
    merchant_events::verify(
        context,
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or(""),
        headers.get("x-timestamp").and_then(|v| v.to_str().ok()),
        body,
        now,
    )
}
pub(crate) async fn webhook(
    State(state): State<AppState>,
    Path((merchant, version)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let secret = state.config.secret().ok_or_else(|| {
        ApiError::ServiceUnavailable("merchant encryption is not configured".into())
    })?;
    let context = state
        .db
        .merchant_signing_context(merchant, version, secret)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if !signed(&context, &headers, &body) {
        return Err(ApiError::Unauthorized);
    }
    let webhook_id = headers.get("webhook-id").and_then(|v| v.to_str().ok());
    receive(&state, &context, webhook_id, &body).await
}
async fn receive(
    state: &AppState,
    context: &MerchantSigningContext,
    webhook_id: Option<&str>,
    body: &[u8],
) -> Result<StatusCode, ApiError> {
    let (mut event, digest) = merchant_events::normalize_with_headers(context, webhook_id, body)
        .map_err(|_| ApiError::Validation("unreadable merchant event".into()))?;
    if context.rail == MerchantRail::Nowpayments
        && event.organization_id.is_none()
        && let Some(payment_id) = event.payment_id
        && let Some(binding) = state.db.merchant_payment_binding(payment_id).await?
        && binding.merchant_id == context.merchant_id
        && binding.version_id == context.version.id
    {
        event.organization_id = Some(binding.organization_id);
    }
    let receipt = state
        .db
        .receive_merchant_event(context, &event, &digest)
        .await?;
    crate::merchant_payments::apply_legacy_event(&state.db, &state.tenants, &receipt).await?;
    crate::merchant_payments::apply_order_event(&state.db, &state.tenants, &receipt).await?;
    Ok(StatusCode::OK)
}
/// Compatibility callback URL resolves its one environment merchant first.
/// It may try retained versions only inside this trusted merchant namespace.
pub(crate) async fn environment(
    state: &AppState,
    rail: MerchantRail,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<StatusCode, ApiError> {
    let secret = state.config.secret().ok_or_else(ApiError::not_found)?;
    let context = state
        .db
        .environment_merchant(rail, secret)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let contexts = state
        .db
        .merchant_signing_versions(context.merchant_id, secret)
        .await?;
    let webhook_id = headers.get("webhook-id").and_then(|v| v.to_str().ok());
    for context in contexts {
        if !signed(&context, headers, body) {
            continue;
        }
        let (mut event, digest) =
            merchant_events::normalize_with_headers(&context, webhook_id, body)
                .map_err(|_| ApiError::Validation("unreadable merchant event".into()))?;
        // Historical provider payloads may omit our metadata. Only an already
        // stored reference inside this trusted merchant may supply that context.
        let bound = match event.provider_payment_id.as_deref() {
            Some(provider) => {
                state
                    .db
                    .merchant_payment_by_provider(context.merchant_id, provider)
                    .await?
            }
            None => None,
        };
        if let Some(bound) = &bound
            && bound.version_id != context.version.id
        {
            continue;
        }
        if context.rail == MerchantRail::Nowpayments && event.organization_id.is_none() {
            if let Some(bound) = &bound {
                event.organization_id = Some(bound.organization_id);
            } else if let Some(payment_id) = event.payment_id
                && let Some(binding) = state.db.merchant_payment_binding(payment_id).await?
                && binding.merchant_id == context.merchant_id
                && binding.version_id == context.version.id
            {
                event.organization_id = Some(binding.organization_id);
            }
        }
        let receipt = state
            .db
            .receive_merchant_event(&context, &event, &digest)
            .await?;
        crate::merchant_payments::apply_legacy_event(&state.db, &state.tenants, &receipt).await?;
        crate::merchant_payments::apply_order_event(&state.db, &state.tenants, &receipt).await?;
        return Ok(StatusCode::OK);
    }
    Err(ApiError::Unauthorized)
}

/// Compatibility webhook for the environment-bootstrapped Creem merchant.
pub(crate) async fn creem_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    environment(&state, MerchantRail::Creem, &headers, &body).await
}

/// Compatibility webhook for the environment-bootstrapped Dodo Payments merchant.
pub(crate) async fn dodo_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    environment(&state, MerchantRail::Dodo, &headers, &body).await
}

/// Compatibility webhook for the environment-bootstrapped NOWPayments merchant.
pub(crate) async fn nowpayments_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    environment(&state, MerchantRail::Nowpayments, &headers, &body).await
}

/// Per-version EPay HTTP GET callback (`notify_url`).
pub(crate) async fn epay_version_get(
    State(state): State<AppState>,
    Path((merchant, version)): Path<(Uuid, Uuid)>,
    Query(params): Query<BTreeMap<String, String>>,
) -> Result<(StatusCode, &'static str), ApiError> {
    epay_version_handle(&state, merchant, version, params).await
}

/// Per-version EPay HTTP POST callback (form-urlencoded or query string).
pub(crate) async fn epay_version_post(
    State(state): State<AppState>,
    Path((merchant, version)): Path<(Uuid, Uuid)>,
    Query(query): Query<BTreeMap<String, String>>,
    body: Bytes,
) -> Result<(StatusCode, &'static str), ApiError> {
    let params = merge_epay_params(query, &body)?;
    epay_version_handle(&state, merchant, version, params).await
}

/// Global compatibility EPay HTTP GET callback resolving environment EPay versions.
pub(crate) async fn epay_env_get(
    State(state): State<AppState>,
    Query(params): Query<BTreeMap<String, String>>,
) -> Result<(StatusCode, &'static str), ApiError> {
    epay_env_handle(&state, params).await
}

/// Global compatibility EPay HTTP POST callback resolving environment EPay versions.
pub(crate) async fn epay_env_post(
    State(state): State<AppState>,
    Query(query): Query<BTreeMap<String, String>>,
    body: Bytes,
) -> Result<(StatusCode, &'static str), ApiError> {
    let params = merge_epay_params(query, &body)?;
    epay_env_handle(&state, params).await
}

fn merge_epay_params(
    mut query: BTreeMap<String, String>,
    body: &[u8],
) -> Result<BTreeMap<String, String>, ApiError> {
    if !body.is_empty() {
        let raw = std::str::from_utf8(body)
            .map_err(|_| ApiError::Validation("malformed epay form payload".into()))?;
        let uri = format!("http://localhost/?{}", raw.trim())
            .parse::<Uri>()
            .map_err(|_| ApiError::Validation("malformed epay form payload".into()))?;
        let Query(form) = Query::<BTreeMap<String, String>>::try_from_uri(&uri)
            .map_err(|_| ApiError::Validation("malformed epay form payload".into()))?;
        for (k, v) in form {
            query.insert(k, v);
        }
    }
    Ok(query)
}

async fn epay_version_handle(
    state: &AppState,
    merchant: Uuid,
    version: Uuid,
    params: BTreeMap<String, String>,
) -> Result<(StatusCode, &'static str), ApiError> {
    let secret = state.config.secret().ok_or_else(|| {
        ApiError::ServiceUnavailable("merchant encryption is not configured".into())
    })?;
    let context = state
        .db
        .merchant_signing_context(merchant, version, secret)
        .await?
        .filter(|c| c.rail == MerchantRail::Epay)
        .ok_or_else(ApiError::not_found)?;
    if !epay::verify_params(&params, context.api_key()) {
        return Err(ApiError::Unauthorized);
    }
    apply_epay_params(state, &context, &params).await
}

async fn epay_env_handle(
    state: &AppState,
    params: BTreeMap<String, String>,
) -> Result<(StatusCode, &'static str), ApiError> {
    let secret = state.config.secret().ok_or_else(ApiError::not_found)?;
    let env_merchant = state
        .db
        .environment_merchant(MerchantRail::Epay, secret)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let contexts = state
        .db
        .merchant_signing_versions(env_merchant.merchant_id, secret)
        .await?;
    for context in contexts {
        if epay::verify_params(&params, context.api_key()) {
            return apply_epay_params(state, &context, &params).await;
        }
    }
    Err(ApiError::Unauthorized)
}

async fn apply_epay_params(
    state: &AppState,
    context: &MerchantSigningContext,
    params: &BTreeMap<String, String>,
) -> Result<(StatusCode, &'static str), ApiError> {
    let (mut event, digest) = epay::normalize_callback(context, params)
        .map_err(|_| ApiError::Validation("unreadable epay callback".into()))?;
    if event.kind == MerchantEventKind::Succeeded {
        let verify_by_query = context
            .version
            .rail_options
            .get("verifyByQuery")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        if verify_by_query {
            let out_trade_no = params
                .get("out_trade_no")
                .map(String::as_str)
                .ok_or_else(|| ApiError::Validation("missing out_trade_no".into()))?;
            let trade_no = params
                .get("trade_no")
                .map(String::as_str)
                .ok_or_else(|| ApiError::Validation("missing trade_no".into()))?;
            let expected_minor = event
                .amount_minor
                .ok_or_else(|| ApiError::Validation("missing epay amount".into()))?;
            match epay::verify_order_by_query(
                context,
                out_trade_no,
                trade_no,
                expected_minor,
                &state.provider_http,
            )
            .await
            {
                Ok(EpayQueryVerdict::Confirmed) => {}
                Ok(EpayQueryVerdict::Rejected) => {
                    return Err(ApiError::Validation(
                        "epay order verification failed or mismatched".into(),
                    ));
                }
                Err(EpayQueryError::Unavailable) => {
                    return Err(ApiError::ServiceUnavailable(
                        "epay order verification temporarily unavailable".into(),
                    ));
                }
            }
        }
    }
    if let Some(payment_id) = event.payment_id
        && let Some(binding) = state.db.merchant_payment_binding(payment_id).await?
        && binding.merchant_id == context.merchant_id
        && binding.version_id == context.version.id
    {
        event.organization_id = Some(binding.organization_id);
        if let Some(out_trade_no) = params.get("out_trade_no").map(|s| s.trim())
            && binding.provider_payment_id.as_deref() == Some(out_trade_no)
        {
            event.provider_payment_id = Some(out_trade_no.to_owned());
        }
    }
    let receipt = state
        .db
        .receive_merchant_event(context, &event, &digest)
        .await?;
    crate::merchant_payments::apply_legacy_event(&state.db, &state.tenants, &receipt).await?;
    crate::merchant_payments::apply_order_event(&state.db, &state.tenants, &receipt).await?;
    Ok((StatusCode::OK, "success"))
}
