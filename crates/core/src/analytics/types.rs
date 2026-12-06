//! Types and query validation for business margin & usage analytics.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::error::WalletError;

/// Supported time-window presets for analytics queries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnalyticsWindowKind {
    /// Trailing 24 hours.
    #[default]
    #[serde(rename = "24h")]
    Last24Hours,
    /// Trailing 7 days.
    #[serde(rename = "7d")]
    Last7Days,
    /// Trailing 30 days.
    #[serde(rename = "30d")]
    Last30Days,
    /// Explicit `[from, to)` UTC bounds.
    Custom,
}

/// Time bucket granularity for analytics timeseries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnalyticsBucket {
    /// One point per UTC hour.
    #[default]
    Hour,
    /// One point per UTC calendar day.
    Day,
}

/// Breakdown grouping axis.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnalyticsBreakdownBy {
    /// Group by served public model name.
    #[default]
    Model,
    /// Group by upstream channel name.
    Channel,
    /// Group by customer organization.
    Customer,
}

/// Sort order for breakdown items.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnalyticsSort {
    /// Lowest gross margin first (surfaces losses at top).
    MarginAsc,
    /// Highest gross margin first.
    MarginDesc,
    /// Highest total revenue first.
    #[default]
    RevenueDesc,
    /// Highest tracked supplier cost first.
    CostDesc,
    /// Highest request volume first.
    RequestsDesc,
}

/// Resolved analytics window query parameters.
#[derive(Debug, Clone, Default)]
pub struct AnalyticsWindowQuery {
    /// Window preset or `custom`.
    pub window: AnalyticsWindowKind,
    /// Inclusive start instant (required when `window == Custom`).
    pub from: Option<OffsetDateTime>,
    /// Exclusive end instant (required when `window == Custom`).
    pub to: Option<OffsetDateTime>,
}

impl AnalyticsWindowQuery {
    pub(super) fn resolve(
        &self,
        now: OffsetDateTime,
    ) -> Result<(OffsetDateTime, OffsetDateTime), WalletError> {
        let (start, end) = match self.window {
            AnalyticsWindowKind::Last24Hours => (now - time::Duration::hours(24), now),
            AnalyticsWindowKind::Last7Days => (now - time::Duration::days(7), now),
            AnalyticsWindowKind::Last30Days => (now - time::Duration::days(30), now),
            AnalyticsWindowKind::Custom => {
                let (Some(from), Some(to)) = (self.from, self.to) else {
                    return Err(WalletError::InvalidInput(
                        "custom analytics window requires both `from` and `to`".into(),
                    ));
                };
                if from >= to {
                    return Err(WalletError::InvalidInput(
                        "`from` must be strictly earlier than `to`".into(),
                    ));
                }
                if to - from > time::Duration::days(90) {
                    return Err(WalletError::InvalidInput(
                        "custom analytics window cannot exceed 90 days".into(),
                    ));
                }
                (from, to)
            }
        };
        Ok((start, end))
    }
}

/// Resolved breakdown query parameters.
#[derive(Debug, Clone, Default)]
pub struct AnalyticsBreakdownQuery {
    /// Grouping axis (`model`, `channel`, `customer`).
    pub by: AnalyticsBreakdownBy,
    /// Time window specification.
    pub window: AnalyticsWindowQuery,
    /// Item sort order.
    pub sort: AnalyticsSort,
    /// Maximum items returned (`1..=200`, default `50`).
    pub limit: Option<i64>,
}

/// Real-time revenue, upstream cost, margin, token, cash, and hold overview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsOverview {
    /// Inclusive UTC window start.
    #[serde(with = "time::serde::rfc3339")]
    pub window_start: OffsetDateTime,
    /// Exclusive UTC window end.
    #[serde(with = "time::serde::rfc3339")]
    pub window_end: OffsetDateTime,
    /// Total billed customer revenue across all turns in the window (minor units).
    pub total_revenue_minor: i64,
    /// Customer revenue exclusively from turns with recorded upstream supplier cost.
    pub tracked_revenue_minor: i64,
    /// Recorded supplier upstream cost for tracked turns (never fabricated as zero).
    pub upstream_cost_minor: i64,
    /// Gross margin (`trackedRevenueMinor - upstreamCostMinor`).
    pub gross_margin_minor: i64,
    /// Gross margin in basis points over `trackedRevenueMinor`, or `None` when zero/negative base.
    pub gross_margin_bps: Option<i64>,
    /// Count of settled turns lacking recorded upstream cost (`upstream_cost_minor IS NULL`).
    pub untracked_cost_turns: i64,
    /// Total usage rows in the window.
    pub total_requests: i64,
    /// Requests with `status == 'settled'`.
    pub succeeded_requests: i64,
    /// Requests with `status IN ('errored', 'refused')`.
    pub error_requests: i64,
    /// Total input tokens metered in the window.
    pub total_input_tokens: i64,
    /// Total output tokens metered in the window.
    pub total_output_tokens: i64,
    /// Total cached tokens metered in the window.
    pub total_cached_tokens: i64,
    /// Real cash collected in the window from paid orders and non-redemption credited deposits.
    pub collected_cash_minor: i64,
    /// Distinct customer organizations with settled/attempted turns in the window.
    pub active_customers: i64,
    /// Sum of currently open hold reservations (`oxsum.open_holds`) across business customers.
    pub current_open_hold_minor: i64,
}

/// One bucketed timeseries point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsTimeseriesPoint {
    /// Bucket start timestamp in UTC.
    #[serde(with = "time::serde::rfc3339")]
    pub bucket_start: OffsetDateTime,
    /// Total customer revenue in this bucket.
    pub revenue_minor: i64,
    /// Revenue from turns with recorded upstream cost in this bucket.
    pub tracked_revenue_minor: i64,
    /// Recorded supplier cost in this bucket.
    pub upstream_cost_minor: i64,
    /// Gross margin (`trackedRevenueMinor - upstreamCostMinor`).
    pub gross_margin_minor: i64,
    /// Settled turns in this bucket missing upstream cost.
    pub untracked_cost_turns: i64,
    /// Total requests in this bucket.
    pub requests: i64,
    /// Errored/refused requests in this bucket.
    pub error_requests: i64,
    /// Input tokens in this bucket.
    pub input_tokens: i64,
    /// Output tokens in this bucket.
    pub output_tokens: i64,
    /// Cached tokens in this bucket.
    pub cached_tokens: i64,
}

/// Response payload for `GET /api/v1/business/analytics/timeseries`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsTimeseries {
    /// Applied bucket granularity (`hour` or `day`).
    pub bucket: AnalyticsBucket,
    /// Ordered chronological points inside the requested window.
    pub points: Vec<AnalyticsTimeseriesPoint>,
}

/// One grouped item in `GET /api/v1/business/analytics/breakdown`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsBreakdownItem {
    /// Group key (`model`, `channel`, or customer organization UUID string).
    pub key: String,
    /// Human-readable label (`model`, `channel`, or customer organization name).
    pub label: String,
    /// Total customer revenue for this group.
    pub revenue_minor: i64,
    /// Tracked revenue (turns with recorded supplier cost).
    pub tracked_revenue_minor: i64,
    /// Recorded upstream cost.
    pub upstream_cost_minor: i64,
    /// Gross margin (`trackedRevenueMinor - upstreamCostMinor`).
    pub gross_margin_minor: i64,
    /// Gross margin in basis points over `trackedRevenueMinor`, or `None`.
    pub gross_margin_bps: Option<i64>,
    /// Settled turns lacking upstream cost.
    pub untracked_cost_turns: i64,
    /// Total requests.
    pub requests: i64,
    /// Errored/refused requests.
    pub error_requests: i64,
    /// `true` when `grossMarginMinor < 0`.
    pub negative_margin: bool,
}

/// Response payload for `GET /api/v1/business/analytics/breakdown`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsBreakdown {
    /// Grouping axis used.
    pub by: AnalyticsBreakdownBy,
    /// Ranked breakdown rows.
    pub items: Vec<AnalyticsBreakdownItem>,
}

/// Category of real-time operational alert surfaced to operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnalyticsAlertKind {
    /// A model produced negative tracked margin over the recent 7-day window.
    NegativeMarginModel,
    /// A customer produced negative tracked margin over the recent 7-day window.
    NegativeMarginCustomer,
    /// An upstream channel credential was quarantined by `401`/`402`/`403` governance.
    QuarantinedCredential,
    /// A channel failed recent probes or has elevated recent error rates.
    UnhealthyChannel,
    /// Traffic settled with missing supplier cost (`upstream_cost_minor IS NULL`).
    MissingSupplierCost,
    /// Operator review backlog (refunds, disputes, mismatched orders, exception deposits).
    PendingBacklog,
}

/// Alert urgency level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnalyticsAlertSeverity {
    /// Immediate revenue loss or service disruption.
    Critical,
    /// Degraded margin coverage or pending queue needing review.
    Warning,
    /// Informational backlog or minor signal.
    Info,
}

/// One active operational alert item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsAlert {
    /// Alert class identifier.
    pub kind: AnalyticsAlertKind,
    /// Alert severity.
    pub severity: AnalyticsAlertSeverity,
    /// Target identifier (`model`, channel/credential, customer UUID, or queue name).
    pub subject: String,
    /// Concise human-readable explanation of the detected condition.
    pub message: String,
    /// Supporting numeric figure when applicable (loss minor units, error count, backlog count).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<i64>,
    /// Supporting monetary impact in minor units when applicable (e.g. negative margin loss).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub impact_minor: Option<i64>,
}

/// Response payload for `GET /api/v1/business/analytics/alerts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsAlerts {
    /// Server timestamp when alerts were evaluated.
    #[serde(with = "time::serde::rfc3339")]
    pub generated_at: OffsetDateTime,
    /// Active alerts sorted by severity then category.
    pub alerts: Vec<AnalyticsAlert>,
}
