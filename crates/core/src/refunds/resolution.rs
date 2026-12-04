//! Staff refund resolution, failure handling, and reservation release.

use serde_json::json;
use uuid::Uuid;

use super::{
    OrderRefund, REFUND_MAX_ATTEMPTS, REFUND_RETRY_DELAYS_SECS, RefundDecision, committed_minor_in,
    identifier, invalid, refund_in, refund_order_in,
};
use crate::{BusinessCapability, Db, WalletError, business_staff as authority};

impl Db {
    /// The staff resolution a `requested` refund waits for — `RefundsWrite`,
    /// a personal business-context action. Approve writes the durable
    /// reservation (`provider_pending`, `next_retry_at` due now) *and* the
    /// `issued` credit note naming the order it corrects, in one transaction
    /// with the `finance_audit` row — the PSP is called only after this
    /// commits, so a crash mid-call leaves a retryable reservation, never a
    /// lost refund. Decline lands `declined` with the same audit.
    ///
    /// Returns `(refund, needs_provider_call)`: the caller issues the PSP
    /// refund only for an approved row this call moved — a replayed resolve
    /// answers the standing refund without asking for a second provider call.
    pub async fn resolve_order_refund(
        &self,
        token: &str,
        refund_id: Uuid,
        decision: RefundDecision,
        reason: Option<&str>,
        idempotency_key: &str,
    ) -> Result<(OrderRefund, bool), WalletError> {
        authority::validate(idempotency_key, reason)?;
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        let actor = authority::require_capability(
            &mut tx,
            business,
            token,
            BusinessCapability::RefundsWrite,
        )
        .await?;
        let order_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT order_id FROM oxsum.refunds WHERE refund_id=$1 AND business_id=$2",
        )
        .bind(refund_id)
        .bind(business)
        .fetch_optional(tx.connection())
        .await?;
        if let Some(order_id) = order_id {
            crate::nonplan_returns::lock_source_in(&mut tx, order_id).await?;
        }
        let Some(existing) = refund_in(&mut tx, refund_id).await? else {
            return Err(WalletError::NotFound("unknown refund".into()));
        };
        if existing.business_id != business {
            return Err(WalletError::NotFound("unknown refund".into()));
        }
        if existing.state != "requested" || existing.cash_effect.is_some() {
            // A terminal or in-flight row is the resolve's own replay —
            // answer it without re-deciding. `provider_pending` also means a
            // prior approve committed; the provider call is not re-requested
            // (its retry owns re-issuing).
            tx.commit().await?;
            return Ok((existing, false));
        }
        let reason = reason.map(str::trim).filter(|r| !r.is_empty());
        let audit_id = Uuid::new_v4();
        match decision {
            RefundDecision::Decline => {
                sqlx::query(
                    "UPDATE oxsum.refunds SET state='declined',resolved_by=$2,\
                     audit_ref=$3,updated_at=now() WHERE refund_id=$1",
                )
                .bind(refund_id)
                .bind(actor.user_id)
                .bind(audit_id)
                .execute(tx.connection())
                .await?;
                sqlx::query(
                    "INSERT INTO oxsum.finance_audit\
                     (audit_id,business_id,actor_user_id,action,target,detail,idempotency_key) \
                     VALUES($1,$2,$3,'refund.decline',$4,$5,$6)",
                )
                .bind(audit_id)
                .bind(business)
                .bind(actor.user_id)
                .bind(refund_id.to_string())
                .bind(json!({
                    "orderId": existing.order_id,
                    "amountMinor": existing.amount_minor,
                    "reason": reason,
                }))
                .bind(idempotency_key)
                .execute(tx.connection())
                .await?;
                let standing = refund_in(&mut tx, refund_id)
                    .await?
                    .ok_or_else(|| invalid("the refund did not land"))?;
                tx.commit().await?;
                Ok((standing, false))
            }
            RefundDecision::Approve => {
                crate::nonplan_returns::guard_lost_in(&mut tx, existing.order_id).await?;
                if !crate::plan_usage_corrections::corrected_order_journals_in(
                    &mut tx,
                    existing.order_id,
                )
                .await?
                .is_empty()
                {
                    return Err(WalletError::Conflict("this order funds a historical usage correction; review its refund payable before provider authorization".into()));
                }
                // Re-check the bound inside the locked transaction: refunds
                // resolved since the request was written may have consumed
                // the remainder this one was sized against.
                let order = refund_order_in(&mut tx, existing.order_id)
                    .await?
                    .ok_or_else(|| invalid("the refund's order is gone"))?;
                if !order.provider_refund_route {
                    return Err(WalletError::Conflict(
                        "this order has no provider refund route; contact the business for out-of-band reconciliation".into(),
                    ));
                }
                if matches!(order.purpose.as_str(), "bundle" | "statement_repayment")
                    && order.status != "fulfilled"
                {
                    return Err(WalletError::Conflict(
                        "payment fulfillment must complete before refund approval".into(),
                    ));
                }
                let committed =
                    committed_minor_in(&mut tx, existing.order_id).await? - existing.amount_minor; // the request's own reservation counts too
                if committed + existing.amount_minor > order.amount_minor {
                    return Err(WalletError::Conflict(
                        "the order's refundable remainder no longer covers this refund".into(),
                    ));
                }
                // The reservation and the note land together: the note's
                // `issued` state says its ledger entry is not booked yet —
                // the wallet credit lands when the signed refund event does.
                let note_id = Uuid::new_v4();
                sqlx::query(
                    "INSERT INTO oxsum.credit_notes\
                     (credit_note_id,organization_id,order_id,refund_id,amount_minor,reason,state,issued_by,audit_ref) \
                     VALUES($1,$2,$3,$4,$5,$6,'issued',$7,$8)",
                )
                .bind(note_id)
                .bind(existing.organization_id)
                .bind(existing.order_id)
                .bind(refund_id)
                .bind(existing.amount_minor)
                .bind(format!(
                    "refund of order {} — {}",
                    existing.order_id,
                    reason.unwrap_or(existing.reason.as_str())
                ))
                .bind(actor.user_id)
                .bind(audit_id)
                .execute(tx.connection())
                .await?;
                sqlx::query(
                    "UPDATE oxsum.refunds SET state='provider_pending',resolved_by=$2,\
                     audit_ref=$3,next_retry_at=now(),updated_at=now() WHERE refund_id=$1",
                )
                .bind(refund_id)
                .bind(actor.user_id)
                .bind(audit_id)
                .execute(tx.connection())
                .await?;
                sqlx::query(
                    "INSERT INTO oxsum.finance_audit\
                     (audit_id,business_id,actor_user_id,action,target,detail,note_id,idempotency_key) \
                     VALUES($1,$2,$3,'refund.approve',$4,$5,$6,$7)",
                )
                .bind(audit_id)
                .bind(business)
                .bind(actor.user_id)
                .bind(refund_id.to_string())
                .bind(json!({
                    "orderId": existing.order_id,
                    "amountMinor": existing.amount_minor,
                    "displayAmountMinor": existing.display_amount_minor,
                    "displayCurrency": existing.display_currency,
                    "reason": reason,
                }))
                .bind(note_id)
                .bind(idempotency_key)
                .execute(tx.connection())
                .await?;
                let standing = refund_in(&mut tx, refund_id)
                    .await?
                    .ok_or_else(|| invalid("the refund did not land"))?;
                tx.commit().await?;
                Ok((standing, true))
            }
        }
    }

    /// Records the PSP handle a refund's provider call returned. The refund
    /// stays `provider_pending` — the signed webhook is the only terminal
    /// truth — but the provider's own id is what the `refund_*` events name,
    /// and a PSP that already answers `succeeded` lets the success event's
    /// dedup settle it. New Hyperswitch requests pin the refund UUID in the
    /// provider body; known historical handles are retrieval-only.
    pub async fn note_refund_provider(
        &self,
        refund_id: Uuid,
        provider_refund_id: &str,
    ) -> Result<(), WalletError> {
        if !identifier(provider_refund_id) {
            return Err(invalid("invalid provider refund reference"));
        }
        let updated = sqlx::query(
            "UPDATE oxsum.refunds SET provider_refund_id=$2,updated_at=now() \
             WHERE refund_id=$1 \
               AND (provider_refund_id IS NULL OR provider_refund_id=$2)",
        )
        .bind(refund_id)
        .bind(provider_refund_id)
        .execute(self.pool())
        .await?
        .rows_affected();
        // A PSP returning a different `provider_refund_id` than the one already
        // stored must not silently no-op: `find_refund_for_event` can never match
        // a `refund_*` event to a refund that keeps its old handle. Surface the
        // mismatch like `note_deposit_refund` does. The same id re-offered after
        // the refund left `provider_pending` (a failed event released it, then a
        // late success re-noted the handle) is not a mismatch — 0 rows only
        // conflicts when a *different* reference is already stored.
        if updated != 1 {
            let stored: Option<String> = sqlx::query_scalar(
                "SELECT provider_refund_id FROM oxsum.refunds WHERE refund_id=$1",
            )
            .bind(refund_id)
            .fetch_optional(self.pool())
            .await?
            .flatten();
            if stored.as_deref() == Some(provider_refund_id) {
                return Ok(());
            }
            return Err(WalletError::Conflict(
                "provider refund reference differs".into(),
            ));
        }
        Ok(())
    }

    /// Reschedules an ambiguous or acknowledged provider outcome within a
    /// bounded recovery budget. Exhaustion stops automatic calls but keeps the
    /// reservation and issued note intact until an authenticated terminal event.
    pub async fn retry_order_refund(&self, refund_id: Uuid) -> Result<(), WalletError> {
        sqlx::query(
            "UPDATE oxsum.refunds SET retry_count=LEAST(retry_count+1,$3),\
             next_retry_at=CASE WHEN retry_count+1 < $3 THEN now() + \
               (($2::bigint[])[LEAST(retry_count+1,$3)] * interval '1 second') ELSE NULL END,\
             updated_at=now() WHERE refund_id=$1 AND state='provider_pending'",
        )
        .bind(refund_id)
        .bind(REFUND_RETRY_DELAYS_SECS.as_slice())
        .bind(REFUND_MAX_ATTEMPTS)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Records a failed compatibility caller's attempt conservatively. A
    /// transport error or exhausted budget cannot prove that no refund exists,
    /// so this never releases money. New callers claim before I/O and use
    /// [`Self::refuse_claimed_refund`] only for a proven first-attempt refusal.
    pub async fn fail_order_refund(
        &self,
        refund_id: Uuid,
        _error: &str,
    ) -> Result<OrderRefund, WalletError> {
        self.retry_order_refund(refund_id).await?;
        self.refund_retry_target(refund_id)
            .await?
            .map(|target| target.refund)
            .ok_or_else(|| WalletError::NotFound("unknown refund".into()))
    }

    /// Releases a refund's reservation inside the caller's transaction:
    /// `provider_pending → released`, the issued note → `reversed`, and the
    /// audit detail records the reason the bound freed.
    pub(super) async fn release_refund_in(
        &self,
        tx: &mut crate::FinancialOp,
        refund: &OrderRefund,
        reason: Option<&str>,
    ) -> Result<(), WalletError> {
        sqlx::query(
            "UPDATE oxsum.refunds SET state='released',next_retry_at=NULL,updated_at=now() \
             WHERE refund_id=$1",
        )
        .bind(refund.refund_id)
        .execute(tx.connection())
        .await?;
        sqlx::query(
            "UPDATE oxsum.credit_notes SET state='reversed',updated_at=now() \
             WHERE refund_id=$1 AND state='issued'",
        )
        .bind(refund.refund_id)
        .execute(tx.connection())
        .await?;
        sqlx::query(
            "INSERT INTO oxsum.finance_audit\
             (audit_id,business_id,actor_user_id,action,target,detail,idempotency_key) \
             VALUES($1,$2,$3,'refund.release',$4,$5,$6)",
        )
        .bind(Uuid::new_v4())
        .bind(refund.business_id)
        .bind(refund.resolved_by.unwrap_or_else(Uuid::nil))
        .bind(refund.refund_id.to_string())
        .bind(json!({
            "orderId": refund.order_id,
            "amountMinor": refund.amount_minor,
            "reason": reason,
        }))
        .bind(Option::<String>::None)
        .execute(tx.connection())
        .await?;
        Ok(())
    }
}
