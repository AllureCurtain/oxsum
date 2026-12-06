//! Business-scoped real-time margin, usage, and operational alert analytics.

mod queries;
mod types;

pub use types::{
    AnalyticsAlert, AnalyticsAlertKind, AnalyticsAlertSeverity, AnalyticsAlerts,
    AnalyticsBreakdown, AnalyticsBreakdownBy, AnalyticsBreakdownItem, AnalyticsBreakdownQuery,
    AnalyticsBucket, AnalyticsOverview, AnalyticsSort, AnalyticsTimeseries,
    AnalyticsTimeseriesPoint, AnalyticsWindowKind, AnalyticsWindowQuery,
};
