//! Internal plan transaction helpers and PostgreSQL row mappers.

use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    CustomerPlan, CustomerPlanState, PeriodAuthorization, PeriodKind, PlanAuthorizationKind,
    PlanPeriod, PlanPeriodState, SoldPlan, invalid, period_end_for,
};
use crate::error::WalletError;

/// A captured period-payment intent must resolve before changing its assignment.
/// Lock the assignment like the quote writer; order reads need no row lock.
pub(super) async fn lock_plan_change_in(
    tx: &mut crate::FinancialOp,
    organization: Uuid,
) -> Result<(), WalletError> {
    tx.lock_organization(organization).await?;
    let plan: Option<Uuid> = sqlx::query_scalar("SELECT customer_plan_id FROM oxsum.customer_plans WHERE organization_id=$1 AND state IN ('active','renewal_pending','past_due') FOR UPDATE")
        .bind(organization).fetch_optional(tx.connection()).await?;
    let plan = plan.ok_or_else(|| WalletError::NotFound("the customer has no live plan".into()))?;
    let pending: bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM oxsum.payment_orders WHERE purpose='plan_period' AND purpose_ref=$1 AND status IN ('created','provider_pending','paid','needs_attention') AND plan_payment IS NOT NULL AND NOT EXISTS(SELECT 1 FROM oxsum.plan_periods p WHERE p.authorization_kind='payment_order' AND p.authorization_ref=payment_orders.order_id))")
        .bind(plan).fetch_one(tx.connection()).await?;
    if pending {
        return Err(WalletError::Conflict(
            "resolve the existing period payment before changing or cancelling the plan".into(),
        ));
    }
    Ok(())
}

/// The plan-bound check `subscriptions.rs` calls before its lazy rollover:
/// `Some` when the subscription is driven by `plan_periods`, `None` for a
/// legacy free-rolling row.
pub(crate) async fn plan_bound_subscription(
    tx: &mut crate::FinancialOp,
    subscription_id: Uuid,
) -> Result<Option<Uuid>, WalletError> {
    let row = sqlx::query_scalar::<_, Uuid>(
        "SELECT customer_plan_id FROM oxsum.customer_plans \
         WHERE subscription_id = $1 \
           AND state IN ('pending_payment','active','renewal_pending','past_due')",
    )
    .bind(subscription_id)
    .fetch_optional(tx.connection())
    .await?;
    Ok(row)
}

/// Opens the quota engine row a customer plan runs on: one `org_subscriptions`
/// bound to a `subscription_plans` row mirrored off the sold version's terms —
/// created if the catalogue lacks it — so `admit_subscription_draw`, the
/// `subscription_periods` audit and the v9 settlement field all see the plan
/// through the legacy shapes they already know.
///
/// The mirrored plan row's `reset_period` is `never`: a plan-bound
/// subscription's window is set explicitly from `plan_periods` (see
/// [`roll_subscription_window_in`]), so the free-rolling cadence must not also
/// fire — `never` gives it no boundary to roll on its own.
pub(super) async fn open_subscription_in(
    tx: &mut crate::FinancialOp,
    organization_id: Uuid,
    sold: &SoldPlan,
    now: OffsetDateTime,
) -> Result<Uuid, WalletError> {
    // The mirrored catalogue row: one `subscription_plans` row per sold
    // version, named by the version id so it is stable and unique. Its terms
    // snapshot the version's; `allow_wallet_overflow` is the plan's
    // `overage_enabled` — the explicit opt-in, never a silent default.
    let plan_id = mirror_sold_plan_in(tx, sold).await?;
    // Any prior live binding for this org has already been cancelled by the
    // one-live-plan index plus the bind path's conflict check, so the insert
    // under the org's advisory lock cannot meet a second active row.
    let subscription_id = Uuid::new_v4();
    let end = period_end_for(sold.period_kind, now.date(), now);
    sqlx::query(
        "INSERT INTO oxsum.org_subscriptions \
             (subscription_id, organization_id, plan_id, state, \
              current_period_start, current_period_end, consumed_minor, quota_minor, \
              allow_wallet_overflow, source) \
         VALUES ($1, $2, $3, 'active', $4, $5, 0, $6, $7, 'plan')",
    )
    .bind(subscription_id)
    .bind(organization_id)
    .bind(plan_id)
    .bind(now)
    .bind(end)
    .bind(sold.quota_minor)
    .bind(sold.overage_enabled)
    .execute(tx.connection())
    .await?;
    sqlx::query(
        "INSERT INTO oxsum.subscription_periods \
             (period_id, subscription_id, organization_id, plan_id, \
              period_start, period_end, quota_minor, outcome) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'open')",
    )
    .bind(Uuid::new_v4())
    .bind(subscription_id)
    .bind(organization_id)
    .bind(plan_id)
    .bind(now)
    .bind(end)
    .bind(sold.quota_minor)
    .execute(tx.connection())
    .await?;
    Ok(subscription_id)
}

/// Resolve the quota engine's immutable mirror of the sold version.
pub(super) async fn mirror_sold_plan_in(
    tx: &mut crate::FinancialOp,
    sold: &SoldPlan,
) -> Result<Uuid, WalletError> {
    let plan_version_id = sold.plan_version_id;
    let mirror_name = format!("sold-plan:{plan_version_id}");
    let plan_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO oxsum.subscription_plans \
             (plan_id, name, quota_minor, reset_period, allow_wallet_overflow, \
              price_minor, enabled, sort_order) \
         VALUES ($1, $2, $3, 'never', $4, $5, false, $6) \
         ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name \
         RETURNING plan_id",
    )
    .bind(Uuid::new_v4())
    .bind(&mirror_name)
    .bind(sold.quota_minor)
    .bind(sold.overage_enabled)
    .bind(sold.price_minor)
    .bind(sold.sort_order)
    .fetch_one(tx.connection())
    .await?;
    Ok(plan_id)
}

/// Writes a `plan_periods` row — a period that exists because its
/// authorization does. The `(customer_plan_id, period_index)` and
/// `(authorization_kind, authorization_ref)` uniques make a replayed
/// fulfillment a no-op rather than a second grant.
pub(super) async fn insert_plan_period(
    tx: &mut crate::FinancialOp,
    customer_plan_id: Uuid,
    period_index: i32,
    start: OffsetDateTime,
    end: OffsetDateTime,
    quota_minor: Option<i64>,
    auth: PeriodAuthorization,
) -> Result<Uuid, WalletError> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO oxsum.plan_periods \
             (plan_period_id, customer_plan_id, period_index, period_start, period_end, \
              quota_minor, authorization_kind, authorization_ref, state) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'active') \
         ON CONFLICT (customer_plan_id, period_index) DO NOTHING",
    )
    .bind(id)
    .bind(customer_plan_id)
    .bind(period_index)
    .bind(start)
    .bind(end)
    .bind(quota_minor)
    .bind(auth.kind())
    .bind(auth.reference())
    .execute(tx.connection())
    .await?;
    Ok(id)
}

/// Closes the open `plan_periods` row under `outcome` — the boundary's mark on
/// the authorization ledger, paired with the `subscription_periods` row the
/// quota engine closes.
pub(super) async fn close_open_plan_period(
    tx: &mut crate::FinancialOp,
    customer_plan_id: Uuid,
    state: &str,
) -> Result<(), WalletError> {
    sqlx::query(
        "UPDATE oxsum.plan_periods SET state = $2 \
         WHERE customer_plan_id = $1 AND state = 'active'",
    )
    .bind(customer_plan_id)
    .bind(state)
    .execute(tx.connection())
    .await?;
    Ok(())
}

/// Moves the quota engine's window to the authorized period's bounds and
/// closes the old `subscription_periods` row as `boundary` — the renewal's
/// write on the legacy audit table, kept in step with the `plan_periods` row
/// the same transaction opens.
pub(super) async fn roll_subscription_window_in(
    tx: &mut crate::FinancialOp,
    organization_id: Uuid,
    start: OffsetDateTime,
    end: OffsetDateTime,
    sold: &SoldPlan,
) -> Result<(), WalletError> {
    let sub = sqlx::query(
        "SELECT subscription_id, plan_id, consumed_minor \
         FROM oxsum.org_subscriptions \
         WHERE organization_id = $1 AND state = 'active' FOR UPDATE",
    )
    .bind(organization_id)
    .fetch_optional(tx.connection())
    .await?;
    let Some(sub) = sub else {
        return Ok(());
    };
    let subscription_id: Uuid = sub.try_get("subscription_id")?;
    let plan_id = mirror_sold_plan_in(tx, sold).await?;
    let consumed: i64 = sub.try_get("consumed_minor")?;
    sqlx::query(
        "UPDATE oxsum.subscription_periods \
         SET consumed_minor = $2, outcome = 'boundary' \
         WHERE subscription_id = $1 AND outcome = 'open'",
    )
    .bind(subscription_id)
    .bind(consumed)
    .execute(tx.connection())
    .await?;
    sqlx::query(
        "UPDATE oxsum.org_subscriptions \
         SET current_period_start = $2, current_period_end = $3, consumed_minor = 0, \
             quota_minor = $4, plan_id = $5, allow_wallet_overflow = $6, updated_at = now() \
         WHERE subscription_id = $1",
    )
    .bind(subscription_id)
    .bind(start)
    .bind(end)
    .bind(sold.quota_minor)
    .bind(plan_id)
    .bind(sold.overage_enabled)
    .execute(tx.connection())
    .await?;
    sqlx::query(
        "INSERT INTO oxsum.subscription_periods \
             (period_id, subscription_id, organization_id, plan_id, \
              period_start, period_end, quota_minor, outcome) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'open')",
    )
    .bind(Uuid::new_v4())
    .bind(subscription_id)
    .bind(organization_id)
    .bind(plan_id)
    .bind(start)
    .bind(end)
    .bind(sold.quota_minor)
    .execute(tx.connection())
    .await?;
    Ok(())
}

/// The live `customer_plans` row inside the caller's transaction.
pub(super) async fn customer_plan_in(
    tx: &mut crate::FinancialOp,
    customer_plan_id: Uuid,
) -> Result<Option<CustomerPlan>, WalletError> {
    let row = sqlx::query(
        "SELECT customer_plan_id, organization_id, plan_version_id, subscription_id, \
                state, activated_at, cancel_at_period_end, scheduled_change, \
                created_at, updated_at \
         FROM oxsum.customer_plans WHERE customer_plan_id = $1",
    )
    .bind(customer_plan_id)
    .fetch_optional(tx.connection())
    .await?;
    row.as_ref().map(customer_plan_from_row).transpose()
}

pub(super) fn sold_plan_from_row(row: &sqlx::postgres::PgRow) -> Result<SoldPlan, WalletError> {
    Ok(SoldPlan {
        accounting_policy_version: row.try_get("accounting_policy_version")?,
        plan_version_id: row.try_get("plan_version_id")?,
        plan_id: row.try_get("plan_id")?,
        business_id: row.try_get("business_id")?,
        version: row.try_get("version")?,
        name: row.try_get("name")?,
        price_minor: row.try_get("price_minor")?,
        currency: row.try_get("currency")?,
        quota_minor: row.try_get("quota_minor")?,
        period_kind: PeriodKind::parse(row.try_get::<&str, _>("period_kind")?)
            .ok_or_else(|| invalid("unknown period kind"))?,
        overage_enabled: row.try_get("overage_enabled")?,
        sort_order: row.try_get("sort_order")?,
        published_at: row.try_get("published_at")?,
        retired_at: row.try_get("retired_at")?,
        created_at: row.try_get("created_at")?,
    })
}

pub(super) fn customer_plan_from_row(
    row: &sqlx::postgres::PgRow,
) -> Result<CustomerPlan, WalletError> {
    Ok(CustomerPlan {
        customer_plan_id: row.try_get("customer_plan_id")?,
        organization_id: row.try_get("organization_id")?,
        plan_version_id: row.try_get("plan_version_id")?,
        subscription_id: row.try_get("subscription_id")?,
        state: CustomerPlanState::parse(&row.try_get::<String, _>("state")?)
            .ok_or_else(|| invalid("unknown customer plan state"))?,
        activated_at: row.try_get("activated_at")?,
        cancel_at_period_end: row.try_get("cancel_at_period_end")?,
        scheduled_change: row.try_get("scheduled_change")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub(super) fn plan_period_from_row(row: &sqlx::postgres::PgRow) -> Result<PlanPeriod, WalletError> {
    Ok(PlanPeriod {
        accounting_policy_version: row.try_get("accounting_policy_version")?,
        plan_period_id: row.try_get("plan_period_id")?,
        customer_plan_id: row.try_get("customer_plan_id")?,
        period_index: row.try_get("period_index")?,
        period_start: row.try_get("period_start")?,
        period_end: row.try_get("period_end")?,
        quota_minor: row.try_get("quota_minor")?,
        consumed_minor: row.try_get("consumed_minor")?,
        authorization_kind: PlanAuthorizationKind::parse(
            &row.try_get::<String, _>("authorization_kind")?,
        )
        .ok_or_else(|| invalid("unknown authorization kind"))?,
        authorization_ref: row.try_get("authorization_ref")?,
        state: PlanPeriodState::parse(&row.try_get::<String, _>("state")?)
            .ok_or_else(|| invalid("unknown plan period state"))?,
        created_at: row.try_get("created_at")?,
    })
}
