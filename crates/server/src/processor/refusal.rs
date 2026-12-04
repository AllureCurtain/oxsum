//! Durable zero-charge refusal markers and sanitized operational logs.
use crate::AppState;
use crate::gateway::error::GatewayError;
use oxsum_core::{ActingKey, Organization, SettlementKind, UsageRecord, UsageRow};
/// A refused turn's billing record (issue #233): the marker entry under
/// `req-<request>:refused` plus the usage row beside it, so a request admission
/// turned away still lands on the billing page with its terminal status and
/// reason — not only in server logs. Best-effort: a record that cannot be
/// written is logged and never turns the refusal itself into a different
/// answer.
pub(super) async fn record(
    state: &AppState,
    organization: &Organization,
    key: &ActingKey,
    request_id: &str,
    model: &str,
    error: &GatewayError,
) {
    let Some(reason) = error.refusal_reason() else {
        return;
    };
    let wallet = match state.tenants.get(&organization.tenant_id).await {
        Ok(wallet) => wallet,
        Err(open_error) => {
            tracing::warn!(%open_error, request = %request_id,
                "a refused request's wallet could not open; no record");
            return;
        }
    };
    let actor = format!("{}", key.key_id.simple());
    let entry_id = match wallet
        .record_refusal_with_guardrails(
            request_id,
            model,
            "",
            reason,
            Some(&actor),
            error.guardrail_notes(),
        )
        .await
    {
        Ok(entry_id) => *entry_id.as_uuid(),
        Err(mark_error) => {
            tracing::warn!(%mark_error, request = %request_id,
                "the refusal marker did not append");
            return;
        }
    };
    let mut usage = UsageRecord::default();
    oxsum_core::retain_reason_evidence(&mut usage, error.guardrail_notes(), Some(reason));
    let row = UsageRow {
        request_id: request_id.to_owned(),
        tenant_id: organization.tenant_id.clone(),
        key_id: Some(key.key_id),
        mandate_id: None,
        model: model.to_owned(),
        channel: String::new(),
        price_version: 0,
        kind: SettlementKind::Refused,
        entry_id,
        status: "refused".to_owned(),
        failure_reason: Some(reason.to_owned()),
        usage,
        // A refusal never counts tokens — the columns stay NULL, not zero.
        counts: oxsum_core::CountsProvenance::None,
        charged_minor: 0,
        freeze_minor: 0,
        upstream_cost_minor: None,
        // A refusal never reached upstream: nothing was priced, so the cost is
        // untracked rather than a real attempt's figure (issue #604).
        cost_basis: oxsum_core::CostBasis::Missing,
        upstream_attempts: 0,
    };
    if let Err(row_error) = state.db.record_usage(&row).await {
        tracing::warn!(%row_error, request = %request_id,
            "the refusal's usage row did not write");
    }
    // A refused admission still logs a request-log row (issue #505): the
    // analytics surface answers "which requests were turned away" from it —
    // `admission_outcome: refused`, zero charge, no latency, no entry.
    let log_row = oxsum_core::RequestLogRow {
        request_id: request_id.to_owned(),
        tenant_id: organization.tenant_id.clone(),
        organization_id: organization.id,
        entry_id: Some(entry_id),
        key_id: Some(key.key_id),
        model_requested: model.to_owned(),
        model_served: String::new(),
        channel: String::new(),
        admission_outcome: "refused".to_owned(),
        status: "refused".to_owned(),
        ttft_ms: None,
        total_ms: None,
        input_tokens: 0,
        output_tokens: 0,
        cached_tokens: 0,
        charge_minor: 0,
        upstream_attempts: 0,
        error_kind: Some(reason.to_owned()),
        http_status: Some(i64::from(error.http_status().as_u16())),
        created_at: time::OffsetDateTime::now_utc(),
    };
    if let Err(error) = state.db.record_request_log(&log_row).await {
        tracing::warn!(%error, request = %request_id,
            "the refusal's request-log row did not write");
    }
}
