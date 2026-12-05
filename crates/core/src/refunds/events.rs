//! Provider webhook settlement, dispute recording, and retry claims for refunds.

use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

use super::{
    OrderRefund, REFUND_MAX_ATTEMPTS, REFUND_RETRY_DELAYS_SECS, REFUND_SELECT, RefundRetryTarget,
    invalid, refund_from_row, refund_in, refund_order_in,
};
use crate::{
    Db, MerchantEventKind, MerchantEventReceipt, WalletError, business_staff as authority,
};

impl Db {
    /// Applies a classified merchant event to the refund it names — the
    /// `refund_succeeded`/`refund_failed`/`dispute` half of
    /// [`Self::apply_order_event`]'s family. The signed event is the only
    /// cash truth: `refund_succeeded` records full Cash against original
    /// source or review suspense; `refund_failed` releases the reservation; a
    /// `dispute` opens its own contested record. The event is marked applied
    /// exactly once, whatever it did — a duplicate or a refund that already
    /// settled answers the standing state.
    ///
    /// `wallet` is the refund organization's ledger — the caller resolves it
    /// from the order, like the fulfillment path does.
    pub async fn apply_refund_event(
        &self,
        wallet: &crate::Wallet,
        receipt: &MerchantEventReceipt,
        on: time::Date,
    ) -> Result<(), WalletError> {
        if receipt.state != "accepted" {
            return Ok(());
        }
        // Only the retained receipt selects kind, merchant and order. Public
        // receipt fields are a routing convenience, never source authority.
        let standing = self.retry_merchant_event(receipt.id).await?;
        if !matches!(standing.state.as_str(), "accepted" | "applied") {
            return Err(WalletError::Conflict(
                "merchant event is not accepted".into(),
            ));
        }
        if standing.kind != receipt.kind
            || standing.merchant_id != receipt.merchant_id
            || standing.version_id != receipt.version_id
            || standing.payment_id != receipt.payment_id
            || standing.event_id != receipt.event_id
        {
            return Err(WalletError::Conflict(
                "merchant receipt coordinates changed".into(),
            ));
        }
        let event = self
            .merchant_event_data(receipt.id)
            .await?
            .ok_or_else(|| invalid("missing stored merchant event"))?;
        match receipt.kind {
            MerchantEventKind::RefundSucceeded => {
                self.settle_order_refund(wallet, &event, receipt, on)
                    .await?;
            }
            MerchantEventKind::RefundFailed => {
                self.fail_refund_event(&event, receipt).await?;
            }
            MerchantEventKind::Dispute => {
                self.record_order_dispute(&event, receipt).await?;
            }
            _ => return Ok(()),
        }
        self.mark_merchant_event_applied(receipt.id).await?;
        Ok(())
    }

    /// The `refund_succeeded` arm: find the refund the provider id names —
    /// the order's own row when the event carries no `refund_id` (a rail that
    /// echoes only the payment) — and retain full Cash under the refund-derived
    /// ledger key. Plan and non-plan source policies own their atomic effects;
    /// an old non-plan effect requires the explicit historical recovery path.
    async fn settle_order_refund(
        &self,
        wallet: &crate::Wallet,
        event: &crate::VerifiedMerchantEvent,
        receipt: &MerchantEventReceipt,
        on: time::Date,
    ) -> Result<(), WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let refund = self.find_refund_for_event(&mut tx, event, receipt).await?;
        let Some(refund) = refund else {
            tx.commit().await?;
            return Ok(());
        };
        drop(tx);
        let late = refund.state != "provider_pending";
        let purpose: Option<String> =
            sqlx::query_scalar("SELECT purpose FROM oxsum.payment_orders WHERE order_id=$1")
                .bind(refund.order_id)
                .fetch_optional(self.pool())
                .await?;
        if purpose.as_deref() == Some("statement_repayment") {
            return crate::statement_payments::refund(self, wallet, refund.refund_id, receipt, on)
                .await;
        }
        if purpose.as_deref() != Some("plan_period") {
            return self
                .settle_nonplan_refund(wallet, refund.refund_id, receipt.id, on)
                .await;
        }
        if refund.state == "declined" {
            return Ok(());
        }
        let mut tx = wallet.begin_financial().await?;
        wallet.require_customer(refund.organization_id)?;
        wallet.lock_append_in(&mut tx).await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("order-refund:{}", refund.refund_id))
            .execute(tx.connection())
            .await?;
        let Some(current) = refund_in(&mut tx, refund.refund_id).await? else {
            tx.commit().await?;
            return Ok(());
        };
        // Terminal states are immutable by the row guard: a late success on a
        // `released`/`failed` refund can only be recorded — the money came
        // back anyway, so the atomic plan allocation and audit retain it.
        // Non-terminal states
        // land `succeeded`.
        if !matches!(
            current.state.as_str(),
            "succeeded" | "declined" | "failed" | "released"
        ) {
            sqlx::query(
                "UPDATE oxsum.refunds SET state='succeeded',\
                 provider_refund_id=COALESCE(provider_refund_id,$2),next_retry_at=NULL,updated_at=now() \
                 WHERE refund_id=$1",
            )
            .bind(refund.refund_id)
            .bind(event.refund_id.as_deref())
            .execute(tx.connection())
            .await?;
        }
        // Plan cash, source allocation, credit note and customer documents
        // share this transaction. Recovery of a succeeded legacy refund follows
        // the same source-bound path instead of returning before its missing leg.
        let allocation = self
            .apply_plan_refund_in(
                &mut tx,
                wallet,
                refund.refund_id,
                Some(receipt.id),
                current.state == "succeeded",
                true,
                on,
            )
            .await?;
        let entry_id = allocation.entry_id;
        if entry_id.is_none() || late {
            sqlx::query(
                "INSERT INTO oxsum.finance_audit\
                 (audit_id,business_id,actor_user_id,action,target,detail,idempotency_key) \
                 VALUES($1,$2,$3,'refund.approve',$4,$5,$6) ON CONFLICT DO NOTHING",
            )
            .bind(Uuid::new_v4())
            .bind(refund.business_id)
            .bind(refund.resolved_by.unwrap_or_else(Uuid::nil))
            .bind(refund.refund_id.to_string())
            .bind(json!({
                "orderId": refund.order_id,
                "amountMinor": refund.amount_minor,
                "compensation": if entry_id.is_none() {
                    "insufficientFunds"
                } else {
                    "booked"
                },
                "lateEvent": if late { Some(receipt.event_id.as_str()) } else { None },
                "previousState": refund.state,
            }))
            .bind(format!("refund-settle:{}:{}", refund.refund_id, receipt.id))
            .execute(tx.connection())
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Resolves only inside the authenticated order and exact refund terms.
    /// New Hyperswitch body IDs allow an early event to find its own refund;
    /// an unknown supplied ID never falls back to another partial reservation.
    async fn find_refund_for_event(
        &self,
        tx: &mut crate::FinancialOp,
        event: &crate::VerifiedMerchantEvent,
        receipt: &MerchantEventReceipt,
    ) -> Result<Option<OrderRefund>, WalletError> {
        let Some(order_id) = receipt.payment_id else {
            return Ok(None);
        };
        let rows = if let Some(provider_refund) = event.refund_id.as_deref() {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "{REFUND_SELECT} WHERE r.order_id=$1 AND (r.provider_refund_id=$2 OR \
                 (r.provider_refund_id IS NULL AND r.hyperswitch_body_id AND r.refund_id::text=$2)) FOR UPDATE OF r"
            ))).bind(order_id).bind(provider_refund).fetch_all(tx.connection()).await?
        } else {
            let retained = sqlx::query(sqlx::AssertSqlSafe(format!(
                "{REFUND_SELECT} WHERE r.order_id=$1 AND (EXISTS(SELECT 1 FROM oxsum.nonplan_refund_effects e WHERE e.refund_id=r.refund_id AND e.event_receipt_id=$2) OR EXISTS(SELECT 1 FROM oxsum.statement_payment_effects e WHERE e.source_ref=r.refund_id AND e.kind='refund' AND e.event_receipt_id=$2)) FOR UPDATE OF r"
            ))).bind(order_id).bind(receipt.id).fetch_all(tx.connection()).await?;
            if retained.is_empty() {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "{REFUND_SELECT} WHERE r.order_id=$1 AND r.state='provider_pending' FOR UPDATE OF r"
                )))
                .bind(order_id)
                .fetch_all(tx.connection())
                .await?
            } else {
                retained
            }
        };
        // A legacy payment-only event is usable only with one unambiguous
        // reservation. Amount, currency and customer must still agree.
        if rows.len() != 1 {
            return Err(WalletError::Conflict(
                "refund event has no unique reservation; reconcile it".into(),
            ));
        }
        let refund = refund_from_row(&rows[0])?;
        if event.organization_id != Some(refund.organization_id)
            || event.amount_minor != Some(refund.display_amount_minor)
            || event.currency.as_deref() != Some(refund.display_currency.as_str())
        {
            return Err(WalletError::Conflict(
                "refund event terms differ from the reservation".into(),
            ));
        }
        Ok(Some(refund))
    }

    /// The `refund_failed` arm: the PSP's definite refusal releases the
    /// reservation — `released` frees the bound, the issued note reverses,
    /// and the audit keeps the provider's reason.
    async fn fail_refund_event(
        &self,
        event: &crate::VerifiedMerchantEvent,
        receipt: &MerchantEventReceipt,
    ) -> Result<(), WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let Some(refund) = self.find_refund_for_event(&mut tx, event, receipt).await? else {
            tx.commit().await?;
            return Ok(());
        };
        if refund.state == "provider_pending" {
            self.release_refund_in(&mut tx, &refund, Some("provider refund failed"))
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Retain one authenticated case with an exact original fiat-to-credit amount.
    /// Duplicate notifications preserve the first case and never track it twice.
    pub async fn record_order_dispute(
        &self,
        event: &crate::VerifiedMerchantEvent,
        receipt: &MerchantEventReceipt,
    ) -> Result<(), WalletError> {
        let Some(order_id) = receipt.payment_id else {
            return Ok(());
        };
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        // Correction and historical repair capture all source events while
        // holding Business ownership. Intake must precede that snapshot or wait
        // until its atomic replacement has committed, before locking the order.
        authority::lock_business(&mut tx).await?;
        let stored = sqlx::query("SELECT merchant_id,version_id,event_id,state FROM oxsum.merchant_event_inbox WHERE receipt_id=$1")
            .bind(receipt.id).fetch_optional(tx.connection()).await?
            .ok_or_else(|| invalid("missing stored dispute receipt"))?;
        let retained = crate::merchant_events::data_in(&mut tx, receipt.id)
            .await?
            .ok_or_else(|| invalid("missing stored dispute event"))?;
        if !matches!(
            stored.try_get::<String, _>("state")?.as_str(),
            "accepted" | "applied"
        ) || stored.try_get::<Uuid, _>("merchant_id")? != receipt.merchant_id
            || stored.try_get::<Uuid, _>("version_id")? != receipt.version_id
            || stored.try_get::<String, _>("event_id")? != receipt.event_id
            || retained.kind != MerchantEventKind::Dispute
            || retained.kind != receipt.kind
            || retained.payment_id != Some(order_id)
            || serde_json::to_value(&retained).map_err(crate::error::invalid)?
                != serde_json::to_value(event).map_err(crate::error::invalid)?
        {
            return Err(WalletError::Conflict(
                "dispute differs from its accepted receipt".into(),
            ));
        }
        let organization: Uuid = sqlx::query_scalar(
            "SELECT organization_id FROM oxsum.payment_orders WHERE order_id=$1",
        )
        .bind(order_id)
        .fetch_one(tx.connection())
        .await?;
        tx.lock_organization(organization).await?;
        let provider_dispute_id = retained
            .refund_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| {
                WalletError::Conflict("dispute source requires review: missingDisputeId".into())
            })?;
        let claimed: bool =
            sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1,0))")
                .bind(format!(
                    "merchant-dispute:{}:{provider_dispute_id}",
                    receipt.merchant_id
                ))
                .fetch_one(tx.connection())
                .await?;
        if !claimed {
            return Err(WalletError::PoolBusy);
        }
        let purpose: Option<String> =
            sqlx::query_scalar("SELECT purpose FROM oxsum.payment_orders WHERE order_id=$1")
                .bind(order_id)
                .fetch_optional(tx.connection())
                .await?;
        if purpose.as_deref().is_some_and(|p| p != "plan_period") {
            crate::nonplan_returns::lock_source_in(&mut tx, order_id).await?;
        }
        let Some(order) = refund_order_in(&mut tx, order_id).await? else {
            tx.commit().await?;
            return Ok(());
        };
        let amount = match crate::nonplan_returns::disputed_minor(
            order.amount_minor,
            order.display_amount_minor,
            &order.display_currency,
            &retained,
        ) {
            Ok(amount) => amount,
            Err(reason) => {
                sqlx::query("UPDATE oxsum.merchant_event_inbox SET reason=$2,updated_at=now() WHERE receipt_id=$1 AND state='accepted'")
                    .bind(receipt.id).bind(reason).execute(tx.connection()).await?;
                tx.commit().await?;
                return Err(WalletError::Conflict(format!(
                    "dispute source requires review: {reason}"
                )));
            }
        };
        let currency = order.display_currency.as_str();
        let standing = sqlx::query("SELECT order_id,organization_id,amount_minor,currency FROM oxsum.disputes WHERE merchant_id=$1 AND provider_dispute_id=$2")
            .bind(receipt.merchant_id).bind(provider_dispute_id).fetch_optional(tx.connection()).await?;
        if let Some(standing) = standing {
            if standing.try_get::<Uuid, _>("order_id")? != order_id
                || standing.try_get::<Uuid, _>("organization_id")? != order.organization_id
                || standing.try_get::<i64, _>("amount_minor")? != amount
                || standing.try_get::<String, _>("currency")? != currency
            {
                sqlx::query("UPDATE oxsum.merchant_event_inbox SET reason='disputeTermsMismatch',updated_at=now() WHERE receipt_id=$1 AND state='accepted'")
                    .bind(receipt.id).execute(tx.connection()).await?;
                tx.commit().await?;
                return Err(WalletError::Conflict(
                    "dispute case has incompatible original terms".into(),
                ));
            }
            tx.commit().await?;
            return Ok(());
        }
        sqlx::query("INSERT INTO oxsum.disputes(dispute_id,order_id,organization_id,merchant_id,provider_dispute_id,amount_minor,currency,state,inbox_receipt_id) VALUES($1,$2,$3,$4,$5,$6,$7,'opened',$8)")
            .bind(Uuid::new_v4()).bind(order_id).bind(order.organization_id).bind(receipt.merchant_id)
            .bind(provider_dispute_id).bind(amount).bind(currency).bind(receipt.id).execute(tx.connection()).await?;
        if order.purpose == "plan_period" {
            self.track_journal_dispute_in(&mut tx, order_id, amount)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The retry sweep's work list: `provider_pending` refunds whose next
    /// attempt is due, in bounded pages. This read does not acquire a lease:
    /// callers must use [`Self::claim_refund_attempt`] before provider I/O.
    /// Retained unrouteable/manual rows remain visible but cannot spend retries.
    pub async fn due_refund_retries(&self, limit: i64) -> Result<Vec<OrderRefund>, WalletError> {
        if !(1..=100).contains(&limit) {
            return Err(invalid("limit must be 1..100"));
        }
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{REFUND_SELECT} WHERE r.state='provider_pending' AND r.next_retry_at <= now() AND e.refund_id IS NULL \
             AND EXISTS(SELECT 1 FROM oxsum.payment_orders p WHERE p.order_id=r.order_id AND p.source='provider' AND p.merchant_id IS NOT NULL AND p.merchant_version_id IS NOT NULL AND p.provider_payment_id IS NOT NULL) \
             ORDER BY r.next_retry_at LIMIT $1"
        )))
        .bind(limit)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(refund_from_row).collect()
    }

    /// Claims one due recovery attempt before network I/O. The row lease and
    /// attempt budget survive a process crash; concurrent workers cannot spend
    /// the same attempt. Exhaustion retains the reservation for reconciliation.
    pub async fn claim_refund_attempt(
        &self,
        refund_id: Uuid,
    ) -> Result<Option<RefundRetryTarget>, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let order: Option<(Uuid,String)> = sqlx::query_as("SELECT r.order_id,p.purpose FROM oxsum.refunds r JOIN oxsum.payment_orders p USING(order_id) WHERE refund_id=$1 AND p.source='provider' AND p.merchant_id IS NOT NULL AND p.merchant_version_id IS NOT NULL AND p.provider_payment_id IS NOT NULL")
            .bind(refund_id).fetch_optional(tx.connection()).await?;
        let Some((order, purpose)) = order else {
            return Ok(None);
        };
        if purpose != "plan_period" {
            match crate::nonplan_returns::lock_source_in(&mut tx, order).await {
                Ok(()) => {}
                Err(WalletError::PoolBusy) => {
                    tx.rollback().await?;
                    return Ok(None);
                }
                Err(error) => return Err(error),
            }
        }
        let changed = sqlx::query(
            "UPDATE oxsum.refunds SET retry_count=retry_count+1,\
             next_retry_at=CASE WHEN retry_count+1 < $2 THEN now() + \
             (($3::bigint[])[retry_count+1] * interval '1 second') ELSE NULL END,updated_at=now() \
             WHERE refund_id=$1 AND state='provider_pending' AND next_retry_at<=now() AND retry_count<$2 AND NOT EXISTS(SELECT 1 FROM oxsum.nonplan_refund_effects e WHERE e.refund_id=refunds.refund_id)"
        ).bind(refund_id).bind(REFUND_MAX_ATTEMPTS).bind(REFUND_RETRY_DELAYS_SECS.as_slice())
            .execute(tx.connection()).await?.rows_affected();
        tx.commit().await?;
        if changed == 0 {
            return Ok(None);
        }
        self.refund_retry_target(refund_id).await
    }

    /// Releases a first claimed attempt only when the adapter proves a refusal
    /// before creation. Later refusals cannot disprove an earlier lost response.
    pub async fn refuse_claimed_refund(&self, refund_id: Uuid) -> Result<bool, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let Some(refund) = refund_in(&mut tx, refund_id).await? else {
            return Ok(false);
        };
        let release = refund.state == "provider_pending"
            && refund.retry_count == 1
            && refund.provider_refund_id.is_none();
        if release {
            self.release_refund_in(&mut tx, &refund, Some("provider refused before creation"))
                .await?;
        }
        tx.commit().await?;
        Ok(release)
    }

    /// Everything a refund's PSP retry needs: the refund plus its order's
    /// merchant coordinates and provider payment — the caller resolves the
    /// signing context from the pair.
    pub async fn refund_retry_target(
        &self,
        refund_id: Uuid,
    ) -> Result<Option<RefundRetryTarget>, WalletError> {
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{REFUND_SELECT} WHERE r.refund_id=$1"
        )))
        .bind(refund_id)
        .fetch_optional(self.pool())
        .await?;
        let Some(refund) = row.as_ref().map(refund_from_row).transpose()? else {
            return Ok(None);
        };
        let Some(order) = sqlx::query(
            "SELECT merchant_id,merchant_version_id,provider_payment_id \
             FROM oxsum.payment_orders WHERE order_id=$1 AND source='provider' \
               AND merchant_id IS NOT NULL AND merchant_version_id IS NOT NULL AND provider_payment_id IS NOT NULL",
        )
        .bind(refund.order_id)
        .fetch_optional(self.pool())
        .await? else {
            return Ok(None);
        };
        Ok(Some(RefundRetryTarget {
            refund,
            merchant_id: order.try_get("merchant_id")?,
            merchant_version_id: order.try_get("merchant_version_id")?,
            provider_payment_id: order.try_get("provider_payment_id")?,
        }))
    }
}
