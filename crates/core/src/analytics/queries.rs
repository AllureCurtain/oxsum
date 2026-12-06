//! PostgreSQL aggregation queries for business margin & operational analytics.

use std::cmp::Ordering;

use sqlx::Row;
use time::{Duration, OffsetDateTime};

use crate::{
    BusinessCapability, Db, WalletError, business_staff as authority, estimated_margin_bps,
};

use super::types::{
    AnalyticsAlert, AnalyticsAlertKind, AnalyticsAlertSeverity, AnalyticsAlerts,
    AnalyticsBreakdown, AnalyticsBreakdownBy, AnalyticsBreakdownItem, AnalyticsBreakdownQuery,
    AnalyticsBucket, AnalyticsOverview, AnalyticsSort, AnalyticsTimeseries,
    AnalyticsTimeseriesPoint, AnalyticsWindowQuery,
};

const MAX_BREAKDOWN_LIMIT: i64 = 200;
const DEFAULT_BREAKDOWN_LIMIT: i64 = 50;

fn cmp_margin_asc(a: &AnalyticsBreakdownItem, b: &AnalyticsBreakdownItem) -> Ordering {
    a.gross_margin_minor
        .cmp(&b.gross_margin_minor)
        .then_with(|| b.revenue_minor.cmp(&a.revenue_minor))
        .then_with(|| a.key.cmp(&b.key))
}

impl Db {
    /// Computes real-time revenue, tracked supplier cost, gross margin, token,
    /// collected cash, active customer, and open-hold metrics for a Business window.
    ///
    /// # Errors
    ///
    /// [`WalletError::Forbidden`] if lacking [`BusinessCapability::ReportsRead`],
    /// [`WalletError::InvalidInput`] on invalid custom window bounds, or storage errors.
    pub async fn analytics_overview(
        &self,
        token: &str,
        query: &AnalyticsWindowQuery,
    ) -> Result<AnalyticsOverview, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        let now: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(tx.connection())
            .await?;
        let (window_start, window_end) = query.resolve(now)?;

        let usage = sqlx::query(
            "SELECT \
                COALESCE(SUM(u.charged_minor), 0)::bigint AS total_revenue_minor, \
                COALESCE(SUM(u.charged_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0)::bigint AS tracked_revenue_minor, \
                COALESCE(SUM(u.upstream_cost_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0)::bigint AS upstream_cost_minor, \
                COUNT(*) FILTER (WHERE u.status = 'settled' AND u.upstream_cost_minor IS NULL) AS untracked_cost_turns, \
                COUNT(*) AS total_requests, \
                COUNT(*) FILTER (WHERE u.status = 'settled') AS succeeded_requests, \
                COUNT(*) FILTER (WHERE u.status IN ('errored', 'refused')) AS error_requests, \
                COALESCE(SUM(u.input_tokens), 0)::bigint AS total_input_tokens, \
                COALESCE(SUM(u.output_tokens), 0)::bigint AS total_output_tokens, \
                COALESCE(SUM(u.cached_tokens), 0)::bigint AS total_cached_tokens, \
                COUNT(DISTINCT o.organization_id) AS active_customers \
             FROM oxsum.usage_records u \
             JOIN oxsum.organizations o ON o.tenant_id = u.tenant_id \
             JOIN oxsum.customer_profiles cp ON cp.organization_id = o.organization_id \
                 AND cp.business_id = $1 \
             WHERE u.settled_at >= $2 AND u.settled_at < $3",
        )
        .bind(business)
        .bind(window_start)
        .bind(window_end)
        .fetch_one(tx.connection())
        .await?;

        let order_cash: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(amount_minor), 0)::bigint \
             FROM oxsum.payment_orders \
             WHERE business_id = $1 \
               AND status IN ('paid', 'fulfilled') \
               AND COALESCE(paid_at, updated_at) >= $2 \
               AND COALESCE(paid_at, updated_at) < $3",
        )
        .bind(business)
        .bind(window_start)
        .bind(window_end)
        .fetch_one(tx.connection())
        .await?;

        let deposit_cash: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(d.amount_minor), 0)::bigint \
             FROM oxsum.deposits d \
             JOIN oxsum.customer_profiles cp ON cp.organization_id = d.organization_id \
                 AND cp.business_id = $1 \
             WHERE d.entry_id IS NOT NULL \
               AND d.rail <> 'redemption' \
               AND d.updated_at >= $2 AND d.updated_at < $3 \
               AND NOT EXISTS (SELECT 1 FROM oxsum.payment_orders po WHERE po.order_id = d.deposit_id)",
        )
        .bind(business)
        .bind(window_start)
        .bind(window_end)
        .fetch_one(tx.connection())
        .await?;

        let current_open_hold_minor: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(h.freeze_minor), 0)::bigint \
             FROM oxsum.open_holds h \
             JOIN oxsum.organizations o ON o.tenant_id = h.tenant_id \
             JOIN oxsum.customer_profiles cp ON cp.organization_id = o.organization_id \
                 AND cp.business_id = $1",
        )
        .bind(business)
        .fetch_one(tx.connection())
        .await?;

        let total_revenue_minor: i64 = usage.try_get("total_revenue_minor")?;
        let tracked_revenue_minor: i64 = usage.try_get("tracked_revenue_minor")?;
        let upstream_cost_minor: i64 = usage.try_get("upstream_cost_minor")?;
        let gross_margin_minor = tracked_revenue_minor.saturating_sub(upstream_cost_minor);
        let gross_margin_bps = estimated_margin_bps(upstream_cost_minor, tracked_revenue_minor);
        let collected_cash_minor = order_cash.saturating_add(deposit_cash);

        tx.commit().await?;
        Ok(AnalyticsOverview {
            window_start,
            window_end,
            total_revenue_minor,
            tracked_revenue_minor,
            upstream_cost_minor,
            gross_margin_minor,
            gross_margin_bps,
            untracked_cost_turns: usage.try_get("untracked_cost_turns")?,
            total_requests: usage.try_get("total_requests")?,
            succeeded_requests: usage.try_get("succeeded_requests")?,
            error_requests: usage.try_get("error_requests")?,
            total_input_tokens: usage.try_get("total_input_tokens")?,
            total_output_tokens: usage.try_get("total_output_tokens")?,
            total_cached_tokens: usage.try_get("total_cached_tokens")?,
            collected_cash_minor,
            active_customers: usage.try_get("active_customers")?,
            current_open_hold_minor,
        })
    }

    /// Computes chronological hourly or daily revenue/cost/margin timeseries points.
    ///
    /// # Errors
    ///
    /// [`WalletError::Forbidden`] if lacking [`BusinessCapability::ReportsRead`],
    /// [`WalletError::InvalidInput`] on invalid window bounds, or storage errors.
    pub async fn analytics_timeseries(
        &self,
        token: &str,
        query: &AnalyticsWindowQuery,
        bucket: AnalyticsBucket,
    ) -> Result<AnalyticsTimeseries, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        let now: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(tx.connection())
            .await?;
        let (window_start, window_end) = query.resolve(now)?;
        let unit = match bucket {
            AnalyticsBucket::Hour => "hour",
            AnalyticsBucket::Day => "day",
        };

        let rows = sqlx::query(
            "SELECT \
                (date_trunc($4, u.settled_at AT TIME ZONE 'UTC') AT TIME ZONE 'UTC') AS bucket_start, \
                COALESCE(SUM(u.charged_minor), 0)::bigint AS revenue_minor, \
                COALESCE(SUM(u.charged_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0)::bigint AS tracked_revenue_minor, \
                COALESCE(SUM(u.upstream_cost_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0)::bigint AS upstream_cost_minor, \
                COUNT(*) FILTER (WHERE u.status = 'settled' AND u.upstream_cost_minor IS NULL) AS untracked_cost_turns, \
                COUNT(*) AS requests, \
                COUNT(*) FILTER (WHERE u.status IN ('errored', 'refused')) AS error_requests, \
                COALESCE(SUM(u.input_tokens), 0)::bigint AS input_tokens, \
                COALESCE(SUM(u.output_tokens), 0)::bigint AS output_tokens, \
                COALESCE(SUM(u.cached_tokens), 0)::bigint AS cached_tokens \
             FROM oxsum.usage_records u \
             JOIN oxsum.organizations o ON o.tenant_id = u.tenant_id \
             JOIN oxsum.customer_profiles cp ON cp.organization_id = o.organization_id \
                 AND cp.business_id = $1 \
             WHERE u.settled_at >= $2 AND u.settled_at < $3 \
             GROUP BY 1 \
             ORDER BY 1 ASC",
        )
        .bind(business)
        .bind(window_start)
        .bind(window_end)
        .bind(unit)
        .fetch_all(tx.connection())
        .await?;

        let mut points = Vec::with_capacity(rows.len());
        for row in rows {
            let tracked_revenue_minor: i64 = row.try_get("tracked_revenue_minor")?;
            let upstream_cost_minor: i64 = row.try_get("upstream_cost_minor")?;
            points.push(AnalyticsTimeseriesPoint {
                bucket_start: row.try_get("bucket_start")?,
                revenue_minor: row.try_get("revenue_minor")?,
                tracked_revenue_minor,
                upstream_cost_minor,
                gross_margin_minor: tracked_revenue_minor.saturating_sub(upstream_cost_minor),
                untracked_cost_turns: row.try_get("untracked_cost_turns")?,
                requests: row.try_get("requests")?,
                error_requests: row.try_get("error_requests")?,
                input_tokens: row.try_get("input_tokens")?,
                output_tokens: row.try_get("output_tokens")?,
                cached_tokens: row.try_get("cached_tokens")?,
            });
        }

        tx.commit().await?;
        Ok(AnalyticsTimeseries { bucket, points })
    }

    /// Computes revenue/cost/margin breakdown grouped by model, channel, or customer.
    ///
    /// # Errors
    ///
    /// [`WalletError::Forbidden`] if lacking [`BusinessCapability::ReportsRead`],
    /// [`WalletError::InvalidInput`] on invalid window or limit, or storage errors.
    pub async fn analytics_breakdown(
        &self,
        token: &str,
        query: &AnalyticsBreakdownQuery,
    ) -> Result<AnalyticsBreakdown, WalletError> {
        let limit = query.limit.unwrap_or(DEFAULT_BREAKDOWN_LIMIT);
        if !(1..=MAX_BREAKDOWN_LIMIT).contains(&limit) {
            return Err(WalletError::InvalidInput(format!(
                "breakdown limit must be 1..={MAX_BREAKDOWN_LIMIT}"
            )));
        }

        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        let now: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(tx.connection())
            .await?;
        let (window_start, window_end) = query.window.resolve(now)?;

        let sql = match query.by {
            AnalyticsBreakdownBy::Model => {
                "SELECT \
                    u.model AS group_key, \
                    u.model AS group_label, \
                    COALESCE(SUM(u.charged_minor), 0)::bigint AS revenue_minor, \
                    COALESCE(SUM(u.charged_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0)::bigint AS tracked_revenue_minor, \
                    COALESCE(SUM(u.upstream_cost_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0)::bigint AS upstream_cost_minor, \
                    COUNT(*) FILTER (WHERE u.status = 'settled' AND u.upstream_cost_minor IS NULL) AS untracked_cost_turns, \
                    COUNT(*) AS requests, \
                    COUNT(*) FILTER (WHERE u.status IN ('errored', 'refused')) AS error_requests \
                 FROM oxsum.usage_records u \
                 JOIN oxsum.organizations o ON o.tenant_id = u.tenant_id \
                 JOIN oxsum.customer_profiles cp ON cp.organization_id = o.organization_id \
                     AND cp.business_id = $1 \
                 WHERE u.settled_at >= $2 AND u.settled_at < $3 \
                 GROUP BY u.model"
            }
            AnalyticsBreakdownBy::Channel => {
                "SELECT \
                    u.channel AS group_key, \
                    u.channel AS group_label, \
                    COALESCE(SUM(u.charged_minor), 0)::bigint AS revenue_minor, \
                    COALESCE(SUM(u.charged_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0)::bigint AS tracked_revenue_minor, \
                    COALESCE(SUM(u.upstream_cost_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0)::bigint AS upstream_cost_minor, \
                    COUNT(*) FILTER (WHERE u.status = 'settled' AND u.upstream_cost_minor IS NULL) AS untracked_cost_turns, \
                    COUNT(*) AS requests, \
                    COUNT(*) FILTER (WHERE u.status IN ('errored', 'refused')) AS error_requests \
                 FROM oxsum.usage_records u \
                 JOIN oxsum.organizations o ON o.tenant_id = u.tenant_id \
                 JOIN oxsum.customer_profiles cp ON cp.organization_id = o.organization_id \
                     AND cp.business_id = $1 \
                 WHERE u.settled_at >= $2 AND u.settled_at < $3 \
                 GROUP BY u.channel"
            }
            AnalyticsBreakdownBy::Customer => {
                "SELECT \
                    o.organization_id::text AS group_key, \
                    o.name AS group_label, \
                    COALESCE(SUM(u.charged_minor), 0)::bigint AS revenue_minor, \
                    COALESCE(SUM(u.charged_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0)::bigint AS tracked_revenue_minor, \
                    COALESCE(SUM(u.upstream_cost_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0)::bigint AS upstream_cost_minor, \
                    COUNT(*) FILTER (WHERE u.status = 'settled' AND u.upstream_cost_minor IS NULL) AS untracked_cost_turns, \
                    COUNT(*) AS requests, \
                    COUNT(*) FILTER (WHERE u.status IN ('errored', 'refused')) AS error_requests \
                 FROM oxsum.usage_records u \
                 JOIN oxsum.organizations o ON o.tenant_id = u.tenant_id \
                 JOIN oxsum.customer_profiles cp ON cp.organization_id = o.organization_id \
                     AND cp.business_id = $1 \
                 WHERE u.settled_at >= $2 AND u.settled_at < $3 \
                 GROUP BY o.organization_id, o.name"
            }
        };

        let rows = sqlx::query(sql)
            .bind(business)
            .bind(window_start)
            .bind(window_end)
            .fetch_all(tx.connection())
            .await?;

        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let tracked_revenue_minor: i64 = row.try_get("tracked_revenue_minor")?;
            let upstream_cost_minor: i64 = row.try_get("upstream_cost_minor")?;
            let gross_margin_minor = tracked_revenue_minor.saturating_sub(upstream_cost_minor);
            items.push(AnalyticsBreakdownItem {
                key: row.try_get("group_key")?,
                label: row.try_get("group_label")?,
                revenue_minor: row.try_get("revenue_minor")?,
                tracked_revenue_minor,
                upstream_cost_minor,
                gross_margin_minor,
                gross_margin_bps: estimated_margin_bps(upstream_cost_minor, tracked_revenue_minor),
                untracked_cost_turns: row.try_get("untracked_cost_turns")?,
                requests: row.try_get("requests")?,
                error_requests: row.try_get("error_requests")?,
                negative_margin: gross_margin_minor < 0,
            });
        }

        items.sort_by(|a, b| match query.sort {
            AnalyticsSort::MarginAsc => cmp_margin_asc(a, b),
            AnalyticsSort::MarginDesc => b
                .gross_margin_minor
                .cmp(&a.gross_margin_minor)
                .then_with(|| b.revenue_minor.cmp(&a.revenue_minor))
                .then_with(|| a.key.cmp(&b.key)),
            AnalyticsSort::RevenueDesc => b
                .revenue_minor
                .cmp(&a.revenue_minor)
                .then_with(|| a.key.cmp(&b.key)),
            AnalyticsSort::CostDesc => b
                .upstream_cost_minor
                .cmp(&a.upstream_cost_minor)
                .then_with(|| a.key.cmp(&b.key)),
            AnalyticsSort::RequestsDesc => {
                b.requests.cmp(&a.requests).then_with(|| a.key.cmp(&b.key))
            }
        });
        if let Ok(cap) = usize::try_from(limit) {
            items.truncate(cap);
        }

        tx.commit().await?;
        Ok(AnalyticsBreakdown {
            by: query.by,
            items,
        })
    }

    /// Evaluates active margin, credential quarantine, channel health, missing-cost,
    /// and financial backlog alerts for the Business operator.
    ///
    /// # Errors
    ///
    /// [`WalletError::Forbidden`] if lacking [`BusinessCapability::ReportsRead`], or storage errors.
    pub async fn analytics_alerts(&self, token: &str) -> Result<AnalyticsAlerts, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        let now: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(tx.connection())
            .await?;
        let since_7d = now - Duration::days(7);
        let since_24h = now - Duration::hours(24);
        let mut alerts = Vec::new();

        // 1a. Negative-margin models (last 7d).
        let neg_models = sqlx::query(
            "SELECT \
                u.model, \
                (COALESCE(SUM(u.charged_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0) \
                 - COALESCE(SUM(u.upstream_cost_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0))::bigint AS margin_minor, \
                COUNT(*) AS requests \
             FROM oxsum.usage_records u \
             JOIN oxsum.organizations o ON o.tenant_id = u.tenant_id \
             JOIN oxsum.customer_profiles cp ON cp.organization_id = o.organization_id \
                 AND cp.business_id = $1 \
             WHERE u.settled_at >= $2 \
             GROUP BY u.model \
             HAVING COALESCE(SUM(u.charged_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0) \
                  - COALESCE(SUM(u.upstream_cost_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0) < 0 \
             ORDER BY margin_minor ASC \
             LIMIT 25",
        )
        .bind(business)
        .bind(since_7d)
        .fetch_all(tx.connection())
        .await?;
        for row in neg_models {
            let model: String = row.try_get("model")?;
            let margin_minor: i64 = row.try_get("margin_minor")?;
            let requests: i64 = row.try_get("requests")?;
            alerts.push(AnalyticsAlert {
                kind: AnalyticsAlertKind::NegativeMarginModel,
                severity: AnalyticsAlertSeverity::Critical,
                subject: model.clone(),
                message: format!("Model `{model}` has negative 7d gross margin"),
                count: Some(requests),
                impact_minor: Some(margin_minor),
            });
        }

        // 1b. Negative-margin customers (last 7d).
        let neg_customers = sqlx::query(
            "SELECT \
                o.organization_id::text AS org_id, \
                o.name AS org_name, \
                (COALESCE(SUM(u.charged_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0) \
                 - COALESCE(SUM(u.upstream_cost_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0))::bigint AS margin_minor, \
                COUNT(*) AS requests \
             FROM oxsum.usage_records u \
             JOIN oxsum.organizations o ON o.tenant_id = u.tenant_id \
             JOIN oxsum.customer_profiles cp ON cp.organization_id = o.organization_id \
                 AND cp.business_id = $1 \
             WHERE u.settled_at >= $2 \
             GROUP BY o.organization_id, o.name \
             HAVING COALESCE(SUM(u.charged_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0) \
                  - COALESCE(SUM(u.upstream_cost_minor) FILTER (WHERE u.upstream_cost_minor IS NOT NULL), 0) < 0 \
             ORDER BY margin_minor ASC \
             LIMIT 25",
        )
        .bind(business)
        .bind(since_7d)
        .fetch_all(tx.connection())
        .await?;
        for row in neg_customers {
            let org_id: String = row.try_get("org_id")?;
            let org_name: String = row.try_get("org_name")?;
            let margin_minor: i64 = row.try_get("margin_minor")?;
            let requests: i64 = row.try_get("requests")?;
            alerts.push(AnalyticsAlert {
                kind: AnalyticsAlertKind::NegativeMarginCustomer,
                severity: AnalyticsAlertSeverity::Critical,
                subject: org_id,
                message: format!("Customer `{org_name}` has negative 7d gross margin"),
                count: Some(requests),
                impact_minor: Some(margin_minor),
            });
        }

        // 2. Quarantined upstream credentials (401/402/403 governance).
        let quarantined = sqlx::query(
            "SELECT c.name AS channel, cc.api_key_last4, ga.reason \
             FROM oxsum.gateway_alerts ga \
             JOIN oxsum.channel_credentials cc ON cc.credential_id = ga.credential_id \
             JOIN oxsum.channels c ON c.channel_id = cc.channel_id \
             ORDER BY ga.observed_at DESC \
             LIMIT 50",
        )
        .fetch_all(tx.connection())
        .await?;
        for row in quarantined {
            let channel: String = row.try_get("channel")?;
            let last4: String = row.try_get("api_key_last4")?;
            let reason: String = row.try_get("reason")?;
            alerts.push(AnalyticsAlert {
                kind: AnalyticsAlertKind::QuarantinedCredential,
                severity: AnalyticsAlertSeverity::Critical,
                subject: format!("{channel}:*{last4}"),
                message: format!(
                    "Channel `{channel}` credential ending `{last4}` quarantined ({reason})"
                ),
                count: Some(1),
                impact_minor: None,
            });
        }

        // 3. Unhealthy channels from gateway probes or elevated 24h error ratio.
        let unhealthy_probes = sqlx::query(
            "SELECT DISTINCT ON (c.name) c.name AS channel, gp.state, gp.model \
             FROM oxsum.gateway_probes gp \
             JOIN oxsum.channel_credentials cc ON cc.credential_id = gp.credential_id \
             JOIN oxsum.channels c ON c.channel_id = cc.channel_id \
             WHERE gp.state <> 'healthy' \
             ORDER BY c.name, gp.checked_at DESC",
        )
        .fetch_all(tx.connection())
        .await?;
        for row in unhealthy_probes {
            let channel: String = row.try_get("channel")?;
            let state: String = row.try_get("state")?;
            let model: String = row.try_get("model")?;
            alerts.push(AnalyticsAlert {
                kind: AnalyticsAlertKind::UnhealthyChannel,
                severity: AnalyticsAlertSeverity::Warning,
                subject: channel.clone(),
                message: format!("Channel `{channel}` probe for `{model}` is `{state}`"),
                count: Some(1),
                impact_minor: None,
            });
        }

        let high_err_channels = sqlx::query(
            "SELECT \
                u.channel, \
                COUNT(*) FILTER (WHERE u.status IN ('errored', 'refused')) AS err_count, \
                COUNT(*) AS total_count \
             FROM oxsum.usage_records u \
             JOIN oxsum.organizations o ON o.tenant_id = u.tenant_id \
             JOIN oxsum.customer_profiles cp ON cp.organization_id = o.organization_id \
                 AND cp.business_id = $1 \
             WHERE u.settled_at >= $2 \
             GROUP BY u.channel \
             HAVING COUNT(*) FILTER (WHERE u.status IN ('errored', 'refused')) >= 3 \
                AND COUNT(*) FILTER (WHERE u.status IN ('errored', 'refused')) * 4 > COUNT(*)",
        )
        .bind(business)
        .bind(since_24h)
        .fetch_all(tx.connection())
        .await?;
        for row in high_err_channels {
            let channel: String = row.try_get("channel")?;
            let err_count: i64 = row.try_get("err_count")?;
            let total_count: i64 = row.try_get("total_count")?;
            alerts.push(AnalyticsAlert {
                kind: AnalyticsAlertKind::UnhealthyChannel,
                severity: AnalyticsAlertSeverity::Warning,
                subject: channel.clone(),
                message: format!(
                    "Channel `{channel}` saw {err_count}/{total_count} error turns in the last 24h"
                ),
                count: Some(err_count),
                impact_minor: None,
            });
        }

        // 4. Settled traffic missing supplier cost.
        let untracked_models = sqlx::query(
            "SELECT \
                u.model, \
                COUNT(*) FILTER (WHERE u.status = 'settled' AND u.upstream_cost_minor IS NULL) AS untracked_turns \
             FROM oxsum.usage_records u \
             JOIN oxsum.organizations o ON o.tenant_id = u.tenant_id \
             JOIN oxsum.customer_profiles cp ON cp.organization_id = o.organization_id \
                 AND cp.business_id = $1 \
             WHERE u.settled_at >= $2 \
             GROUP BY u.model \
             HAVING COUNT(*) FILTER (WHERE u.status = 'settled' AND u.upstream_cost_minor IS NULL) > 0 \
             ORDER BY untracked_turns DESC \
             LIMIT 25",
        )
        .bind(business)
        .bind(since_7d)
        .fetch_all(tx.connection())
        .await?;
        for row in untracked_models {
            let model: String = row.try_get("model")?;
            let untracked_turns: i64 = row.try_get("untracked_turns")?;
            alerts.push(AnalyticsAlert {
                kind: AnalyticsAlertKind::MissingSupplierCost,
                severity: AnalyticsAlertSeverity::Warning,
                subject: model.clone(),
                message: format!(
                    "Model `{model}` settled {untracked_turns} turn(s) without recorded supplier cost"
                ),
                count: Some(untracked_turns),
                impact_minor: None,
            });
        }

        // 5. Pending financial / review backlog.
        let pending_refunds: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM oxsum.refunds \
             WHERE business_id = $1 AND state IN ('requested', 'provider_pending')",
        )
        .bind(business)
        .fetch_one(tx.connection())
        .await?;
        let open_disputes: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) \
             FROM oxsum.disputes d \
             JOIN oxsum.customer_profiles cp ON cp.organization_id = d.organization_id \
                 AND cp.business_id = $1 \
             WHERE d.state IN ('opened', 'evidence_due')",
        )
        .bind(business)
        .fetch_one(tx.connection())
        .await?;
        let attention_orders: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM oxsum.payment_orders \
             WHERE business_id = $1 AND status = 'needs_attention'",
        )
        .bind(business)
        .fetch_one(tx.connection())
        .await?;
        let exception_deposits: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) \
             FROM oxsum.deposits d \
             JOIN oxsum.customer_profiles cp ON cp.organization_id = d.organization_id \
                 AND cp.business_id = $1 \
             WHERE d.status IN ('underpaid', 'overpaid', 'late', 'flagged', 'refund_pending')",
        )
        .bind(business)
        .fetch_one(tx.connection())
        .await?;

        for (subject, label, count) in [
            ("refunds", "pending refund request(s)", pending_refunds),
            ("disputes", "open dispute(s)", open_disputes),
            (
                "payment_orders",
                "payment order(s) needing attention",
                attention_orders,
            ),
            (
                "deposits",
                "exception crypto/deposit row(s)",
                exception_deposits,
            ),
        ] {
            if count > 0 {
                alerts.push(AnalyticsAlert {
                    kind: AnalyticsAlertKind::PendingBacklog,
                    severity: AnalyticsAlertSeverity::Info,
                    subject: subject.into(),
                    message: format!("{count} {label} awaiting operator review"),
                    count: Some(count),
                    impact_minor: None,
                });
            }
        }

        tx.commit().await?;
        Ok(AnalyticsAlerts {
            generated_at: now,
            alerts,
        })
    }
}
