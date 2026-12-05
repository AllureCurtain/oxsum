//! Operator-only gateway health, protection policy and explicit catalog probes.

use axum::extract::{Path, State};
use oxsum_core::gateway_config::{GatewayAlert, GatewayConfigPolicy, GatewayProbe};
use serde::{Deserialize, Serialize};

use crate::error::ApiJson;
use crate::routes::{ApiResult, ok};
use crate::{AppState, gateway_ops};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Health {
    metrics: gateway_ops::GatewayMetrics,
    probes: Vec<GatewayProbe>,
    alerts: Vec<GatewayAlert>,
    policy: GatewayConfigPolicy,
    routing: serde_json::Value,
}
pub(crate) async fn health(State(state): State<AppState>) -> ApiResult<Health> {
    let (probes, alerts, snapshot, metrics) = tokio::join!(
        state.db.gateway_probes(),
        state.db.gateway_alerts(),
        state.db.gateway_config_snapshot(),
        gateway_ops::metrics(state.config.gateway_ops.stats)
    );
    ok(Health {
        metrics,
        probes: probes?,
        alerts: alerts?,
        policy: snapshot?.policy,
        routing: gateway_ops::disclosure(),
    })
}
pub(crate) async fn policy(State(state): State<AppState>) -> ApiResult<GatewayConfigPolicy> {
    ok(state.db.gateway_config_snapshot().await?.policy)
}
pub(crate) async fn set_policy(
    State(state): State<AppState>,
    ApiJson(policy): ApiJson<GatewayConfigPolicy>,
) -> ApiResult<GatewayConfigPolicy> {
    state.db.set_gateway_config_policy(&policy).await?;
    crate::admin::record(
        &state,
        oxsum_core::audit_action::GATEWAY_POLICY_SET,
        None,
        serde_json::json!(&policy),
        None,
    )
    .await?;
    ok(policy)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProbeRequest {
    model: Option<String>,
}
pub(crate) async fn probe(
    State(state): State<AppState>,
    Path(name): Path<String>,
    ApiJson(request): ApiJson<ProbeRequest>,
) -> ApiResult<Vec<GatewayProbe>> {
    let result = gateway_ops::probe(&state, Some(&name), request.model.as_deref()).await?;
    crate::admin::record(
        &state,
        oxsum_core::audit_action::GATEWAY_PROBE,
        Some(name),
        serde_json::json!({"model":request.model}),
        None,
    )
    .await?;
    ok(result)
}
