//! Business finance listings and audit queries for refunds, credit notes, and disputes.

use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    FinanceAuditEntry, FinanceAuditPage, OrderCreditNote, OrderCreditNotePage, OrderDisputePage,
    OrderRefund, OrderRefundPage, REFUND_SELECT, dispute_from_row, invalid, refund_from_row,
    refund_in,
};
use crate::{BusinessCapability, Db, WalletError, business_staff as authority};

impl Db {
    /// The business's refunds, newest first — the staff finance list.
    /// `ReportsRead` covers reads; `RefundsWrite` is for the resolve.
    pub async fn business_refunds(
        &self,
        token: &str,
        after: Option<Uuid>,
        limit: i64,
    ) -> Result<OrderRefundPage, WalletError> {
        if !(1..=100).contains(&limit) {
            return Err(invalid("limit must be 1..100"));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{REFUND_SELECT} WHERE r.business_id=$1 AND ($2::uuid IS NULL OR r.refund_id>$2) \
             ORDER BY r.refund_id LIMIT $3"
        )))
        .bind(business)
        .bind(after)
        .bind(limit + 1)
        .fetch_all(tx.connection())
        .await?;
        let mut refunds = rows
            .iter()
            .map(refund_from_row)
            .collect::<Result<Vec<_>, _>>()?;
        let more = refunds.len() > limit as usize;
        refunds.truncate(limit as usize);
        let next_cursor = if more {
            refunds.last().map(|r| r.refund_id)
        } else {
            None
        };
        tx.commit().await?;
        Ok(OrderRefundPage {
            refunds,
            next_cursor,
        })
    }

    /// One refund the business owns — the staff read behind `resolve`.
    pub async fn business_refund(
        &self,
        token: &str,
        refund_id: Uuid,
    ) -> Result<Option<OrderRefund>, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        let refund = refund_in(&mut tx, refund_id).await?;
        tx.commit().await?;
        Ok(refund.filter(|r| r.business_id == business))
    }

    /// The business's order-linked credit notes — the corrections the refund
    /// flow issues, newest first, as the finance surface lists them.
    pub async fn business_order_credit_notes(
        &self,
        token: &str,
        after: Option<Uuid>,
        limit: i64,
    ) -> Result<OrderCreditNotePage, WalletError> {
        if !(1..=100).contains(&limit) {
            return Err(invalid("limit must be 1..100"));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        let rows = sqlx::query(
            "SELECT n.credit_note_id,n.organization_id,n.order_id,n.refund_id,n.entry_id,\
                    n.amount_minor,n.reason,n.state,n.created_at,e.effect AS cash_effect \
             FROM oxsum.credit_notes n JOIN oxsum.refunds r ON r.refund_id=n.refund_id \
             LEFT JOIN oxsum.nonplan_refund_effects e ON e.refund_id=r.refund_id \
             WHERE r.business_id=$1 AND n.order_id IS NOT NULL \
               AND ($2::uuid IS NULL OR n.credit_note_id>$2) \
             ORDER BY n.credit_note_id LIMIT $3",
        )
        .bind(business)
        .bind(after)
        .bind(limit + 1)
        .fetch_all(tx.connection())
        .await?;
        let mut notes = rows
            .iter()
            .map(|row| {
                Ok(OrderCreditNote {
                    credit_note_id: row.try_get("credit_note_id")?,
                    organization_id: row.try_get("organization_id")?,
                    order_id: row.try_get("order_id")?,
                    refund_id: row.try_get("refund_id")?,
                    entry_id: row.try_get("entry_id")?,
                    amount_minor: row.try_get("amount_minor")?,
                    reason: row.try_get("reason")?,
                    state: row.try_get("state")?,
                    cash_effect: row
                        .try_get::<Option<serde_json::Value>, _>("cash_effect")?
                        .map(serde_json::from_value)
                        .transpose()
                        .map_err(crate::error::invalid)?,
                    created_at: row.try_get("created_at")?,
                })
            })
            .collect::<Result<Vec<OrderCreditNote>, WalletError>>()?;
        let more = notes.len() > limit as usize;
        notes.truncate(limit as usize);
        let next_cursor = if more {
            notes.last().map(|n| n.credit_note_id)
        } else {
            None
        };
        tx.commit().await?;
        Ok(OrderCreditNotePage { notes, next_cursor })
    }

    /// The business's disputes — contested charges only, never refunds.
    pub async fn business_disputes(
        &self,
        token: &str,
        after: Option<Uuid>,
        limit: i64,
    ) -> Result<OrderDisputePage, WalletError> {
        if !(1..=100).contains(&limit) {
            return Err(invalid("limit must be 1..100"));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        let rows = sqlx::query(
            "SELECT d.dispute_id,d.order_id,d.organization_id,d.provider_dispute_id,\
                    d.amount_minor,d.currency,d.state,d.recharge_entry_id,d.created_at,d.updated_at,c.effect AS cash_correction \
             FROM oxsum.disputes d JOIN oxsum.merchant_accounts m USING(merchant_id) \
             LEFT JOIN oxsum.nonplan_chargeback_corrections c USING(dispute_id) \
             WHERE m.business_id=$1 AND ($2::uuid IS NULL OR d.dispute_id>$2) \
             ORDER BY d.dispute_id LIMIT $3",
        )
        .bind(business)
        .bind(after)
        .bind(limit + 1)
        .fetch_all(tx.connection())
        .await?;
        let mut disputes = rows
            .iter()
            .map(dispute_from_row)
            .collect::<Result<Vec<_>, _>>()?;
        let more = disputes.len() > limit as usize;
        disputes.truncate(limit as usize);
        let next_cursor = if more {
            disputes.last().map(|d| d.dispute_id)
        } else {
            None
        };
        tx.commit().await?;
        Ok(OrderDisputePage {
            disputes,
            next_cursor,
        })
    }

    /// The business's finance audit — one immutable row per staff financial
    /// action, newest first. `action` narrows to one audited action. This is
    /// the staff console's audit page (T24): the same `finance_audit` the
    /// refund/dispute/journal/statement/reconciliation writes already land.
    /// `after` is the previous page's last audit id; the keyset resolves its
    /// `created_at` back under the same business so the cursor stays opaque.
    pub async fn business_finance_audit(
        &self,
        token: &str,
        after: Option<Uuid>,
        action: Option<&str>,
        limit: i64,
    ) -> Result<FinanceAuditPage, WalletError> {
        if !(1..=100).contains(&limit) {
            return Err(invalid("limit must be 1..100"));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let business = authority::lock_business(&mut tx).await?;
        authority::require_capability(&mut tx, business, token, BusinessCapability::ReportsRead)
            .await?;
        // Resolve the cursor's audit id to its `(created_at, audit_id)` keyset
        // under this business; a foreign or unknown id pages from the top.
        let cursor: Option<(OffsetDateTime, Uuid)> = match after {
            Some(id) => {
                let row = sqlx::query(
                    "SELECT created_at, audit_id FROM oxsum.finance_audit \
                     WHERE business_id=$1 AND audit_id=$2",
                )
                .bind(business)
                .bind(id)
                .fetch_optional(tx.connection())
                .await?;
                match row {
                    Some(r) => Some((r.try_get("created_at")?, r.try_get("audit_id")?)),
                    None => None,
                }
            }
            None => None,
        };
        // One row over the page is the "there is more" signal. The keyset is
        // (created_at, audit_id) descending — the audit's own ordering.
        let rows = sqlx::query(
            "SELECT audit_id,actor_user_id,action,target,detail,note_id,created_at \
             FROM oxsum.finance_audit \
             WHERE business_id=$1 \
               AND ($2::text IS NULL OR action=$2) \
               AND ($3::timestamptz IS NULL OR (created_at,audit_id)<($3,$4)) \
             ORDER BY created_at DESC, audit_id DESC LIMIT $5",
        )
        .bind(business)
        .bind(action)
        .bind(cursor.map(|c| c.0))
        .bind(cursor.map(|c| c.1))
        .bind(limit + 1)
        .fetch_all(tx.connection())
        .await?;
        let mut entries = rows
            .iter()
            .map(|row| {
                Ok(FinanceAuditEntry {
                    audit_id: row.try_get("audit_id")?,
                    actor_user_id: row.try_get("actor_user_id")?,
                    action: row.try_get("action")?,
                    target: row.try_get("target")?,
                    detail: row.try_get("detail")?,
                    note_id: row.try_get("note_id")?,
                    created_at: row.try_get("created_at")?,
                })
            })
            .collect::<Result<Vec<FinanceAuditEntry>, WalletError>>()?;
        let more = entries.len() > limit as usize;
        entries.truncate(limit as usize);
        let next_cursor = if more {
            entries.last().map(|e| e.audit_id)
        } else {
            None
        };
        tx.commit().await?;
        Ok(FinanceAuditPage {
            entries,
            next_cursor,
        })
    }
}
