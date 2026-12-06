//! One-click client connection metadata for authenticated customers and API keys.

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::{Extension, State};
use axum::http::HeaderMap;
use oxsum_core::{BillingMode, Principal, modalities_for_price};
use serde::Serialize;

use crate::AppState;
use crate::routes::{ApiResult, ok};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GatewayConnectUrls {
    openai_base_url: String,
    anthropic_base_url: String,
    gemini_base_url: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GatewayConnectModel {
    model: String,
    protocols: Vec<String>,
    billing_mode: BillingMode,
    modalities: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GatewayConnectInfo {
    gateway_urls: GatewayConnectUrls,
    default_model: Option<String>,
    models: Vec<GatewayConnectModel>,
}

fn resolve_origin(state: &AppState, headers: &HeaderMap) -> String {
    if let Some(url) = state.config.gateway_public_url() {
        return url.to_owned();
    }
    if let Some(url) = state.config.public_url() {
        return url.trim_end_matches('/').to_owned();
    }
    if let Some(host) = headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|h| !h.is_empty() && !h.chars().any(char::is_control))
    {
        let proto = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .map(str::trim)
            .filter(|p| matches!(*p, "http" | "https"))
            .unwrap_or("http");
        return format!("{proto}://{host}");
    }
    "http://localhost:3000".into()
}

pub(crate) async fn connect_info(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
) -> ApiResult<GatewayConnectInfo> {
    let organization = principal.organization();
    let access = state
        .db
        .serving_access(
            organization.id,
            principal.acting_key().map(|key| key.key_id),
        )
        .await?;
    let catalog = state.db.catalog_for_access(&access).await?;

    struct Agg {
        protocols: BTreeSet<String>,
        billing_mode: BillingMode,
        modalities: BTreeSet<String>,
    }

    let mut aggregated: BTreeMap<String, Agg> = BTreeMap::new();
    for route in &catalog {
        if route.price.mode == BillingMode::Event && route.protocol != oxsum_core::TASKS {
            continue;
        }
        let entry = aggregated
            .entry(route.model.clone())
            .or_insert_with(|| Agg {
                protocols: BTreeSet::new(),
                billing_mode: route.price.mode,
                modalities: BTreeSet::new(),
            });
        entry.protocols.insert(route.protocol.clone());
        for modality in modalities_for_price(&route.price) {
            entry.modalities.insert(modality);
        }
    }

    let names: Vec<String> = aggregated.keys().cloned().collect();
    if let Some(covered) = state
        .db
        .sale_priced_models(
            access.business_id,
            organization.id,
            &names,
            crate::today_at(),
        )
        .await?
    {
        aggregated.retain(|model, _| covered.contains(model));
    }

    let models: Vec<GatewayConnectModel> = aggregated
        .into_iter()
        .map(|(model, agg)| GatewayConnectModel {
            model,
            protocols: agg.protocols.into_iter().collect(),
            billing_mode: agg.billing_mode,
            modalities: agg.modalities.into_iter().collect(),
        })
        .collect();

    let default_model = models
        .iter()
        .find(|m| m.billing_mode == BillingMode::Chat)
        .or_else(|| models.first())
        .map(|m| m.model.clone());

    let origin = resolve_origin(&state, &headers);
    let gateway_urls = GatewayConnectUrls {
        openai_base_url: format!("{origin}/v1"),
        anthropic_base_url: origin.clone(),
        gemini_base_url: format!("{origin}/v1beta"),
    };

    ok(GatewayConnectInfo {
        gateway_urls,
        default_model,
        models,
    })
}
