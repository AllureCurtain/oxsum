//! Business analytics routes: overview, timeseries, breakdown, and operational alerts.

use axum::extract::{Extension, Query, State};
use oxsum_core::{
    AnalyticsAlerts, AnalyticsBreakdown, AnalyticsBreakdownBy, AnalyticsBreakdownQuery,
    AnalyticsBucket, AnalyticsOverview, AnalyticsSort, AnalyticsTimeseries, AnalyticsWindowKind,
    AnalyticsWindowQuery,
};
use serde::Deserialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::AppState;
use crate::auth::PersonalToken;
use crate::error::ApiError;
use crate::routes::{ApiResult, ok};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WindowParams {
    window: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TimeseriesParams {
    window: Option<String>,
    from: Option<String>,
    to: Option<String>,
    bucket: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BreakdownParams {
    by: Option<String>,
    window: Option<String>,
    from: Option<String>,
    to: Option<String>,
    sort: Option<String>,
    limit: Option<i64>,
}

fn parse_window(
    window: Option<&str>,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<AnalyticsWindowQuery, ApiError> {
    let kind = match window.unwrap_or("24h") {
        "24h" => AnalyticsWindowKind::Last24Hours,
        "7d" => AnalyticsWindowKind::Last7Days,
        "30d" => AnalyticsWindowKind::Last30Days,
        "custom" => AnalyticsWindowKind::Custom,
        other => {
            return Err(ApiError::Validation(format!(
                "unsupported analytics window `{other}`; expected 24h, 7d, 30d, or custom"
            )));
        }
    };
    let parse_ts = |raw: &str, field: &str| -> Result<OffsetDateTime, ApiError> {
        OffsetDateTime::parse(raw, &Rfc3339)
            .map_err(|_| ApiError::Validation(format!("`{field}` must be valid RFC 3339")))
    };
    Ok(AnalyticsWindowQuery {
        window: kind,
        from: from.map(|s| parse_ts(s, "from")).transpose()?,
        to: to.map(|s| parse_ts(s, "to")).transpose()?,
    })
}

pub(crate) async fn overview(
    State(state): State<AppState>,
    Extension(token): Extension<PersonalToken>,
    Query(params): Query<WindowParams>,
) -> ApiResult<AnalyticsOverview> {
    let query = parse_window(
        params.window.as_deref(),
        params.from.as_deref(),
        params.to.as_deref(),
    )?;
    ok(state.db.analytics_overview(&token, &query).await?)
}

pub(crate) async fn timeseries(
    State(state): State<AppState>,
    Extension(token): Extension<PersonalToken>,
    Query(params): Query<TimeseriesParams>,
) -> ApiResult<AnalyticsTimeseries> {
    let query = parse_window(
        params.window.as_deref(),
        params.from.as_deref(),
        params.to.as_deref(),
    )?;
    let bucket = match params.bucket.as_deref().unwrap_or("hour") {
        "hour" => AnalyticsBucket::Hour,
        "day" => AnalyticsBucket::Day,
        other => {
            return Err(ApiError::Validation(format!(
                "unsupported analytics bucket `{other}`; expected hour or day"
            )));
        }
    };
    ok(state
        .db
        .analytics_timeseries(&token, &query, bucket)
        .await?)
}

pub(crate) async fn breakdown(
    State(state): State<AppState>,
    Extension(token): Extension<PersonalToken>,
    Query(params): Query<BreakdownParams>,
) -> ApiResult<AnalyticsBreakdown> {
    let window = parse_window(
        params.window.as_deref(),
        params.from.as_deref(),
        params.to.as_deref(),
    )?;
    let by = match params.by.as_deref().unwrap_or("model") {
        "model" => AnalyticsBreakdownBy::Model,
        "channel" => AnalyticsBreakdownBy::Channel,
        "customer" => AnalyticsBreakdownBy::Customer,
        other => {
            return Err(ApiError::Validation(format!(
                "unsupported breakdown axis `{other}`; expected model, channel, or customer"
            )));
        }
    };
    let sort = match params.sort.as_deref().unwrap_or("revenueDesc") {
        "marginAsc" => AnalyticsSort::MarginAsc,
        "marginDesc" => AnalyticsSort::MarginDesc,
        "revenueDesc" => AnalyticsSort::RevenueDesc,
        "costDesc" => AnalyticsSort::CostDesc,
        "requestsDesc" => AnalyticsSort::RequestsDesc,
        other => {
            return Err(ApiError::Validation(format!(
                "unsupported breakdown sort `{other}`"
            )));
        }
    };
    ok(state
        .db
        .analytics_breakdown(
            &token,
            &AnalyticsBreakdownQuery {
                by,
                window,
                sort,
                limit: params.limit,
            },
        )
        .await?)
}

pub(crate) async fn alerts(
    State(state): State<AppState>,
    Extension(token): Extension<PersonalToken>,
) -> ApiResult<AnalyticsAlerts> {
    ok(state.db.analytics_alerts(&token).await?)
}
