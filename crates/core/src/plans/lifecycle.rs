//! Customer plan period activation, cancellation, scheduling, and rollover.

use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use super::helpers::{
    close_open_plan_period, customer_plan_in, insert_plan_period, lock_plan_change_in,
    open_subscription_in, roll_subscription_window_in, sold_plan_from_row,
};
use super::{CustomerPlan, CustomerPlanState, PeriodAuthorization, invalid, period_end_for};
use crate::db::Db;
use crate::error::WalletError;

impl Db {
    /// Activates the period a payment order funded — the `plan_period`
    /// fulfillment arm. The order's `purpose_ref` names the `customer_plans`
    /// row it buys for: period 0 for a `pending_payment` bind, or the next
    /// index for a `renewal_pending`/`past_due` one. The period row, the quota
    /// engine's bind or rollover, and the customer plan's state move inside
    /// one transaction — a timer never writes them.
    ///
    /// Idempotent under the order id: a replayed fulfillment finds the period
    /// it already authorized (the `(authorization_kind, authorization_ref)`
    /// unique pair) and returns the standing plan.
    ///
    /// # Errors
    ///
    /// [`WalletError::NotFound`] for an order naming no live plan;
    /// [`WalletError::Conflict`] for a paid order on a cancelled or expired
    /// plan; storage failures surface as [`WalletError`].
    pub async fn activate_plan_period(
        &self,
        order_id: Uuid,
        customer_plan_id: Uuid,
    ) -> Result<CustomerPlan, WalletError> {
        self.activate_plan_period_with_clock(order_id, customer_plan_id, None)
            .await
    }

    #[cfg(test)]
    pub(crate) async fn activate_plan_period_at(
        &self,
        order_id: Uuid,
        customer_plan_id: Uuid,
        now: OffsetDateTime,
    ) -> Result<CustomerPlan, WalletError> {
        self.activate_plan_period_with_clock(order_id, customer_plan_id, Some(now))
            .await
    }

    async fn activate_plan_period_with_clock(
        &self,
        order_id: Uuid,
        customer_plan_id: Uuid,
        controlled_now: Option<OffsetDateTime>,
    ) -> Result<CustomerPlan, WalletError> {
        self.start_accounting().await?;
        let organization: Uuid = sqlx::query_scalar(
            "SELECT organization_id FROM oxsum.payment_orders WHERE order_id=$1",
        )
        .bind(order_id)
        .fetch_optional(self.pool())
        .await?
        .ok_or_else(|| WalletError::NotFound("payment order".into()))?;
        let mut tx = crate::FinancialOp::for_customer(self.pool(), organization).await?;
        tx.lock_organization(organization).await?;
        let wallet = self.journal_wallet(&mut tx, organization).await?;
        let result = self
            .activate_plan_period_in(&mut tx, &wallet, order_id, customer_plan_id, controlled_now)
            .await?;
        tx.commit().await?;
        Ok(result)
    }

    pub(crate) async fn activate_plan_period_in(
        &self,
        tx: &mut crate::FinancialOp,
        wallet: &crate::Wallet,
        order_id: Uuid,
        customer_plan_id: Uuid,
        controlled_now: Option<OffsetDateTime>,
    ) -> Result<CustomerPlan, WalletError> {
        wallet.lock_append_in(tx).await?;
        // Match the paid fact before taking entitlement locks. The subscription
        // advisory lock precedes its row and the customer-plan row, matching
        // admission and the boundary worker so renewal cannot deadlock them.
        let order = crate::payment_orders::order_in(tx, order_id)
            .await?
            .ok_or_else(|| WalletError::NotFound("no such payment order".into()))?;
        if order.purpose != crate::PaymentOrderPurpose::PlanPeriod
            || order.purpose_ref != Some(customer_plan_id)
            || !matches!(order.status.as_str(), "paid" | "fulfilled")
            || order.paid_at.is_none()
        {
            return Err(WalletError::Conflict(
                "plan activation requires its matching paid order".into(),
            ));
        }
        let organization_id = order.organization_id;
        wallet.require_customer(organization_id)?;
        sqlx::query(
            "SELECT pg_advisory_xact_lock(hashtextextended('oxsum.subscription' || $1::text,0))",
        )
        .bind(organization_id.to_string())
        .execute(tx.connection())
        .await?;
        sqlx::query("SELECT subscription_id FROM oxsum.org_subscriptions WHERE organization_id=$1 AND state='active' FOR UPDATE")
            .bind(organization_id).fetch_optional(tx.connection()).await?;
        let plan_row = sqlx::query(
            "SELECT customer_plan_id, organization_id, plan_version_id, subscription_id, \
                    state, activated_at, cancel_at_period_end, scheduled_change \
             FROM oxsum.customer_plans WHERE customer_plan_id=$1 AND organization_id=$2 FOR UPDATE",
        )
        .bind(customer_plan_id)
        .bind(organization_id)
        .fetch_optional(tx.connection())
        .await?
        .ok_or_else(|| WalletError::NotFound("no such customer plan".into()))?;
        // Historical fulfilled periods retain their original authorization. A
        // replay cannot use one order to answer a different customer's plan.
        let replayed: Option<Uuid> = sqlx::query_scalar(
            "SELECT customer_plan_id FROM oxsum.plan_periods \
             WHERE authorization_kind='payment_order' AND authorization_ref=$1",
        )
        .bind(order_id)
        .fetch_optional(tx.connection())
        .await?;
        if let Some(owner) = replayed {
            if owner != customer_plan_id {
                return Err(WalletError::Conflict(
                    "the order already authorized another plan".into(),
                ));
            }
            let standing = customer_plan_in(tx, customer_plan_id).await?;
            return standing.ok_or_else(|| invalid("the customer plan did not land"));
        }
        let returning_funds: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM oxsum.refunds WHERE order_id=$1 AND (state IN ('requested','provider_pending','succeeded') OR EXISTS(SELECT 1 FROM oxsum.plan_refund_effects e WHERE e.refund_id=refunds.refund_id)))")
            .bind(order_id).fetch_one(tx.connection()).await?;
        if returning_funds {
            return Err(WalletError::Conflict(
                "a refund-reserved payment cannot activate a new period".into(),
            ));
        }
        let terms = order.plan_payment.as_ref().ok_or_else(|| {
            WalletError::Conflict(
                "legacy plan payment has no verified period intent; finance review is required"
                    .into(),
            )
        })?;
        crate::plan_payments::validate_order(&order, terms)?;
        let state = CustomerPlanState::parse(&plan_row.try_get::<String, _>("state")?)
            .ok_or_else(|| invalid("unknown customer plan state"))?;
        let plan_version_id: Uuid = plan_row.try_get("plan_version_id")?;
        let sold = Self::sold_plan_on(tx.connection(), plan_version_id)
            .await?
            .ok_or_else(|| invalid("the bound plan version is gone"))?;
        if terms.plan_version_id != plan_version_id
            || terms.fee_minor != sold.price_minor
            || terms.display_currency != sold.currency
            || plan_row.try_get::<bool, _>("cancel_at_period_end")?
            || plan_row
                .try_get::<Option<Uuid>, _>("scheduled_change")?
                .is_some()
        {
            return Err(WalletError::Conflict(
                "the paid intent no longer matches the plan; finance review is required".into(),
            ));
        }
        let now: OffsetDateTime = match controlled_now {
            Some(now) => now,
            None => {
                sqlx::query_scalar("SELECT clock_timestamp()")
                    .fetch_one(tx.connection())
                    .await?
            }
        };
        // Open once before any ledger writes. Reopening this wallet after the
        // closing journal has appended would run bootstrap DDL on another pool
        // connection while this transaction still holds the ledger locks.
        match state {
            CustomerPlanState::PendingPayment => {
                if terms.period_index != 0
                    || terms.period_start.is_some()
                    || terms.period_end.is_some()
                {
                    return Err(WalletError::Conflict(
                        "payment is not for the initial plan period".into(),
                    ));
                }
                // Initial service starts when its paid activation commits.
                let subscription_id = open_subscription_in(tx, organization_id, &sold, now).await?;
                sqlx::query(
                    "UPDATE oxsum.customer_plans \
                     SET subscription_id = $2, state = 'active', activated_at = $3, \
                         updated_at = now() \
                     WHERE customer_plan_id = $1",
                )
                .bind(customer_plan_id)
                .bind(subscription_id)
                .bind(now)
                .execute(tx.connection())
                .await?;
                insert_plan_period(
                    tx,
                    customer_plan_id,
                    0,
                    now,
                    period_end_for(sold.period_kind, now.date(), now),
                    sold.quota_minor,
                    PeriodAuthorization::PaymentOrder(order_id),
                )
                .await?;
            }
            CustomerPlanState::Active
            | CustomerPlanState::RenewalPending
            | CustomerPlanState::PastDue => {
                // Renewal: the next index's period opens under the order. The
                // period's start is the previous period's end — never `now`,
                // which would skip the gap's audit; a past-due renewal still
                // chains off the boundary it owed.
                let last = sqlx::query(
                    "SELECT period_index, period_end FROM oxsum.plan_periods \
                     WHERE customer_plan_id = $1 ORDER BY period_index DESC LIMIT 1",
                )
                .bind(customer_plan_id)
                .fetch_one(tx.connection())
                .await?;
                let index = last
                    .try_get::<i32, _>("period_index")?
                    .checked_add(1)
                    .ok_or_else(|| invalid("plan period index overflows"))?;
                let start: OffsetDateTime = last.try_get("period_end")?;
                let anchor = plan_row
                    .try_get::<Option<OffsetDateTime>, _>("activated_at")?
                    .unwrap_or(now)
                    .date();
                let end = period_end_for(sold.period_kind, anchor, start);
                if start > now
                    || terms.period_index != index
                    || terms.period_start != Some(start)
                    || terms.period_end != Some(end)
                {
                    return Err(WalletError::Conflict(
                        "payment is not for the due plan period".into(),
                    ));
                }
                close_open_plan_period(tx, customer_plan_id, "closed").await?;
                // Close the preceding period with its own sold funding. The
                // renewal's fee prepays only the period it authorizes.
                self.write_close_journal_with_wallet(tx, &plan_row, wallet)
                    .await?;
                // The quota engine's window follows the authorized period:
                // its own rollover is bypassed for plan-bound rows, so the
                // renewal writes the window itself.
                roll_subscription_window_in(tx, organization_id, start, end, &sold).await?;
                sqlx::query(
                    "UPDATE oxsum.customer_plans \
                     SET state = 'active', cancel_at_period_end = false, \
                         scheduled_change = NULL, updated_at = now() \
                     WHERE customer_plan_id = $1",
                )
                .bind(customer_plan_id)
                .execute(tx.connection())
                .await?;
                insert_plan_period(
                    tx,
                    customer_plan_id,
                    index,
                    start,
                    end,
                    sold.quota_minor,
                    PeriodAuthorization::PaymentOrder(order_id),
                )
                .await?;
            }
            other => {
                return Err(WalletError::Conflict(format!(
                    "a {} plan cannot take a renewal",
                    other.as_str()
                )));
            }
        }
        // A period fee funds this period in full. Outstanding statements have
        // their own repayment intent and never consume a renewal's prepayment.
        wallet
            .plan_prepay_in(tx, &order_id, terms.fee_minor, now.date())
            .await?;
        if sold.accounting_policy_version == 2 {
            self.invoice_daily_plan_in(tx, wallet, customer_plan_id, &sold, now)
                .await?;
        }
        let standing = customer_plan_in(tx, customer_plan_id).await?;
        standing.ok_or_else(|| invalid("the customer plan did not land"))
    }

    /// Marks `cancel_at_period_end`: the paid period still serves to its end —
    /// the draws it funded are honored — but the boundary does not renew.
    /// Cancelling mid-period keeps serving; that is the explicit choice D06
    /// makes over pro-rating.
    ///
    /// # Errors
    ///
    /// [`WalletError::NotFound`] when the customer has no live plan; storage
    /// failures surface as [`WalletError`].
    pub async fn cancel_customer_plan(
        &self,
        organization_id: Uuid,
    ) -> Result<CustomerPlan, WalletError> {
        let mut tx = crate::FinancialOp::for_customer(self.pool(), organization_id).await?;
        lock_plan_change_in(&mut tx, organization_id).await?;
        let n = sqlx::query(
            "UPDATE oxsum.customer_plans \
             SET cancel_at_period_end = true, scheduled_change = NULL, updated_at = now() \
             WHERE organization_id = $1 AND state IN ('active','renewal_pending','past_due')",
        )
        .bind(organization_id)
        .execute(tx.connection())
        .await?;
        if n.rows_affected() == 0 {
            return Err(WalletError::NotFound(
                "the customer has no live plan".into(),
            ));
        }
        tx.commit().await?;
        self.customer_plan(organization_id)
            .await?
            .ok_or_else(|| invalid("the customer plan did not land"))
    }

    /// Books a plan-version swap effective at the next boundary: the current
    /// period serves to its end, the new version's first period authorizes at
    /// that boundary (a payment order for a priced target, a grant for a free
    /// one). No mid-period pro-rating — the change is a boundary event.
    ///
    /// # Errors
    ///
    /// [`WalletError::NotFound`] for no live plan or an unsellable target;
    /// storage failures surface as [`WalletError`].
    pub async fn schedule_customer_plan_change(
        &self,
        organization_id: Uuid,
        plan_version_id: Uuid,
    ) -> Result<CustomerPlan, WalletError> {
        let target = self
            .sold_plan(plan_version_id)
            .await?
            .ok_or_else(|| WalletError::NotFound("no such plan version".into()))?;
        if target.published_at.is_none() || target.retired_at.is_some() {
            return Err(WalletError::NotFound(
                "the plan version is not on sale".into(),
            ));
        }
        let mut tx = crate::FinancialOp::for_customer(self.pool(), organization_id).await?;
        lock_plan_change_in(&mut tx, organization_id).await?;
        let n = sqlx::query(
            "UPDATE oxsum.customer_plans \
             SET scheduled_change = $2, cancel_at_period_end = false, updated_at = now() \
             WHERE organization_id = $1 AND state IN ('active','renewal_pending','past_due')",
        )
        .bind(organization_id)
        .bind(plan_version_id)
        .execute(tx.connection())
        .await?;
        if n.rows_affected() == 0 {
            return Err(WalletError::NotFound(
                "the customer has no live plan".into(),
            ));
        }
        tx.commit().await?;
        self.customer_plan(organization_id)
            .await?
            .ok_or_else(|| invalid("the customer plan did not land"))
    }

    /// The boundary pass a plan-bound subscription needs when its period ends:
    /// either an authorized next period exists (a fulfilled renewal order or a
    /// grant — apply it), or the plan slips to `renewal_pending`/`past_due`
    /// and the subscription stays in its ended window rather than rolling on
    /// the timer alone. `cancel_at_period_end` closes the plan instead.
    ///
    /// Called from [`crate::subscriptions::Db::admit_subscription_draw`]'s lazy
    /// rollover and the `subscription-rollovers` job when the subscription is
    /// plan-bound — the seam that makes "a timer cannot issue unpaid
    /// entitlement" hold on the legacy quota machinery.
    ///
    /// Every path that closes the period also writes its fee journal in the
    /// same transaction (issue #611, T20) — the close and the bill are atomic.
    ///
    /// Returns whether the subscription may draw in a fresh window: `true`
    /// when a new authorized period opened, `false` when no new window opened.
    /// A still-active subscription may use its past-due remainder, but a
    /// cancelled one cannot; callers must re-read that state before admitting.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub(crate) async fn plan_rollover_in(
        &self,
        tx: &mut crate::FinancialOp,
        subscription_id: Uuid,
        wallet: Option<&crate::Wallet>,
    ) -> Result<bool, WalletError> {
        let Some(plan_row) = sqlx::query(
            "SELECT customer_plan_id, organization_id, plan_version_id, state, \
                    activated_at, cancel_at_period_end, scheduled_change \
             FROM oxsum.customer_plans \
             WHERE subscription_id = $1 \
               AND state IN ('active','renewal_pending','past_due') FOR UPDATE",
        )
        .bind(subscription_id)
        .fetch_optional(tx.connection())
        .await?
        else {
            // Not plan-bound: the caller runs the legacy free-rolling path.
            return Ok(true);
        };
        let customer_plan_id: Uuid = plan_row.try_get("customer_plan_id")?;
        let cancel_at_end: bool = plan_row.try_get("cancel_at_period_end")?;
        let scheduled: Option<Uuid> = plan_row.try_get("scheduled_change")?;
        let last = sqlx::query(
            "SELECT period_index, period_end FROM oxsum.plan_periods \
             WHERE customer_plan_id = $1 ORDER BY period_index DESC LIMIT 1",
        )
        .bind(customer_plan_id)
        .fetch_one(tx.connection())
        .await?;
        let next_index: i32 = last.try_get::<i32, _>("period_index")? + 1;
        if cancel_at_end {
            // Boundary cancel: the paid period ends, no new one opens, the
            // plan goes `cancelled` — the wallet takes every later draw. The
            // closing period's journal lands in the same transaction.
            close_open_plan_period(tx, customer_plan_id, "closed").await?;
            self.write_close_journal(tx, &plan_row, wallet).await?;
            // The quota history closes with the authorization. Earlier draws
            // remain attached and settle against it; no later draw may reopen
            // or spend this cancelled window's remainder.
            sqlx::query(
                "UPDATE oxsum.subscription_periods p \
                 SET outcome = 'cancelled', consumed_minor = s.consumed_minor \
                 FROM oxsum.org_subscriptions s \
                 WHERE p.subscription_id = s.subscription_id \
                   AND s.subscription_id = $1 AND p.outcome = 'open'",
            )
            .bind(subscription_id)
            .execute(tx.connection())
            .await?;
            sqlx::query(
                "UPDATE oxsum.customer_plans \
                 SET state = 'cancelled', updated_at = now() WHERE customer_plan_id = $1",
            )
            .bind(customer_plan_id)
            .execute(tx.connection())
            .await?;
            sqlx::query(
                "UPDATE oxsum.org_subscriptions \
                 SET state = 'cancelled', updated_at = now() WHERE subscription_id = $1",
            )
            .bind(subscription_id)
            .execute(tx.connection())
            .await?;
            return Ok(false);
        }
        // The renewal's authorization is a fulfilled order the caller already
        // ran `activate_plan_period` for, or a scheduled change whose new
        // version's first period still needs its own authorization. A pending
        // order alone cannot open a period — only a fulfilled one can, through
        // `activate_plan_period`. So the boundary finds either a standing
        // authorized next period (nothing to do) or none (go past-due).
        let authorized = sqlx::query(
            "SELECT 1 FROM oxsum.plan_periods \
             WHERE customer_plan_id = $1 AND period_index = $2",
        )
        .bind(customer_plan_id)
        .bind(next_index)
        .fetch_optional(tx.connection())
        .await?;
        if authorized.is_some() {
            return Ok(true);
        }
        if let Some(target) = scheduled {
            // A booked change applies at the boundary: the plan's version swaps
            // and the new first period indexes from 0 under the new version —
            // but only once its own authorization lands. Until then the plan
            // waits `renewal_pending`, still drawing the ended period's
            // remainder. The journal is written under the *closing* version,
            // so it must land before the swap overwrites `plan_version_id`.
            close_open_plan_period(tx, customer_plan_id, "closed").await?;
            self.write_close_journal(tx, &plan_row, wallet).await?;
            sqlx::query(
                "UPDATE oxsum.customer_plans \
                 SET plan_version_id = $2, scheduled_change = NULL, \
                     state = 'renewal_pending', updated_at = now() \
                 WHERE customer_plan_id = $1",
            )
            .bind(customer_plan_id)
            .bind(target)
            .execute(tx.connection())
            .await?;
            return Ok(false);
        }
        close_open_plan_period(tx, customer_plan_id, "expired").await?;
        // Past-due: the closed period's journal lands `posted` — the open
        // receivable tracked separately from the next period's renewal fee.
        self.write_close_journal(tx, &plan_row, wallet).await?;
        sqlx::query(
            "UPDATE oxsum.customer_plans \
             SET state = 'past_due', updated_at = now() WHERE customer_plan_id = $1",
        )
        .bind(customer_plan_id)
        .execute(tx.connection())
        .await?;
        // The subscription stays bound to its ended window: the period's
        // remaining quota still draws (past-due service), but no fresh quota
        // issues until a renewal order fulfills.
        Ok(false)
    }

    /// The tenant ledger a plan-bound journal posts to (issue #611, T20):
    /// resolved inside the caller's transaction from the organization's own
    /// row, so a close or an activation never reaches outside its org.
    pub(crate) async fn journal_wallet(
        &self,
        tx: &mut crate::FinancialOp,
        organization_id: Uuid,
    ) -> Result<crate::Wallet, WalletError> {
        let tenant: Option<String> = sqlx::query_scalar(
            "SELECT tenant_id FROM oxsum.organizations WHERE organization_id=$1",
        )
        .bind(organization_id)
        .fetch_optional(tx.connection())
        .await?;
        let tenant = tenant.ok_or_else(|| invalid("the organization has no tenant"))?;
        let runtime = match self.accounting.get() {
            Some(runtime) => runtime.clone(),
            None => crate::accounting::ProcessAccounting::existing(self.pool()).await?,
        };
        crate::Wallet::open_in(runtime, tx, &tenant).await
    }

    /// Writes the journal for the `plan_periods` row a close just marked —
    /// the one shared write every close path (`plan_rollover_in`'s arms and
    /// `activate_plan_period`'s renewal) runs, so the bill and the period's
    /// end are one transaction (issue #611, T20). `plan_row` is the
    /// `customer_plans` read taken before the close: the sold version the
    /// period ran under is resolved from it, so a scheduled change's swap in
    /// the same transaction cannot bill the *new* version's price for the
    /// *old* period.
    ///
    /// A journal already standing for the period is a replay — the
    /// `(customer_plan_id, period_index)` partial unique refuses the second
    /// live row, and the close's ledger entries are idempotent under their
    /// journal-derived keys.
    async fn write_close_journal(
        &self,
        tx: &mut crate::FinancialOp,
        plan_row: &sqlx::postgres::PgRow,
        admitted_wallet: Option<&crate::Wallet>,
    ) -> Result<(), WalletError> {
        if let Some(wallet) = admitted_wallet {
            return self
                .write_close_journal_with_wallet(tx, plan_row, wallet)
                .await;
        }
        let organization_id: Uuid = plan_row.try_get("organization_id")?;
        let wallet = self.journal_wallet(tx, organization_id).await?;
        self.write_close_journal_with_wallet(tx, plan_row, &wallet)
            .await
    }

    async fn write_close_journal_with_wallet(
        &self,
        tx: &mut crate::FinancialOp,
        plan_row: &sqlx::postgres::PgRow,
        wallet: &crate::Wallet,
    ) -> Result<(), WalletError> {
        let customer_plan_id: Uuid = plan_row.try_get("customer_plan_id")?;
        let plan_version_id: Uuid = plan_row.try_get("plan_version_id")?;
        let Some(period) = crate::journals::closing_period_in(tx, customer_plan_id).await? else {
            return Ok(());
        };
        let sold = sqlx::query(
            "SELECT plan_version_id, plan_id, business_id, version, name, price_minor, \
                    currency, quota_minor, period_kind, overage_enabled, sort_order, \
                    published_at, retired_at, created_at, accounting_policy_version \
             FROM oxsum.sold_plans WHERE plan_version_id=$1",
        )
        .bind(plan_version_id)
        .fetch_optional(tx.connection())
        .await?;
        let Some(sold) = sold.as_ref().map(sold_plan_from_row).transpose()? else {
            return Err(invalid("the bound plan version is gone"));
        };
        self.journal_closing_period_in(
            tx,
            wallet,
            plan_row,
            &period,
            &sold,
            OffsetDateTime::now_utc().date(),
        )
        .await?;
        Ok(())
    }
}
