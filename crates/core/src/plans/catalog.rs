//! Sold plan catalog publishing and customer plan binding.

use time::OffsetDateTime;
use uuid::Uuid;

use super::helpers::{
    customer_plan_from_row, insert_plan_period, open_subscription_in, plan_period_from_row,
    sold_plan_from_row,
};
use super::{
    CustomerPlan, NewSoldPlan, PeriodAuthorization, PlanPeriod, SoldPlan, invalid, period_end_for,
};
use crate::db::Db;
use crate::error::WalletError;

impl Db {
    /// The singleton business's id — the catalogue's owner, resolved for the
    /// unauthenticated catalogue read the way `lock_business` resolves it for
    /// the staff paths.
    ///
    /// # Errors
    ///
    /// [`WalletError::NotFound`] when no business is initialized; storage
    /// failures surface as [`WalletError`].
    pub async fn default_business(&self) -> Result<Uuid, WalletError> {
        sqlx::query_scalar::<_, Uuid>("SELECT business_id FROM oxsum.businesses WHERE singleton")
            .fetch_optional(self.pool())
            .await?
            .ok_or_else(|| WalletError::NotFound("no business is initialized".into()))
    }

    /// The published catalogue the business sells, newest version per plan.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn sold_plans(&self, business_id: Uuid) -> Result<Vec<SoldPlan>, WalletError> {
        let rows = sqlx::query(
            "SELECT accounting_policy_version, plan_version_id, plan_id, business_id, version, name, price_minor, \
                    currency, quota_minor, period_kind, overage_enabled, sort_order, \
                    published_at, retired_at, created_at \
             FROM oxsum.sold_plans \
             WHERE business_id = $1 \
             ORDER BY plan_id, version DESC",
        )
        .bind(business_id)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(sold_plan_from_row).collect()
    }

    /// One sold version by id — the binding and order-create read.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn sold_plan(&self, plan_version_id: Uuid) -> Result<Option<SoldPlan>, WalletError> {
        let mut connection = self.pool().acquire().await?;
        Self::sold_plan_on(&mut connection, plan_version_id).await
    }

    pub(super) async fn sold_plan_on(
        connection: &mut sqlx::PgConnection,
        plan_version_id: Uuid,
    ) -> Result<Option<SoldPlan>, WalletError> {
        let row = sqlx::query(
            "SELECT accounting_policy_version, plan_version_id, plan_id, business_id, version, name, price_minor, \
                    currency, quota_minor, period_kind, overage_enabled, sort_order, \
                    published_at, retired_at, created_at \
             FROM oxsum.sold_plans WHERE plan_version_id = $1",
        )
        .bind(plan_version_id)
        .fetch_optional(connection)
        .await?;
        row.as_ref().map(sold_plan_from_row).transpose()
    }

    /// Mints a sold plan version. A `plan_id` of `None` opens a new plan at
    /// version 1; naming an existing plan's id publishes the next version, so
    /// a catalogue edit is a new row, never a rewrite of the sold form.
    ///
    /// The version lands published (`published_at = now()`): the staff call is
    /// the publish decision — drafts would need a second explicit step this
    /// surface does not carry.
    ///
    /// # Errors
    ///
    /// [`WalletError::InvalidInput`] for negative price or non-positive quota;
    /// storage failures surface as [`WalletError`].
    pub async fn publish_sold_plan(
        &self,
        business_id: Uuid,
        new: &NewSoldPlan,
    ) -> Result<SoldPlan, WalletError> {
        if new.price_minor < 0 {
            return Err(invalid("priceMinor must be zero or more"));
        }
        if let Some(quota) = new.quota_minor
            && quota <= 0
        {
            return Err(invalid("quotaMinor must be positive or absent"));
        }
        if new.currency.len() != 3 || !new.currency.bytes().all(|c| c.is_ascii_uppercase()) {
            return Err(invalid("currency must be a three-letter uppercase code"));
        }
        let plan_id = new.plan_id.unwrap_or_else(Uuid::new_v4);
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        // Serialize version minting per plan: two publishes cannot both claim
        // `max(version)+1`.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("sold-plan:{plan_id}"))
            .execute(tx.connection())
            .await?;
        let version = sqlx::query_scalar::<_, i32>(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM oxsum.sold_plans WHERE plan_id = $1",
        )
        .bind(plan_id)
        .fetch_one(tx.connection())
        .await?;
        let row = sqlx::query(
            "INSERT INTO oxsum.sold_plans \
                 (plan_version_id, plan_id, business_id, version, name, price_minor, \
                  currency, quota_minor, period_kind, overage_enabled, sort_order, published_at,accounting_policy_version) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, now(),2) \
             RETURNING accounting_policy_version, plan_version_id, plan_id, business_id, version, name, price_minor, \
                       currency, quota_minor, period_kind, overage_enabled, sort_order, \
                       published_at, retired_at, created_at",
        )
        .bind(Uuid::new_v4())
        .bind(plan_id)
        .bind(business_id)
        .bind(version)
        .bind(&new.name)
        .bind(new.price_minor)
        .bind(&new.currency)
        .bind(new.quota_minor)
        .bind(new.period_kind.as_str())
        .bind(new.overage_enabled)
        .bind(new.sort_order)
        .fetch_one(tx.connection())
        .await?;
        let plan = sold_plan_from_row(&row)?;
        tx.commit().await?;
        Ok(plan)
    }

    /// Retires a sold version: it stops accepting new binds, existing
    /// subscriptions run under it to their boundaries.
    ///
    /// # Errors
    ///
    /// [`WalletError::NotFound`] for an unknown version; storage failures
    /// surface as [`WalletError`].
    pub async fn retire_sold_plan(&self, plan_version_id: Uuid) -> Result<bool, WalletError> {
        let n = sqlx::query(
            "UPDATE oxsum.sold_plans SET retired_at = now() \
             WHERE plan_version_id = $1 AND retired_at IS NULL",
        )
        .bind(plan_version_id)
        .execute(self.pool())
        .await?;
        Ok(n.rows_affected() > 0)
    }

    /// The customer's live plan, when it has one — `pending_payment` through
    /// `past_due`; a terminal row is history, not the answer.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn customer_plan(
        &self,
        organization_id: Uuid,
    ) -> Result<Option<CustomerPlan>, WalletError> {
        let row = sqlx::query(
            "SELECT customer_plan_id, organization_id, plan_version_id, subscription_id, \
                    state, activated_at, cancel_at_period_end, scheduled_change, \
                    created_at, updated_at \
             FROM oxsum.customer_plans \
             WHERE organization_id = $1 \
               AND state IN ('pending_payment', 'active', 'renewal_pending', 'past_due')",
        )
        .bind(organization_id)
        .fetch_optional(self.pool())
        .await?;
        row.as_ref().map(customer_plan_from_row).transpose()
    }

    /// The periods a customer plan has authorized, in index order — the audit
    /// of what the entitlement ran under. Consumption comes from the original
    /// quota-engine window, including reservations and late settlement returns,
    /// rather than the authorization row's initial snapshot.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn plan_periods(
        &self,
        customer_plan_id: Uuid,
    ) -> Result<Vec<PlanPeriod>, WalletError> {
        let rows = sqlx::query(
            "SELECT p.plan_period_id, p.customer_plan_id, p.period_index, p.period_start, p.period_end, \
                    p.quota_minor, COALESCE((SELECT q.consumed_minor \
                        FROM oxsum.subscription_periods q \
                        JOIN oxsum.customer_plans c ON c.subscription_id=q.subscription_id \
                        WHERE c.customer_plan_id=p.customer_plan_id \
                          AND q.organization_id=c.organization_id \
                          AND q.period_start=p.period_start),p.consumed_minor) AS consumed_minor, \
                    p.authorization_kind, p.authorization_ref, p.state, p.created_at, \
                    COALESCE((SELECT accounting_policy_version FROM oxsum.plan_accounting_periods a \
                        WHERE a.plan_period_id=p.plan_period_id),1)::smallint AS accounting_policy_version \
             FROM oxsum.plan_periods p \
             WHERE p.customer_plan_id = $1 ORDER BY p.period_index",
        )
        .bind(customer_plan_id)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(plan_period_from_row).collect()
    }

    /// Binds a customer to a sold plan version: the `customer_plans` row opens
    /// `pending_payment` for a priced plan, or activates immediately under a
    /// `complimentary` grant for a free one. One live plan per customer — a
    /// second bind while one runs is a plan change the explicit
    /// `scheduled_change` path books, not a silent rebind.
    ///
    /// The authorization the first period needs is `auth`: for a free plan
    /// the caller supplies a `complimentary` grant key (the period opens at
    /// once); for a priced plan the returned `pending_payment` row waits on a
    /// `plan_period` payment order's fulfillment — the caller mints that order
    /// with `purpose_ref` = the `customer_plan_id` this returns.
    ///
    /// # Errors
    ///
    /// [`WalletError::NotFound`] for an unpublished or retired version;
    /// [`WalletError::Conflict`] when a live plan already binds the customer;
    /// [`WalletError::InvalidInput`] when a priced plan is offered a
    /// complimentary grant; storage failures surface as [`WalletError`].
    pub async fn bind_customer_plan(
        &self,
        organization_id: Uuid,
        plan_version_id: Uuid,
        auth: PeriodAuthorization,
    ) -> Result<CustomerPlan, WalletError> {
        self.start_accounting().await?;
        let plan = self
            .sold_plan(plan_version_id)
            .await?
            .ok_or_else(|| WalletError::NotFound("no such plan version".into()))?;
        if plan.published_at.is_none() || plan.retired_at.is_some() {
            return Err(WalletError::NotFound(
                "the plan version is not on sale".into(),
            ));
        }
        // The authorization must match the price: a priced plan binds
        // `pending_payment` and activates only when its `planPeriod` order
        // fulfills (`activate_plan_period`); a free plan activates at once on
        // the explicit grant — never a fabricated paid record.
        match (plan.price_minor == 0, auth) {
            // Priced: the binding waits for the order's fulfillment.
            (false, PeriodAuthorization::PaymentOrder(_)) => {}
            // Free: the grant activates it now.
            (true, PeriodAuthorization::Complimentary(_)) => {}
            (true, PeriodAuthorization::PaymentOrder(_)) => {
                return Err(invalid(
                    "a free plan takes a complimentary grant, not payment",
                ));
            }
            (false, PeriodAuthorization::Complimentary(_)) => {
                return Err(invalid("a priced plan cannot activate on a grant"));
            }
        }
        let mut tx = crate::FinancialOp::for_customer(self.pool(), organization_id).await?;
        tx.lock_organization(organization_id).await?;
        sqlx::query(
            "SELECT pg_advisory_xact_lock(hashtextextended('oxsum.customer_plan' || $1::text, 0))",
        )
        .bind(organization_id.to_string())
        .execute(tx.connection())
        .await?;
        let live = sqlx::query(
            "SELECT customer_plan_id, state FROM oxsum.customer_plans \
             WHERE organization_id = $1 \
               AND state IN ('pending_payment','active','renewal_pending','past_due') \
             FOR UPDATE",
        )
        .bind(organization_id)
        .fetch_optional(tx.connection())
        .await?;
        if live.is_some() {
            return Err(WalletError::Conflict(
                "the customer already has a live plan".into(),
            ));
        }
        let customer_plan_id = Uuid::new_v4();
        let now = OffsetDateTime::now_utc();
        // A free plan's grant activates it in the same transaction; a priced
        // one stays pending until its order fulfills.
        let (state, activated_at) = match auth {
            PeriodAuthorization::Complimentary(_) => ("active", Some(now)),
            PeriodAuthorization::PaymentOrder(_) => ("pending_payment", None),
        };
        sqlx::query(
            "INSERT INTO oxsum.customer_plans \
                 (customer_plan_id, organization_id, plan_version_id, state, activated_at) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(customer_plan_id)
        .bind(organization_id)
        .bind(plan_version_id)
        .bind(state)
        .bind(activated_at)
        .execute(tx.connection())
        .await?;
        if let PeriodAuthorization::Complimentary(_) = auth {
            // Open period 0 and the quota engine row under the grant — the
            // free plan's authorization lands the entitlement directly.
            let subscription_id =
                open_subscription_in(&mut tx, organization_id, &plan, now).await?;
            sqlx::query(
                "UPDATE oxsum.customer_plans SET subscription_id = $2 WHERE customer_plan_id = $1",
            )
            .bind(customer_plan_id)
            .bind(subscription_id)
            .execute(tx.connection())
            .await?;
            insert_plan_period(
                &mut tx,
                customer_plan_id,
                0,
                now,
                period_end_for(plan.period_kind, now.date(), now),
                plan.quota_minor,
                auth,
            )
            .await?;
        }
        if plan.price_minor == 0 && plan.accounting_policy_version == 2 {
            let wallet = self.journal_wallet(&mut tx, organization_id).await?;
            self.invoice_daily_plan_in(&mut tx, &wallet, customer_plan_id, &plan, now)
                .await?;
        }
        tx.commit().await?;
        self.customer_plan(organization_id)
            .await?
            .ok_or_else(|| invalid("the customer plan did not land"))
    }
}
