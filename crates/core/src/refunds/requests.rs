//! Customer refund request creation and refundable-amount checks.

use sqlx::Row;
use uuid::Uuid;

use super::{
    NewRefundRequest, OrderRefund, REFUND_SELECT, committed_display_minor_in, committed_minor_in,
    display_refund_minor, identifier, invalid, refund_from_row, refund_in, refund_order_in,
};
use crate::{Db, WalletError, business_staff as authority};

impl Db {
    /// Creates a refund request on one of the caller's own orders. The
    /// request is the review's durable record — `requested`, no PSP call, no
    /// ledger write — and a replay of `(organization, request_key)` returns
    /// the standing refund rather than opening a second review.
    ///
    /// The bound holds at request time *and* again inside the resolution's
    /// locked transaction: the amount may not exceed the order's funded
    /// `amount_minor` minus what live refunds already reserve or returned —
    /// the promo leg never counts, grant is never refundable cash — so no
    /// wallet can be driven negative by refunding. New requests require a
    /// provider order with complete pinned refund coordinates; manual receipts
    /// require out-of-band reconciliation. Existing requests remain readable.
    pub async fn request_order_refund(
        &self,
        organization: Uuid,
        order_id: Uuid,
        request: &NewRefundRequest,
    ) -> Result<OrderRefund, WalletError> {
        authority::validate(&request.request_key, None)?;
        if request.reason.trim().is_empty()
            || request.reason.len() > 500
            || !identifier(&request.request_key)
        {
            return Err(invalid("invalid refund request terms"));
        }
        if let Some(amount) = request.amount_minor
            && amount <= 0
        {
            return Err(invalid("a refund amount must be positive"));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        // The order row serializes every refund decision on it: a request and
        // a resolution, or two racing requests, compute the bound against the
        // same committed figure.
        // Historical correction holds the business before its source snapshot.
        // A new request must serialize before that correction or see its fence.
        authority::lock_business(&mut tx).await?;
        crate::nonplan_returns::lock_source_in(&mut tx, order_id).await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("order-refund:{order_id}"))
            .execute(tx.connection())
            .await?;
        // A replayed request answers its own refund before anything else.
        if let Some(row) = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{REFUND_SELECT} WHERE r.organization_id=$1 AND r.request_key=$2"
        )))
        .bind(organization)
        .bind(&request.request_key)
        .fetch_optional(tx.connection())
        .await?
        {
            let standing = refund_from_row(&row)?;
            if standing.order_id != order_id
                || request
                    .amount_minor
                    .is_some_and(|a| a != standing.amount_minor)
            {
                return Err(WalletError::Conflict(
                    "refund request terms changed for the same idempotency key".into(),
                ));
            }
            tx.commit().await?;
            return Ok(standing);
        }
        let Some(order) = refund_order_in(&mut tx, order_id).await? else {
            return Err(WalletError::NotFound("unknown payment order".into()));
        };
        if order.organization_id != organization {
            // Another organization's order is a not-found, the same scoping
            // the order read uses.
            return Err(WalletError::NotFound("unknown payment order".into()));
        }
        if !order.provider_refund_route {
            return Err(WalletError::Conflict(
                "this order has no provider refund route; contact the business for out-of-band reconciliation".into(),
            ));
        }
        if !crate::plan_usage_corrections::corrected_order_journals_in(&mut tx, order_id)
            .await?
            .is_empty()
        {
            return Err(WalletError::Conflict("this order funds a historical usage correction; review its refund payable before authorizing a payout".into()));
        }
        crate::nonplan_returns::guard_lost_in(&mut tx, order_id).await?;
        // Only money that actually arrived may refund: `paid` or `fulfilled`
        // — a `provider_pending` order has nothing to give back yet.
        if !matches!(order.status.as_str(), "paid" | "fulfilled") {
            return Err(WalletError::Conflict(format!(
                "a {} payment order has nothing refundable",
                order.status
            )));
        }
        if matches!(order.purpose.as_str(), "bundle" | "statement_repayment")
            && order.status != "fulfilled"
        {
            return Err(WalletError::Conflict(
                "payment fulfillment must complete before a refund can be requested".into(),
            ));
        }
        let committed = committed_minor_in(&mut tx, order_id).await?;
        let refundable = order.amount_minor - committed;
        let amount = request.amount_minor.unwrap_or(refundable);
        if amount <= 0 || amount > refundable {
            return Err(WalletError::InvalidInput(format!(
                "the order's refundable remainder is {refundable} minor"
            )));
        }
        let display = display_refund_minor(
            &order,
            amount,
            committed,
            committed_display_minor_in(&mut tx, order_id).await?,
        );
        if display <= 0 {
            return Err(invalid("the refund rates to no display amount"));
        }
        let refund_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO oxsum.refunds\
             (refund_id,order_id,organization_id,business_id,amount_minor,\
              display_amount_minor,display_currency,reason,state,provider_payment_id,\
              requested_by,request_key,hyperswitch_body_id,cash_policy_version) \
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,'requested',$9,$10,$11,true,1)",
        )
        .bind(refund_id)
        .bind(order_id)
        .bind(organization)
        .bind(order.business_id)
        .bind(amount)
        .bind(display)
        .bind(&order.display_currency)
        .bind(request.reason.trim())
        .bind(&order.provider_payment_id)
        .bind(request.requested_by)
        .bind(&request.request_key)
        .execute(tx.connection())
        .await?;
        let standing = refund_in(&mut tx, refund_id)
            .await?
            .ok_or_else(|| invalid("the refund request did not land"))?;
        tx.commit().await?;
        Ok(standing)
    }

    /// The order's refundable remainder in credit-minor — `amount_minor`
    /// minus what live refunds reserve or returned, the promo leg never
    /// counted. The customer surface reads it before naming an amount. A manual
    /// receipt or missing provider route returns `None`, never a payout offer.
    pub async fn order_refundable_minor(
        &self,
        organization: Uuid,
        order_id: Uuid,
    ) -> Result<Option<i64>, WalletError> {
        let row = sqlx::query(
            "SELECT amount_minor FROM oxsum.payment_orders \
             WHERE order_id=$1 AND organization_id=$2 AND status IN ('paid','fulfilled') \
               AND source='provider' AND merchant_id IS NOT NULL AND merchant_version_id IS NOT NULL AND provider_payment_id IS NOT NULL \
               AND (purpose <> 'bundle' OR status='fulfilled') \
               AND (purpose='plan_period' OR NOT EXISTS(SELECT 1 FROM oxsum.disputes d WHERE d.order_id=payment_orders.order_id AND d.state='lost'))",
        )
        .bind(order_id)
        .bind(organization)
        .fetch_optional(self.pool())
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let total: i64 = row.try_get("amount_minor")?;
        let committed: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(amount_minor),0)::bigint FROM oxsum.refunds \
             WHERE order_id=$1 AND (state IN ('requested','provider_pending','succeeded') OR EXISTS(SELECT 1 FROM oxsum.plan_refund_effects e WHERE e.refund_id=refunds.refund_id) OR EXISTS(SELECT 1 FROM oxsum.nonplan_refund_effects e WHERE e.refund_id=refunds.refund_id) OR EXISTS(SELECT 1 FROM oxsum.statement_payment_effects e WHERE e.kind='refund' AND e.source_ref=refunds.refund_id))",
        )
        .bind(order_id)
        .fetch_one(self.pool())
        .await?;
        Ok(Some(total - committed))
    }

    /// One order's refunds — the customer read, scoped to the caller's own
    /// organization like every order read.
    pub async fn order_refunds(
        &self,
        organization: Uuid,
        order_id: Uuid,
    ) -> Result<Vec<OrderRefund>, WalletError> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{REFUND_SELECT} WHERE r.order_id=$1 AND r.organization_id=$2 ORDER BY r.created_at"
        )))
        .bind(order_id)
        .bind(organization)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(refund_from_row).collect()
    }
}
