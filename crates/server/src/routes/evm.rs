//! Direct non-custodial EVM deposit routes and business crypto exception/CSV reads.

use axum::extract::State;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use oxsum_core::{
    CryptoExceptionRow, EvmConfirmOutcome, EvmCredit, EvmDepositSummary, EvmIntent, Principal,
};
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::PersonalToken;
use crate::error::{ApiError, ApiJson, ApiQuery};
use crate::routes::{ApiResult, ok, wallet};
use crate::{AppState, today};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct EvmTopupReq {
    chain: String,
    asset: String,
    amount_minor: i64,
    idempotency_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct EvmConfirmReq {
    deposit_id: Uuid,
    tx_hash: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct EvmDepositsQuery {
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CryptoExceptionsQuery {
    rail: Option<String>,
    status: Option<String>,
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CryptoReconciliationQuery {
    limit: Option<i64>,
}

/// `POST /api/v1/topups/evm`: allocates a dedicated HD deposit address (`0/i`).
pub(crate) async fn open_evm_topup(
    State(state): State<AppState>,
    axum::Extension(principal): axum::Extension<Principal>,
    headers: HeaderMap,
    ApiJson(req): ApiJson<EvmTopupReq>,
) -> ApiResult<EvmIntent> {
    let verifier = state.config.evm().ok_or_else(|| {
        ApiError::ServiceUnavailable("the evm deposit rail is not configured".into())
    })?;
    let header_key = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let idem_key = req
        .idempotency_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or(header_key)
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    let intent = state
        .db
        .open_evm_deposit(
            principal.organization().id,
            &idem_key,
            &req.chain,
            &req.asset,
            req.amount_minor,
            verifier,
        )
        .await?;
    ok(intent)
}

/// `POST /api/v1/topups/evm/confirm`: checks on-chain confirmations and credits once.
pub(crate) async fn confirm_evm_topup(
    State(state): State<AppState>,
    axum::Extension(principal): axum::Extension<Principal>,
    ApiJson(req): ApiJson<EvmConfirmReq>,
) -> ApiResult<EvmConfirmOutcome> {
    let verifier = state.config.evm().ok_or_else(|| {
        ApiError::ServiceUnavailable("the evm deposit rail is not configured".into())
    })?;
    let w = wallet(&state.tenants, principal.organization()).await?;
    let credit = state
        .db
        .confirm_evm_deposit(
            &w,
            Some(principal.organization().id),
            req.deposit_id,
            req.tx_hash.as_deref(),
            verifier.as_ref(),
            today(),
        )
        .await?;
    match credit {
        EvmCredit::Credited(outcome) => {
            state
                .db
                .reconcile_statements(principal.organization().id, &w, today())
                .await?;
            ok(outcome)
        }
        EvmCredit::PendingConfirmations {
            current_confirmations,
            min_confirmations,
        } => ok(EvmConfirmOutcome {
            deposit_id: req.deposit_id,
            status: "pending".to_owned(),
            current_confirmations,
            min_confirmations,
            amount_minor: 0,
            entry_id: None,
            tx_hash: req.tx_hash,
        }),
        EvmCredit::Underpaid => Err(ApiError::Conflict(
            "the EVM transfer underpaid the intent; deposit queued for review".into(),
        )),
        EvmCredit::Late => Err(ApiError::Conflict(
            "the EVM transaction landed after the intent expired; deposit queued for review".into(),
        )),
        EvmCredit::Flagged => Err(ApiError::Conflict(
            "the sender address was flagged by screening; deposit held for review".into(),
        )),
        EvmCredit::Unpaid | EvmCredit::Deferred => Err(ApiError::Forbidden(
            "the payment is not verified yet".into(),
        )),
    }
}

/// `GET /api/v1/topups/evm/deposits`: lists the caller organization's EVM deposit intents.
pub(crate) async fn list_evm_topups(
    State(state): State<AppState>,
    axum::Extension(principal): axum::Extension<Principal>,
    ApiQuery(query): ApiQuery<EvmDepositsQuery>,
) -> ApiResult<Vec<EvmDepositSummary>> {
    state.config.evm().ok_or_else(|| {
        ApiError::ServiceUnavailable("the evm deposit rail is not configured".into())
    })?;
    let rows = state
        .db
        .list_evm_deposits(principal.organization().id, query.limit.unwrap_or(50))
        .await?;
    ok(rows)
}

/// `GET /api/v1/business/crypto/exceptions`: business operator exception queue across `solana` and `crypto-evm`.
pub(crate) async fn business_crypto_exceptions(
    State(state): State<AppState>,
    axum::Extension(PersonalToken(token)): axum::Extension<PersonalToken>,
    ApiQuery(query): ApiQuery<CryptoExceptionsQuery>,
) -> ApiResult<Vec<CryptoExceptionRow>> {
    let rows = state
        .db
        .business_crypto_exceptions(
            &token,
            query.rail.as_deref(),
            query.status.as_deref(),
            query.limit.unwrap_or(100),
        )
        .await?;
    ok(rows)
}

fn csv_escape_cell(raw: &str) -> String {
    let neutralized = if raw.starts_with('=')
        || raw.starts_with('+')
        || raw.starts_with('-')
        || raw.starts_with('@')
        || raw.starts_with('\t')
        || raw.starts_with('\r')
    {
        format!("'{raw}")
    } else {
        raw.to_owned()
    };
    if neutralized.contains(',')
        || neutralized.contains('"')
        || neutralized.contains('\n')
        || neutralized.contains('\r')
    {
        format!("\"{}\"", neutralized.replace('"', "\"\""))
    } else {
        neutralized
    }
}

/// `GET /api/v1/business/crypto/reconciliation.csv`: CSV export of all crypto deposits (`solana` + `crypto-evm`).
pub(crate) async fn business_crypto_reconciliation_csv(
    State(state): State<AppState>,
    axum::Extension(PersonalToken(token)): axum::Extension<PersonalToken>,
    ApiQuery(query): ApiQuery<CryptoReconciliationQuery>,
) -> Result<Response, ApiError> {
    let rows = state
        .db
        .business_crypto_reconciliation_rows(&token, query.limit.unwrap_or(500))
        .await?;
    let mut out = String::from(
        "depositId,organizationId,organization,rail,chain,asset,status,amountMinor,receivedMinor,payTo,senderAddress,txHash,entryId,createdAt\n",
    );
    for row in rows {
        let cells = [
            row.deposit_id.to_string(),
            row.organization_id.to_string(),
            row.organization,
            row.rail,
            row.chain,
            row.asset,
            row.status,
            row.amount_minor.to_string(),
            row.received_minor
                .map(|v| v.to_string())
                .unwrap_or_default(),
            row.pay_to,
            row.sender_address,
            row.tx_hash,
            row.entry_id.map(|id| id.to_string()).unwrap_or_default(),
            row.created_at,
        ];
        for (idx, cell) in cells.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str(&csv_escape_cell(cell));
        }
        out.push('\n');
    }
    let mut response = out.into_response();
    response.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    response.headers_mut().insert(
        CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"crypto-reconciliation.csv\""),
    );
    Ok(response)
}
