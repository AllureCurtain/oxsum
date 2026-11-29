//! `/api/v1/admin/statements` and `/closings`: the monthly close and the
//! per-organization statements it produces, through finalize, suspend and pay.

use axum::extract::{Path, State};
use axum::response::Response;
use oxsum_core::{PeriodSeal, audit_action};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::admin::record;
use crate::error::{ApiError, ApiJson, ApiQuery};
use crate::routes::{ApiResult, ok};
use crate::{AppState, today};

/// One organization's closing record for a sealed period, as the closings endpoint
/// answers it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClosingRes {
    organization: String,
    /// The sealed period, `YYYY-MM`.
    period: String,
    /// How many of the ledger's entries the period contains.
    entry_count: i64,
    /// The log's size at the moment of sealing.
    tree_size: i64,
    /// The log's tree head at sealing, hex — what the month committed to.
    tree_root: String,
    /// The Merkle root over the period's closing trial balance, hex.
    trial_balance_root: String,
    /// The seal's own hash, hex; it chains onto the seal before it.
    seal_hash: String,
}

impl ClosingRes {
    fn of(organization: &str, seal: &PeriodSeal) -> Self {
        ClosingRes {
            organization: organization.to_owned(),
            period: seal.period.to_string(),
            entry_count: seal.entry_count as i64,
            tree_size: seal.tree_head.size as i64,
            tree_root: seal.tree_head.root.to_string(),
            trial_balance_root: seal.trial_balance.root.to_string(),
            seal_hash: seal.seal_hash.to_string(),
        }
    }
}

/// Every sealed month across all organizations, newest first: the closing records.
pub(crate) async fn closings(State(state): State<AppState>) -> ApiResult<Vec<ClosingRes>> {
    let mut answer = Vec::new();
    for organization in state.db.organizations().await? {
        let wallet = state.tenants.get(&organization.tenant_id).await?;
        for seal in wallet.seals().await? {
            answer.push(ClosingRes::of(&organization.name, &seal));
        }
    }
    // Period ids sort as the months do (`YYYY-MM`), so newest first is a string sort.
    answer.sort_by(|a, b| b.period.cmp(&a.period));
    ok(answer)
}

/// The month to close, `YYYY-MM`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CloseReq {
    month: String,
}

/// The queued close the endpoint answers with `200`: the month's seal runs as
/// a claimed job, not inside this request, so a deployment of any size reads
/// the same immediate response.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CloseAccepted {
    /// The queued run; `GET /admin/closings/jobs/{jobId}` reports its progress.
    job_id: Uuid,
    /// The month the queued run will seal, `YYYY-MM`.
    month: String,
    /// `queued` for a newly-enqueued run, `already-queued` when a run for the
    /// same month is still pending or running — a retry of the same call never
    /// duplicates the pass, and `job_id` names that run.
    status: &'static str,
}

/// Queues one month-close across every organization's ledger and answers the
/// queued run — the pass runs as the `close-month` job off the request path,
/// so a deployment whose close outlives the request timeout still seals fully.
///
/// The month must have fully ended; closing an already-sealed month answers
/// the record it holds, so a re-queued pass seals only what an earlier partial
/// run left. One close runs at a time: while a run for another month is
/// pending or running the call answers `409`. `GET` the closings endpoint for
/// the resulting seals, and the job endpoint for the run's progress.
pub(crate) async fn close_month(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<CloseReq>,
) -> ApiResult<CloseAccepted> {
    // The month validates at the request edge — `statement_period` covers a
    // malformed YYYY-MM and a month that has not fully ended alike, refusing
    // here as `400` rather than as a queued job that dead-letters inside the
    // worker.
    let period = oxsum_core::statement_period(&request.month)?;
    let queued = state.db.enqueue_close_month(&period).await?;
    let month = period.label();
    record(
        &state,
        audit_action::CLOSING_CLOSE,
        Some(month.clone()),
        serde_json::json!({ "jobId": queued.job_id, "queued": queued.queued }),
        None,
    )
    .await?;
    ok(CloseAccepted {
        job_id: queued.job_id,
        month,
        status: if queued.queued {
            "queued"
        } else {
            "already-queued"
        },
    })
}

/// One queued month-close and its progress, as the console polls it. An id
/// that names no close-month run — unknown, malformed or another job kind's —
/// answers `404`, so the path tells a caller nothing about other jobs.
pub(crate) async fn close_month_job(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
) -> ApiResult<oxsum_core::CloseMonthJob> {
    let job_id = Uuid::parse_str(&job_id).map_err(|_| ApiError::not_found())?;
    ok(state
        .db
        .close_month_job(job_id)
        .await?
        .ok_or_else(ApiError::not_found)?)
}

/// The optional filters of `GET /admin/statements`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StatementsQuery {
    period: Option<String>,
    organization_id: Option<Uuid>,
}

/// Every statement the platform has generated, newest period first — drafts and
/// finalized alike, optionally narrowed by `period` or `organizationId`. The lazy
/// overdue flip runs first, so a pending statement past its due date answers
/// `overdue` already.
pub(crate) async fn statements(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<StatementsQuery>,
) -> ApiResult<Vec<oxsum_core::Statement>> {
    // The filter names a billing month; a malformed or still-running one is a
    // validation failure rather than an empty list, so a mistyped period does
    // not silently look like "no statements".
    if let Some(period) = &query.period {
        oxsum_core::statement_period(period)?;
    }
    state.db.flip_overdue(today()).await?;
    ok(state
        .db
        .statements(query.organization_id, query.period.as_deref())
        .await?)
}

/// The body of `POST /admin/statements`: the month to bill, and optionally the one
/// organization to bill it for.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct GenerateStatementsReq {
    period: String,
    organization_id: Option<Uuid>,
}

/// Builds the period's draft statements — for the named organization, or for every
/// organization the period's usage covers when `organizationId` is absent.
///
/// Generation is idempotent per organization and period: a draft is rebuilt from
/// the usage rows each call, so a usage row that landed after generation is picked
/// up by regenerating; a statement already finalized stands and is answered as it
/// is. Only a month that has fully ended generates.
pub(crate) async fn generate_statements(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<GenerateStatementsReq>,
) -> ApiResult<Vec<oxsum_core::Statement>> {
    let period = oxsum_core::statement_period(&request.period)?;
    let organizations = match request.organization_id {
        Some(id) => vec![state.db.organization_by_id(id).await?],
        None => state.db.billable_organizations().await?,
    };
    let mut answer = Vec::with_capacity(organizations.len());
    for organization in &organizations {
        let wallet = state.tenants.get(&organization.tenant_id).await?;
        if let Some(statement) = state
            .db
            .generate_statement(organization, &wallet, &period)
            .await?
        {
            answer.push(statement);
        }
    }
    record(
        &state,
        audit_action::STATEMENT_GENERATE,
        Some(request.period.clone()),
        serde_json::json!({
            "organizationId": request.organization_id,
            "statements": answer.len(),
        }),
        None,
    )
    .await?;
    ok(answer)
}

/// A statement and its itemized lines, as the detail endpoints answer it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StatementDetailRes {
    statement: oxsum_core::Statement,
    lines: Vec<oxsum_core::StatementLine>,
    anchor: Option<crate::routes::billing::StatementAnchorRes>,
}

/// One statement with its lines, whatever standing it is in — the admin view of
/// the document.
pub(crate) async fn statement(
    State(state): State<AppState>,
    Path(statement_id): Path<Uuid>,
) -> ApiResult<StatementDetailRes> {
    state.db.flip_overdue(today()).await?;
    let statement = state
        .db
        .statement_by_id(statement_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let organization = state
        .db
        .organization_by_id(statement.organization_id)
        .await?;
    let wallet = state.tenants.get(&organization.tenant_id).await?;
    let anchor = crate::routes::billing::statement_anchor(&state, &wallet, &statement).await?;
    ok(StatementDetailRes {
        lines: state.db.statement_lines(statement_id).await?,
        statement,
        anchor,
    })
}

/// One finalized statement as a rendered PDF — the admin view of the export the
/// organization itself downloads (issue #205). A draft or a missing id answers
/// 404: an unissued document does not exist to export. The body is binary, not
/// the JSON envelope.
pub(crate) async fn statement_pdf(
    State(state): State<AppState>,
    Path(statement_id): Path<Uuid>,
) -> Result<Response, ApiError> {
    use axum::body::Body;
    state.db.flip_overdue(today()).await?;
    let statement = state
        .db
        .statement_by_id(statement_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if statement.status != oxsum_core::StatementStatus::Finalized {
        return Err(ApiError::not_found());
    }
    let lines = state.db.statement_lines(statement_id).await?;
    let organization = state
        .db
        .organization_by_id(statement.organization_id)
        .await?;
    let url = match state.config.public_url() {
        Some(base) => format!("{}/verify", base.trim_end_matches('/')),
        None => "/verify".to_owned(),
    };
    // The admin export renders the organization's own display unit — the same
    // document its holder reads, not the deployment's default.
    let display = state
        .config
        .display_for_pair(organization.display_currency.as_ref());
    let bytes = oxsum_core::render_statement_pdf(
        &statement,
        &organization.name,
        &lines,
        Some(&url),
        display.as_ref(),
    )?;
    let filename = format!(
        "statement-{}-{}.pdf",
        statement.period,
        &statement_id.simple().to_string()[..8]
    );
    Response::builder()
        .header("content-type", "application/pdf")
        .header(
            "content-disposition",
            format!("attachment; filename=\"{filename}\""),
        )
        .body(Body::from(bytes))
        .map_err(|_| ApiError::Internal)
}

/// The body of the statement transitions: only the idempotency key, carried for
/// uniformity — a lifecycle transition is idempotent on its own.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TransitionReq {
    idempotency_key: String,
}

/// Issues a draft statement: locks its lines and totals, snapshots the
/// organization's payment terms into the due date, and pins the ledger window
/// the lines prove. Idempotent — an already-final statement answers itself.
pub(crate) async fn finalize_statement(
    State(state): State<AppState>,
    Path(statement_id): Path<Uuid>,
    ApiJson(request): ApiJson<TransitionReq>,
) -> ApiResult<oxsum_core::Statement> {
    transition_key(&request)?;
    let existing = state
        .db
        .statement_by_id(statement_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let organization = state
        .db
        .organization_by_id(existing.organization_id)
        .await?;
    let wallet = state.tenants.get(&organization.tenant_id).await?;
    let statement = state
        .db
        .finalize_statement(statement_id, &wallet, today())
        .await?;
    record(
        &state,
        audit_action::STATEMENT_FINALIZE,
        Some(statement_id.to_string()),
        serde_json::json!({ "paymentStatus": statement.payment_status }),
        Some(&request.idempotency_key),
    )
    .await?;
    ok(statement)
}

/// The body of `POST …/statements/{id}/payments`: the amount the organization paid
/// and the idempotency key naming the ledger repayment entry.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RecordPaymentReq {
    amount_minor: i64,
    idempotency_key: String,
}

/// A recorded payment, as the endpoint answers it: the repayment's ledger entry
/// and the statement's standing after the money applied.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PaymentRes {
    statement: oxsum_core::Statement,
    entry_id: String,
    amount_minor: i64,
}

/// Record credit-only money and source-bound audit atomically, with paid replay.
pub(crate) async fn record_payment(
    State(state): State<AppState>,
    Path(statement_id): Path<Uuid>,
    ApiJson(request): ApiJson<RecordPaymentReq>,
) -> ApiResult<PaymentRes> {
    let existing = state
        .db
        .statement_by_id(statement_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let organization = state
        .db
        .organization_by_id(existing.organization_id)
        .await?;
    let wallet = state.tenants.get(&organization.tenant_id).await?;
    let (statement, receipt) = state
        .db
        .record_monthly_statement_payment(
            &wallet,
            statement_id,
            &request.idempotency_key,
            request.amount_minor,
            today(),
        )
        .await?;
    ok(PaymentRes {
        statement,
        entry_id: receipt.entry_id.to_string(),
        amount_minor: request.amount_minor,
    })
}

/// Marks an unpaid finalized statement `suspended` — the standing for a bill that
/// has gone unpaid past its grace. A later payment still settles it.
pub(crate) async fn suspend_statement(
    State(state): State<AppState>,
    Path(statement_id): Path<Uuid>,
    ApiJson(request): ApiJson<TransitionReq>,
) -> ApiResult<oxsum_core::Statement> {
    transition_key(&request)?;
    // A pending statement whose due date has passed is overdue first — suspending
    // it lands from the standing it actually holds.
    state.db.flip_overdue(today()).await?;
    let statement = state.db.suspend_statement(statement_id).await?;
    record(
        &state,
        audit_action::STATEMENT_SUSPEND,
        Some(statement_id.to_string()),
        serde_json::json!({}),
        Some(&request.idempotency_key),
    )
    .await?;
    ok(statement)
}

/// The key is carried for uniformity, so it is held to the same shape every write
/// key answers to: present, and at most 200 bytes.
fn transition_key(request: &TransitionReq) -> Result<(), ApiError> {
    if request.idempotency_key.is_empty() || request.idempotency_key.len() > 200 {
        return Err(ApiError::Validation("a malformed idempotency key".into()));
    }
    Ok(())
}
