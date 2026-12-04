//! Financial facts and cost-coverage read queries.

use std::collections::{BTreeSet, HashMap};

use sqlx::Row;
use time::Date;
use uuid::Uuid;

use super::{
    Bind, CostCoverage, CostCoverageDay, FactFilter, FinancialFacts, RATED_COLS, RatedRow,
    TimeBasis, Where, bind_all, bind_scalar, rated_row,
};
use crate::business_staff::{self as authority, BusinessCapability};
use crate::db::Db;
use crate::error::{self, WalletError};

impl Db {
    /// The tenant ids an `organization_id` filter resolves to — `usage_records`
    /// keys on the ledger tenant id, not the organization uuid. `None` spans
    /// every tenant (the business read).
    async fn fact_tenants(
        &self,
        organization_id: Option<Uuid>,
    ) -> Result<Vec<String>, WalletError> {
        match organization_id {
            Some(id) => Ok(sqlx::query_scalar(
                "SELECT tenant_id FROM oxsum.organizations WHERE organization_id = $1",
            )
            .bind(id)
            .fetch_all(self.pool())
            .await?),
            None => Ok(
                sqlx::query_scalar("SELECT tenant_id FROM oxsum.organizations")
                    .fetch_all(self.pool())
                    .await?,
            ),
        }
    }

    /// The usage WHERE fragment under the booking/payment clock — the period
    /// reads `u.settled_at::date` (for a metered charge, the settle instant is
    /// the payment instant; the money tables periodize on their own stamps).
    fn usage_clauses<'a>(
        filter: &'a FactFilter,
        tenants: &'a [String],
        w: &mut Where,
        binds: &mut Vec<Bind<'a>>,
    ) -> String {
        let mut sql = String::new();
        if filter.organization_id.is_some() {
            sql.push_str(&w.clause(" AND u.tenant_id = ANY(?)"));
            binds.push(Bind::Tenants(tenants));
        }
        if let Some(model) = &filter.model {
            sql.push_str(&w.clause(" AND u.model = ?"));
            binds.push(Bind::Text(model));
        }
        if let Some(channel) = &filter.channel {
            sql.push_str(&w.clause(" AND u.channel = ?"));
            binds.push(Bind::Text(channel));
        }
        if let Some(from) = filter.from {
            sql.push_str(&w.clause(" AND u.settled_at::date >= ?"));
            binds.push(Bind::Date(from));
        }
        if let Some(to) = filter.to {
            sql.push_str(&w.clause(" AND u.settled_at::date <= ?"));
            binds.push(Bind::Date(to));
        }
        sql
    }

    /// `usage`/`rated` under the booking or payment clock — one pass over
    /// `usage_records`, no ledger join.
    async fn usage_figures_booking(
        &self,
        filter: &FactFilter,
        tenants: &[String],
    ) -> Result<(i64, i64), WalletError> {
        let mut w = Where::new();
        let mut binds: Vec<Bind<'_>> = Vec::new();
        let clauses = Self::usage_clauses(filter, tenants, &mut w, &mut binds);
        let sql = format!(
            "SELECT {RATED_COLS} FROM oxsum.usage_records u \
             WHERE u.status = 'settled'{clauses}"
        );
        let query = bind_all(sqlx::query(sqlx::AssertSqlSafe(sql.clone())), &binds);
        let rows = query.fetch_all(self.pool()).await?;
        let mut usage_minor = 0_i64;
        let mut rated: Vec<RatedRow> = Vec::with_capacity(rows.len());
        for row in &rows {
            let r = rated_row(row)?;
            usage_minor += r.charged_minor;
            rated.push(r);
        }
        let rated_minor = self.rate_rows(&rated).await?;
        Ok((usage_minor, rated_minor))
    }

    /// `usage`/`rated` under the service clock — the period reads the
    /// actual-effect event's `booking_date` through a customer-scoped join
    /// against shared financial event rows.
    async fn usage_figures_service(
        &self,
        filter: &FactFilter,
        tenants: &[String],
    ) -> Result<(i64, i64), WalletError> {
        let mut usage_minor = 0_i64;
        let mut all_rated: Vec<RatedRow> = Vec::new();
        for tenant in tenants {
            let mut w = Where::new();
            let mut binds: Vec<Bind<'_>> = Vec::new();
            // tenant_id is always bound first on this per-tenant read.
            let mut sql = format!(
                "SELECT {RATED_COLS} FROM oxsum.usage_records u \
                 JOIN oxsum.financial_event_rows e ON e.entry_id = u.entry_id AND e.tenant_id=u.tenant_id \
                 WHERE u.tenant_id = {} AND u.status = 'settled'",
                w.clause("?")
            );
            binds.push(Bind::Text(tenant));
            if let Some(model) = &filter.model {
                sql.push_str(&w.clause(" AND u.model = ?"));
                binds.push(Bind::Text(model));
            }
            if let Some(channel) = &filter.channel {
                sql.push_str(&w.clause(" AND u.channel = ?"));
                binds.push(Bind::Text(channel));
            }
            if let Some(from) = filter.from {
                sql.push_str(&w.clause(" AND e.booking_date >= ?"));
                binds.push(Bind::Date(from));
            }
            if let Some(to) = filter.to {
                sql.push_str(&w.clause(" AND e.booking_date <= ?"));
                binds.push(Bind::Date(to));
            }
            let query = bind_all(sqlx::query(sqlx::AssertSqlSafe(sql.clone())), &binds);
            let rows = query.fetch_all(self.pool()).await?;
            for row in &rows {
                let r = rated_row(row)?;
                usage_minor += r.charged_minor;
                all_rated.push(r);
            }
        }
        let rated_minor = self.rate_rows(&all_rated).await?;
        Ok((usage_minor, rated_minor))
    }

    /// The period's usage figures: `usage` and `rated` read off the same
    /// settled rows so the two can never disagree on which turns count.
    async fn usage_figures(
        &self,
        filter: &FactFilter,
        tenants: &[String],
    ) -> Result<(i64, i64), WalletError> {
        match filter.time_basis {
            TimeBasis::Service => self.usage_figures_service(filter, tenants).await,
            _ => self.usage_figures_booking(filter, tenants).await,
        }
    }

    /// Re-prices the rows at their recorded catalog versions: one map load of
    /// the distinct `(channel, model, version)` prices, then `itemize` per
    /// row — the discount-free total is what `rated` sums.
    async fn rate_rows(&self, rows: &[RatedRow]) -> Result<i64, WalletError> {
        let mut wanted: BTreeSet<(String, String, i64)> = BTreeSet::new();
        for row in rows {
            wanted.insert((row.channel.clone(), row.model.clone(), row.price_version));
        }
        let mut prices: HashMap<(String, String, i64), crate::Price> = HashMap::new();
        for (channel, model, version) in wanted {
            if let Some(model_price) =
                crate::channels::price_row(self.pool(), &channel, &model, Some(version)).await?
            {
                prices.insert((channel, model, version), model_price.price);
            }
        }
        let mut rated = 0_i64;
        for row in rows {
            let key = (row.channel.clone(), row.model.clone(), row.price_version);
            rated += match prices.get(&key) {
                // `itemize` re-prices the recorded usage at the catalog rate —
                // no discount — under the version that billed it. A row whose
                // usage fails validation contributes its charged figure: the
                // bill already landed, so charged is the honest stand-in.
                Some(price) => price
                    .itemize(&row.usage, true)
                    .and_then(|charge| charge.total_minor())
                    .unwrap_or(row.charged_minor),
                None => row.charged_minor,
            };
        }
        Ok(rated)
    }

    /// Σ `subscription_draws.settled_minor` plus `plan_periods.consumed_minor`
    /// for the period — the entitlement figure: what the plan covered.
    async fn entitlement_minor(&self, filter: &FactFilter) -> Result<i64, WalletError> {
        let mut total = 0_i64;
        let mut w = Where::new();
        let mut binds: Vec<Bind<'_>> = Vec::new();
        let mut sql = String::from(
            "SELECT COALESCE(sum(d.settled_minor),0)::bigint \
             FROM oxsum.subscription_draws d \
             JOIN oxsum.org_subscriptions s ON s.subscription_id = d.subscription_id \
             WHERE d.settled_minor IS NOT NULL",
        );
        if let Some(org) = filter.organization_id {
            sql.push_str(&w.clause(" AND s.organization_id = ?"));
            binds.push(Bind::Uuid(org));
        }
        if let Some(from) = filter.from {
            sql.push_str(&w.clause(" AND d.settled_at::date >= ?"));
            binds.push(Bind::Date(from));
        }
        if let Some(to) = filter.to {
            sql.push_str(&w.clause(" AND d.settled_at::date <= ?"));
            binds.push(Bind::Date(to));
        }
        let query = bind_scalar(
            sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql.clone())),
            &binds,
        );
        total += query.fetch_one(self.pool()).await?;

        let mut w2 = Where::new();
        let mut binds2: Vec<Bind<'_>> = Vec::new();
        let mut sql2 = String::from(
            "SELECT COALESCE(sum(pp.consumed_minor),0)::bigint \
             FROM oxsum.plan_periods pp \
             JOIN oxsum.customer_plans cp ON cp.customer_plan_id = pp.customer_plan_id \
             WHERE true",
        );
        if let Some(org) = filter.organization_id {
            sql2.push_str(&w2.clause(" AND cp.organization_id = ?"));
            binds2.push(Bind::Uuid(org));
        }
        // A plan period overlapping the window contributes its consumed share —
        // the period boundaries are the entitlement's own grain.
        if let Some(from) = filter.from {
            sql2.push_str(&w2.clause(" AND pp.period_end::date >= ?"));
            binds2.push(Bind::Date(from));
        }
        if let Some(to) = filter.to {
            sql2.push_str(&w2.clause(" AND pp.period_start::date <= ?"));
            binds2.push(Bind::Date(to));
        }
        let query2 = bind_scalar(
            sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql2.clone())),
            &binds2,
        );
        total += query2.fetch_one(self.pool()).await?;
        Ok(total)
    }

    /// Cash in over the period: paid/fulfilled `payment_orders` plus credited
    /// `deposits`. `payment` basis reads `paid_at`/`updated_at`; the other
    /// bases read `created_at` — the cash's clock is its own.
    async fn funding_minor(&self, filter: &FactFilter) -> Result<i64, WalletError> {
        let order_col = match filter.time_basis {
            TimeBasis::Payment => "COALESCE(o.paid_at, o.updated_at)::date",
            _ => "o.created_at::date",
        };
        let mut w = Where::new();
        let mut binds: Vec<Bind<'_>> = Vec::new();
        let mut sql = "SELECT COALESCE(sum(o.amount_minor),0)::bigint \
             FROM oxsum.payment_orders o WHERE o.status IN ('paid','fulfilled')"
            .to_string();
        if let Some(org) = filter.organization_id {
            sql.push_str(&w.clause(" AND o.organization_id = ?"));
            binds.push(Bind::Uuid(org));
        }
        if let Some(from) = filter.from {
            sql.push_str(&w.clause(&format!(" AND {order_col} >= ?")));
            binds.push(Bind::Date(from));
        }
        if let Some(to) = filter.to {
            sql.push_str(&w.clause(&format!(" AND {order_col} <= ?")));
            binds.push(Bind::Date(to));
        }
        let query = bind_scalar(
            sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql.clone())),
            &binds,
        );
        let mut total = query.fetch_one(self.pool()).await?;

        let dep_col = match filter.time_basis {
            TimeBasis::Payment => "d.updated_at::date",
            _ => "d.created_at::date",
        };
        let mut w2 = Where::new();
        let mut binds2: Vec<Bind<'_>> = Vec::new();
        // Money-in is "the deposit net-credited the purchased pool": the
        // `entry_id` proves the credit ran, and a `reversed` deposit's
        // reversal took it back. The solana exception statuses — `overpaid`,
        // `refund_pending`, `refunded` — still carry that `entry_id` when the
        // opened amount credited (issue #1142); a `status='credited'`
        // predicate would silently drop them from cash-in.
        let mut sql2 = "SELECT COALESCE(sum(d.amount_minor),0)::bigint \
             FROM oxsum.deposits d \
             WHERE d.entry_id IS NOT NULL AND d.status <> 'reversed'"
            .to_string();
        if let Some(org) = filter.organization_id {
            sql2.push_str(&w2.clause(" AND d.organization_id = ?"));
            binds2.push(Bind::Uuid(org));
        }
        if let Some(from) = filter.from {
            sql2.push_str(&w2.clause(&format!(" AND {dep_col} >= ?")));
            binds2.push(Bind::Date(from));
        }
        if let Some(to) = filter.to {
            sql2.push_str(&w2.clause(&format!(" AND {dep_col} <= ?")));
            binds2.push(Bind::Date(to));
        }
        let query2 = bind_scalar(
            sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql2.clone())),
            &binds2,
        );
        total += query2.fetch_one(self.pool()).await?;
        Ok(total)
    }

    /// Legacy v1 billed/earned and collected: the journal figure and the
    /// part of it already settled, over the period the journal posted in.
    async fn journal_figures(&self, filter: &FactFilter) -> Result<(i64, i64), WalletError> {
        let mut w = Where::new();
        let mut binds: Vec<Bind<'_>> = Vec::new();
        let mut sql = String::from(
            "SELECT COALESCE(sum(j.total_minor),0)::bigint AS earned, \
                    COALESCE(sum(j.settled_minor),0)::bigint AS collected \
             FROM oxsum.invoice_journals j WHERE j.state IN ('posted','paid') AND j.accounting_policy_version=1",
        );
        if let Some(org) = filter.organization_id {
            sql.push_str(&w.clause(" AND j.organization_id = ?"));
            binds.push(Bind::Uuid(org));
        }
        if let Some(from) = filter.from {
            sql.push_str(&w.clause(" AND j.posted_at::date >= ?"));
            binds.push(Bind::Date(from));
        }
        if let Some(to) = filter.to {
            sql.push_str(&w.clause(" AND j.posted_at::date <= ?"));
            binds.push(Bind::Date(to));
        }
        let query = bind_all(sqlx::query(sqlx::AssertSqlSafe(sql.clone())), &binds);
        let row = query.fetch_one(self.pool()).await?;
        Ok((row.try_get("earned")?, row.try_get("collected")?))
    }

    /// Exact cash returns include late external facts even when their old
    /// terminal state remains failed. Historical recovery retains the original
    /// Cash date; its noncash correction cannot create another cash return.
    /// Other historical rows need a real sequenced Cash credit.
    async fn refund_minor(&self, filter: &FactFilter) -> Result<i64, WalletError> {
        let mut w = Where::new();
        let mut binds = Vec::new();
        let mut sql = String::from(
            "SELECT COALESCE(sum(e.cash_minor),0)::bigint FROM (SELECT organization_id,cash_minor,booked_at::date AS cash_on FROM oxsum.plan_refund_effects UNION ALL SELECT organization_id,cash_minor,cash_booking_date AS cash_on FROM oxsum.nonplan_refund_effects UNION ALL SELECT organization_id,cash_minor,booked_on AS cash_on FROM oxsum.statement_payment_effects WHERE kind='refund') e WHERE true",
        );
        if let Some(org) = filter.organization_id {
            sql.push_str(&w.clause(" AND e.organization_id=?"));
            binds.push(Bind::Uuid(org));
        }
        if let Some(from) = filter.from {
            sql.push_str(&w.clause(" AND e.cash_on>=?"));
            binds.push(Bind::Date(from));
        }
        if let Some(to) = filter.to {
            sql.push_str(&w.clause(" AND e.cash_on<=?"));
            binds.push(Bind::Date(to));
        }
        let mut total: i64 =
            bind_scalar(sqlx::query_scalar(sqlx::AssertSqlSafe(sql.clone())), &binds)
                .fetch_one(self.pool())
                .await?;
        for tenant in self.fact_tenants(filter.organization_id).await? {
            let mut w = Where::new();
            let mut binds = Vec::new();
            let mut sql = "SELECT COALESCE(SUM(CASE WHEN p.direction='C' THEN p.amount_minor ELSE -p.amount_minor END),0)::bigint FROM oxsum.financial_event_rows e JOIN oxsum.accounting_posting_rows p USING(business_id,customer_id,entry_id) JOIN oxsum.accounting_account_rows a USING(business_id,customer_id,account_index) WHERE e.tenant_id=$1 AND e.log_index IS NOT NULL AND a.path='Assets:Cash' AND p.layer='settled' AND e.entry_id IN (SELECT n.entry_id FROM oxsum.credit_notes n JOIN oxsum.refunds r USING(refund_id) JOIN oxsum.organizations o ON o.organization_id=r.organization_id WHERE o.tenant_id=$1 AND n.entry_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM oxsum.plan_refund_effects f WHERE f.refund_id=r.refund_id) AND NOT EXISTS(SELECT 1 FROM oxsum.nonplan_refund_effects f WHERE f.refund_id=r.refund_id) AND NOT EXISTS(SELECT 1 FROM oxsum.statement_payment_effects f WHERE f.kind='refund' AND f.source_ref=r.refund_id))".to_owned();
            binds.push(Bind::Text(&tenant));
            w.next = 2;
            if let Some(from) = filter.from {
                sql.push_str(&w.clause(" AND e.booking_date>=?"));
                binds.push(Bind::Date(from));
            }
            if let Some(to) = filter.to {
                sql.push_str(&w.clause(" AND e.booking_date<=?"));
                binds.push(Bind::Date(to));
            }
            let cash: i64 =
                bind_scalar(sqlx::query_scalar(sqlx::AssertSqlSafe(sql.clone())), &binds)
                    .fetch_one(self.pool())
                    .await?;
            total = total
                .checked_add(cash)
                .ok_or_else(|| error::invalid("refund total overflows"))?;
        }
        Ok(total)
    }

    async fn discount_minor(&self, filter: &FactFilter) -> Result<i64, WalletError> {
        let mut w = Where::new();
        let mut binds = Vec::new();
        let mut sql = String::from(
            "WITH RECURSIVE credit_origins(line_id,origin_id,source_ref) AS (SELECT line_id,line_id,source_ref FROM oxsum.invoice_journal_lines WHERE kind IN ('discount','promo_credit') UNION SELECT o.line_id,l.line_id,l.source_ref FROM credit_origins o JOIN oxsum.invoice_correction_lines c ON c.line_id=o.origin_id JOIN oxsum.invoice_journal_lines l ON l.line_id=c.source_line_id) SELECT -COALESCE(SUM(l.amount_minor),0)::bigint FROM oxsum.invoice_journal_lines l JOIN oxsum.invoice_journals j USING(journal_id) WHERE j.state<>'void' AND l.kind IN ('discount','promo_credit') AND NOT EXISTS(SELECT 1 FROM credit_origins o JOIN oxsum.credit_notes n ON n.credit_note_id=o.source_ref WHERE o.line_id=l.line_id AND n.refund_id IS NOT NULL)",
        );
        if let Some(org) = filter.organization_id {
            sql.push_str(&w.clause(" AND j.organization_id=?"));
            binds.push(Bind::Uuid(org));
        }
        if let Some(from) = filter.from {
            sql.push_str(&w.clause(" AND l.created_at::date>=?"));
            binds.push(Bind::Date(from));
        }
        if let Some(to) = filter.to {
            sql.push_str(&w.clause(" AND l.created_at::date<=?"));
            binds.push(Bind::Date(to));
        }
        Ok(
            bind_scalar(sqlx::query_scalar(sqlx::AssertSqlSafe(sql.clone())), &binds)
                .fetch_one(self.pool())
                .await?,
        )
    }

    async fn daily_plan_figures(
        &self,
        filter: &FactFilter,
    ) -> Result<crate::plan_recognition::Effect, WalletError> {
        let clock = match filter.time_basis {
            TimeBasis::Booking => "e.booked_on",
            TimeBasis::Service => "e.service_day",
            TimeBasis::Payment => "e.payment_on",
        };
        let mut w = Where::new();
        let mut binds = Vec::new();
        let mut sql = String::from(
            "SELECT COALESCE(SUM(e.billed_minor),0)::bigint AS billed,COALESCE(SUM(e.earned_minor),0)::bigint AS earned,COALESCE(SUM(e.deferred_minor),0)::bigint AS deferred,COALESCE(SUM(e.collected_minor),0)::bigint AS collected,COALESCE(SUM(e.receivable_minor),0)::bigint AS receivable FROM oxsum.plan_accounting_effects e JOIN oxsum.plan_accounting_periods a USING(plan_period_id) WHERE true",
        );
        if let Some(org) = filter.organization_id {
            sql.push_str(&w.clause(" AND a.organization_id=?"));
            binds.push(Bind::Uuid(org));
        }
        if let Some(from) = filter.from {
            sql.push_str(&w.clause(&format!(" AND {clock}>=?")));
            binds.push(Bind::Date(from));
        }
        if let Some(to) = filter.to {
            sql.push_str(&w.clause(&format!(" AND {clock}<=?")));
            binds.push(Bind::Date(to));
        }
        let row = bind_all(sqlx::query(sqlx::AssertSqlSafe(sql.clone())), &binds)
            .fetch_one(self.pool())
            .await?;
        Ok(crate::plan_recognition::Effect {
            billed: row.try_get("billed")?,
            earned: row.try_get("earned")?,
            deferred: row.try_get("deferred")?,
            collected: row.try_get("collected")?,
            receivable: row.try_get("receivable")?,
            ..crate::plan_recognition::Effect::default()
        })
    }

    /// The open receivable: `issued`/`past_due` plan statements'
    /// `total − paid` plus `posted` journals' `total − settled` where no live
    /// statement already surfaces the same receivable. Mixed-policy dispute
    /// lines follow their original journal source, bounded by remaining source
    /// debt and the receiving statement's actual outstanding amount.
    async fn receivable_minor(&self, filter: &FactFilter) -> Result<i64, WalletError> {
        let mut w = Where::new();
        let mut binds: Vec<Bind<'_>> = Vec::new();
        let mut sql = String::from(
            "SELECT COALESCE(SUM(CASE WHEN COALESCE(owner.accounting_policy_version,1)=1 THEN \
                GREATEST(s.total_minor-s.paid_minor,0)-LEAST(GREATEST(s.total_minor-s.paid_minor,0),COALESCE(daily.amount,0)) \
              ELSE LEAST(GREATEST(s.total_minor-s.paid_minor,0),COALESCE(legacy.amount,0)) END),0)::bigint \
             FROM oxsum.plan_statements s LEFT JOIN oxsum.invoice_journals owner ON owner.journal_id=s.journal_id \
             LEFT JOIN LATERAL (SELECT SUM(amount)::bigint AS amount FROM ( \
                SELECT LEAST(SUM(l.amount_minor),SUM(e.receivable_minor),MAX(GREATEST(j.total_minor-j.settled_minor,0))) AS amount \
                FROM oxsum.plan_statement_lines l JOIN oxsum.plan_accounting_effects e ON e.source_ref=l.source_ref AND e.kind='dispute' \
                JOIN oxsum.plan_accounting_periods a ON a.plan_period_id=e.plan_period_id \
                JOIN oxsum.invoice_journals j ON j.journal_id=a.journal_id \
                WHERE l.statement_id=s.statement_id AND l.kind='dispute_chargeback' AND j.state='posted' \
                GROUP BY j.journal_id) sources) daily ON true \
             LEFT JOIN LATERAL (SELECT SUM(amount)::bigint AS amount FROM ( \
                SELECT LEAST(SUM(l.amount_minor),MAX(GREATEST(j.total_minor-j.settled_minor,0))) AS amount \
                FROM oxsum.plan_statement_lines l JOIN oxsum.disputes d ON d.dispute_id=l.source_ref \
                JOIN oxsum.plan_periods p ON p.authorization_kind='payment_order' AND p.authorization_ref=d.order_id \
                JOIN oxsum.invoice_journals j ON j.plan_period_id=p.plan_period_id AND j.accounting_policy_version=1 AND j.state='posted' \
                WHERE l.statement_id=s.statement_id AND l.kind='dispute_chargeback' GROUP BY j.journal_id) sources) legacy ON true \
             WHERE s.state IN ('issued','past_due')",
        );
        if let Some(org) = filter.organization_id {
            sql.push_str(&w.clause(" AND s.organization_id = ?"));
            binds.push(Bind::Uuid(org));
        }
        if let Some(from) = filter.from {
            sql.push_str(&w.clause(" AND s.issued_at::date >= ?"));
            binds.push(Bind::Date(from));
        }
        if let Some(to) = filter.to {
            sql.push_str(&w.clause(" AND s.issued_at::date <= ?"));
            binds.push(Bind::Date(to));
        }
        let query = bind_scalar(
            sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql.clone())),
            &binds,
        );
        let mut total = query.fetch_one(self.pool()).await?;

        let mut w2 = Where::new();
        let mut binds2: Vec<Bind<'_>> = Vec::new();
        let mut sql2 = String::from(
            "SELECT COALESCE(sum(j.total_minor - j.settled_minor),0)::bigint \
             FROM oxsum.invoice_journals j \
             WHERE j.state = 'posted' AND j.accounting_policy_version=1 \
               AND NOT EXISTS (SELECT 1 FROM oxsum.plan_statements s \
                               WHERE s.journal_id = j.journal_id AND s.state <> 'void')",
        );
        if let Some(org) = filter.organization_id {
            sql2.push_str(&w2.clause(" AND j.organization_id = ?"));
            binds2.push(Bind::Uuid(org));
        }
        if let Some(from) = filter.from {
            sql2.push_str(&w2.clause(" AND j.posted_at::date >= ?"));
            binds2.push(Bind::Date(from));
        }
        if let Some(to) = filter.to {
            sql2.push_str(&w2.clause(" AND j.posted_at::date <= ?"));
            binds2.push(Bind::Date(to));
        }
        let query2 = bind_scalar(
            sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql2.clone())),
            &binds2,
        );
        total += query2.fetch_one(self.pool()).await?;
        Ok(total)
    }

    /// The financial figures for one filter — the read model both the
    /// staff `GET /api/v1/business/financial-facts` and the customer's
    /// `GET /api/v1/org/usage-report` project from. The customer's read is the
    /// same call with its own `organization_id` — a projection, never a
    /// second total.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn financial_facts(
        &self,
        filter: &FactFilter,
    ) -> Result<FinancialFacts, WalletError> {
        let tenants = self.fact_tenants(filter.organization_id).await?;
        let (usage_minor, rated_minor) = self.usage_figures(filter, &tenants).await?;
        let (legacy_billed, legacy_collected) = self.journal_figures(filter).await?;
        let daily = self.daily_plan_figures(filter).await?;
        let earned_minor = legacy_billed
            .checked_add(daily.earned)
            .ok_or_else(|| error::invalid("earned total overflows"))?;
        let billed_minor = legacy_billed
            .checked_add(daily.billed)
            .ok_or_else(|| error::invalid("billed total overflows"))?;
        let collected_minor = legacy_collected
            .checked_add(daily.collected)
            .ok_or_else(|| error::invalid("collected total overflows"))?;
        let deferred_minor = daily.deferred;
        let discount_minor = self.discount_minor(filter).await?;
        let (entitlement_minor, funding_minor, refund_minor, receivable_minor) = tokio::try_join!(
            self.entitlement_minor(filter),
            self.funding_minor(filter),
            self.refund_minor(filter),
            self.receivable_minor(filter)
        )?;
        let receivable_minor = receivable_minor
            .checked_add(daily.receivable)
            .ok_or_else(|| error::invalid("receivable total overflows"))?;
        let request_credits_minor: i64 = sqlx::query_scalar("SELECT COALESCE(sum(amount_minor),0)::bigint FROM oxsum.request_corrections WHERE ($1::uuid IS NULL OR organization_id=$1) AND ($2::date IS NULL OR booked_on >= $2) AND ($3::date IS NULL OR booked_on <= $3)")
            .bind(filter.organization_id).bind(filter.from).bind(filter.to).fetch_one(self.pool()).await?;
        Ok(FinancialFacts {
            usage_minor,
            request_credits_minor,
            rated_minor,
            entitlement_minor,
            funding_minor,
            earned_minor,
            billed_minor,
            deferred_minor,
            discount_minor,
            collected_minor,
            refund_minor,
            receivable_minor,
        })
    }

    /// The customer-scoped read: `GET /api/v1/org/usage-report` projects the
    /// same `financial_facts` under the caller's own organization, so the
    /// customer's total and the business's sum for that organization are the
    /// same figure by construction.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn org_usage_report(
        &self,
        organization_id: Uuid,
        from: Option<Date>,
        to: Option<Date>,
        time_basis: TimeBasis,
    ) -> Result<FinancialFacts, WalletError> {
        self.financial_facts(&FactFilter {
            organization_id: Some(organization_id),
            model: None,
            channel: None,
            from,
            to,
            time_basis,
        })
        .await
    }

    /// The business-scoped read: `GET /api/v1/business/financial-facts`,
    /// `ReportsRead` — a personal session, never a machine credential.
    ///
    /// # Errors
    ///
    /// Storage and authorization failures surface as [`WalletError`].
    pub async fn business_financial_facts(
        &self,
        token: &str,
        filter: &FactFilter,
    ) -> Result<FinancialFacts, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        tx.commit().await?;
        self.financial_facts(filter).await
    }

    /// The cost-coverage report: `cost_basis` counts and cost at summary
    /// grain plus the provider/day detail, scoped like the facts read.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn cost_coverage(
        &self,
        organization_id: Option<Uuid>,
        from: Option<Date>,
        to: Option<Date>,
    ) -> Result<CostCoverage, WalletError> {
        let tenants = self.fact_tenants(organization_id).await?;
        let mut coverage = CostCoverage::default();
        // Summary grain: one row per (cost_basis, status) bucket. NULL
        // `cost_basis` folds into `missing` — the same untracked the column's
        // NULL means.
        let mut w = Where::new();
        let mut binds: Vec<Bind<'_>> = Vec::new();
        let mut sql = String::from(
            "SELECT COALESCE(u.cost_basis,'missing') AS basis, u.status, \
                    count(*) AS turns, \
                    COALESCE(sum(u.upstream_cost_minor),0)::bigint AS cost_minor, \
                    count(*) FILTER (WHERE u.upstream_cost_minor IS NULL) AS untracked \
             FROM oxsum.usage_records u WHERE true",
        );
        if organization_id.is_some() {
            sql.push_str(&w.clause(" AND u.tenant_id = ANY(?)"));
            binds.push(Bind::Tenants(&tenants));
        }
        if let Some(from) = from {
            sql.push_str(&w.clause(" AND u.settled_at::date >= ?"));
            binds.push(Bind::Date(from));
        }
        if let Some(to) = to {
            sql.push_str(&w.clause(" AND u.settled_at::date <= ?"));
            binds.push(Bind::Date(to));
        }
        sql.push_str(" GROUP BY basis, u.status");
        let query = bind_all(sqlx::query(sqlx::AssertSqlSafe(sql.clone())), &binds);
        let rows = query.fetch_all(self.pool()).await?;
        for row in &rows {
            let basis: String = row.try_get("basis")?;
            let status: String = row.try_get("status")?;
            let turns: i64 = row.try_get("turns")?;
            let cost: i64 = row.try_get("cost_minor")?;
            let untracked: i64 = row.try_get("untracked")?;
            if status == "errored" {
                coverage.failed_attempts.errored += turns;
            } else if status == "refused" {
                coverage.failed_attempts.refused += turns;
            }
            let bucket = match basis.as_str() {
                "real_attempt" => &mut coverage.real_attempt,
                "cache_reuse" => &mut coverage.cache_reuse,
                "estimate" => &mut coverage.estimate,
                "provider_reconciled" => &mut coverage.provider_reconciled,
                _ => &mut coverage.missing,
            };
            bucket.turns += turns;
            bucket.cost_minor += cost;
            bucket.untracked_turns += untracked;
        }
        // Provider/day detail: (settled_at::date, channel, model).
        let mut w2 = Where::new();
        let mut binds2: Vec<Bind<'_>> = Vec::new();
        let mut sql2 = String::from(
            "SELECT u.settled_at::date AS service_date, u.channel, u.model, \
                    count(*) AS turns, \
                    COALESCE(sum(u.upstream_cost_minor),0)::bigint AS cost_minor, \
                    count(*) FILTER (WHERE u.upstream_attempts = 0) AS cache_reuse, \
                    count(*) FILTER (WHERE u.upstream_cost_minor IS NULL) AS untracked \
             FROM oxsum.usage_records u WHERE u.status = 'settled'",
        );
        if organization_id.is_some() {
            sql2.push_str(&w2.clause(" AND u.tenant_id = ANY(?)"));
            binds2.push(Bind::Tenants(&tenants));
        }
        if let Some(from) = from {
            sql2.push_str(&w2.clause(" AND u.settled_at::date >= ?"));
            binds2.push(Bind::Date(from));
        }
        if let Some(to) = to {
            sql2.push_str(&w2.clause(" AND u.settled_at::date <= ?"));
            binds2.push(Bind::Date(to));
        }
        sql2.push_str(
            " GROUP BY service_date, u.channel, u.model ORDER BY service_date, u.channel, u.model",
        );
        let query2 = bind_all(sqlx::query(sqlx::AssertSqlSafe(sql2.clone())), &binds2);
        let days = query2.fetch_all(self.pool()).await?;
        for row in &days {
            coverage.by_provider_day.push(CostCoverageDay {
                service_date: row.try_get("service_date")?,
                channel: row.try_get("channel")?,
                model: row.try_get("model")?,
                turns: row.try_get("turns")?,
                cost_minor: row.try_get("cost_minor")?,
                cache_reuse_turns: row.try_get("cache_reuse")?,
                untracked_turns: row.try_get("untracked")?,
            });
        }
        Ok(coverage)
    }

    /// The staff cost-coverage read — `ReportsRead`.
    ///
    /// # Errors
    ///
    /// Storage and authorization failures surface as [`WalletError`].
    pub async fn business_cost_coverage(
        &self,
        token: &str,
        organization_id: Option<Uuid>,
        from: Option<Date>,
        to: Option<Date>,
    ) -> Result<CostCoverage, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        tx.commit().await?;
        self.cost_coverage(organization_id, from, to).await
    }
}
