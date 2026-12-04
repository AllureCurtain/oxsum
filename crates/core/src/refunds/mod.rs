//! Corrections, partial refunds and disputes on payment orders (issue #608,
//! task T17).
//!
//! Three durable facts, deliberately separate like T15's paid/fulfilled split:
//!
//! - A **refund request** is the customer's ask for review — it can never
//!   grant itself money. `requested` is the only state a customer writes.
//! - A **resolution** is a staff decision under `RefundsWrite`: approve moves
//!   the refund to `provider_pending` — the durable reservation against the
//!   order's refundable bound, committed *before* any PSP call — and issues a
//!   credit note naming the order it corrects; decline lands `declined`.
//! - The **provider's answer** arrives through `merchant_event_inbox`'s
//!   `refund_succeeded`/`refund_failed`/`dispute` kinds: the signed event is
//!   source of actual Cash facts. Non-plan `refund_succeeded` retains complete
//!   Cash once, debiting only proven original Wallet funding and explicit
//!   Adjustments suspense for the remainder. Old terminal approval states stay
//!   unchanged and the separate immutable effect prevents another payout.
//!   Historical missing or wrong-source Cash needs explicit recovery; `refund_failed`
//!   releases the reservation. A PSP timeout leaves `provider_pending` for
//!   the `refund-retries` job to re-issue inside a bounded attempt budget.
//!
//! A **dispute** is not a refund: the `dispute` event kind opens a contested
//! record of its own (`opened → evidence_due → won | lost | closed`). Each
//! resolution commits authority, ledger/documents, terminal state and audit
//! together. Historical interrupted effects require source review. New non-plan
//! losses retain complete Cash credit against proven original Wallet funding or
//! explicit review suspense. Historical wrong-direction entries remain #842.
//!
//! The promo leg of a `bundle` order is never refundable cash: the bound is
//! `amount_minor` alone, and cancelling the promo lot is T18's seam — a
//! refund never converts grant into money.

mod dispute_resolution;
mod events;
mod queries;
mod requests;
mod resolution;

use crate::WalletError;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use sqlx::postgres::PgRow;
use time::OffsetDateTime;
use uuid::Uuid;

/// Provider attempts before automatic retries stop. The reservation remains
/// until a proven refusal releases it or confirmed cash consumes it.
pub const REFUND_MAX_ATTEMPTS: i32 = 5;
/// The retry backoff in seconds by attempt number (1-based, clamped at the
/// table's end): short enough for a transient PSP timeout, long enough that a
/// rail outage isn't hammered.
pub(super) const REFUND_RETRY_DELAYS_SECS: [i64; 5] = [60, 120, 300, 900, 3600];

pub(super) fn invalid(message: &str) -> WalletError {
    WalletError::InvalidInput(message.into())
}
pub(super) fn identifier(value: &str) -> bool {
    !value.is_empty() && value.len() <= 200 && !value.chars().any(char::is_control)
}

/// A refund's decision, as the resolve request spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RefundDecision {
    /// Approve the refund: reserve the bound and issue a credit note.
    Approve,
    /// Decline the refund: no money moves.
    Decline,
}

/// One refund, as the customer and the business surfaces read it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderRefund {
    /// Refund identifier.
    pub refund_id: Uuid,
    /// Payment order the refund corrects.
    pub order_id: Uuid,
    /// Customer organization that owns the order.
    pub organization_id: Uuid,
    /// The credit amount asked back, in ledger minor units.
    pub amount_minor: i64,
    /// The fiat figure the PSP is asked to return.
    pub display_amount_minor: i64,
    /// Currency of the display amount.
    pub display_currency: String,
    /// Customer's reason for the refund request.
    pub reason: String,
    /// `requested → provider_pending → succeeded | failed | released`; the
    /// request's other exit is `declined`.
    pub state: String,
    /// New Hyperswitch requests use their immutable local refund UUID in the body.
    /// Historical requests must only retrieve their already-known handle.
    #[serde(skip_serializing)]
    pub hyperswitch_body_id: bool,
    /// PSP-side refund reference, once the provider assigns one.
    pub provider_refund_id: Option<String>,
    /// Provider attempts made so far for a `provider_pending` refund.
    pub retry_count: i32,
    /// The business the refund's audit rows belong to — internal scoping,
    /// never serialized to the customer.
    #[serde(skip_serializing)]
    pub business_id: Uuid,
    /// The staff user who resolved it; `None` while requested.
    #[serde(skip_serializing)]
    pub resolved_by: Option<Uuid>,
    /// When the next provider attempt is due; `None` when not retrying.
    #[serde(with = "time::serde::rfc3339::option")]
    pub next_retry_at: Option<OffsetDateTime>,
    /// The credit note the approval issued, once it exists.
    pub note_id: Option<Uuid>,
    /// Verified actual non-plan Cash, independent of immutable approval state.
    pub cash_effect: Option<crate::NonplanRefundEffect>,
    /// When the request was recorded.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// When the refund last changed.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// One page of refunds.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderRefundPage {
    /// Refunds in this page.
    pub refunds: Vec<OrderRefund>,
    /// Cursor for the next page; `None` at the end.
    pub next_cursor: Option<Uuid>,
}

/// A contested charge as the dispute record tracks it — deliberately not a
/// refund: a dispute is a claim the provider arbitrates. A new `lost` outcome
/// retains the complete known cash loss against its source or review suspense.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderDispute {
    /// Dispute identifier.
    pub dispute_id: Uuid,
    /// Order whose charge is contested.
    pub order_id: Uuid,
    /// Customer organization that owns the order.
    pub organization_id: Uuid,
    /// PSP-side dispute reference.
    pub provider_dispute_id: String,
    /// Contested ledger credit minor units; non-plan fiat converts exactly.
    pub amount_minor: i64,
    /// Original collection fiat currency; `amount_minor` uses ledger credit units.
    pub currency: String,
    /// `opened → evidence_due → won | lost | closed`.
    pub state: String,
    /// Ledger entry retaining the lost chargeback cash; `None` before.
    pub recharge_entry_id: Option<Uuid>,
    /// Verified historical wrong-direction Cash compensation, separate from terminal state.
    pub cash_correction: Option<crate::NonplanChargebackCorrection>,
    /// When the dispute record opened.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// When the dispute last changed.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// One page of the business's disputes.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderDisputePage {
    /// Disputes in this page.
    pub disputes: Vec<OrderDispute>,
    /// Cursor for the next page; `None` at the end.
    pub next_cursor: Option<Uuid>,
}

/// One finance-resolution audit row: who decided, on what, under which
/// reason, naming the customer-visible note it produced.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinanceAudit {
    /// Audit row identifier.
    pub audit_id: Uuid,
    /// Staff user who made the decision.
    pub actor_user_id: Uuid,
    /// Dotted action name, such as `refund.approve`.
    pub action: String,
    /// Identifier of the affected resource, usually the refund or dispute.
    pub target: String,
    /// Action-specific detail, including the reason and amounts.
    pub detail: serde_json::Value,
    /// Credit note the action produced, when it produced one.
    pub note_id: Option<Uuid>,
    /// When the audit row was written.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// The credit-note projection T17 adds: an order-linked correction walks
/// `issued → applied` as its ledger entry lands, `reversed` when the refund
/// releases without applying.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderCreditNote {
    /// Credit note identifier.
    pub credit_note_id: Uuid,
    /// Customer organization the note corrects.
    pub organization_id: Uuid,
    /// Order the note corrects.
    pub order_id: Uuid,
    /// Refund whose approval issued the note.
    pub refund_id: Uuid,
    /// The take-back entry once `applied`; `None` while issued-unapplied.
    pub entry_id: Option<Uuid>,
    /// Credit amount being corrected, in ledger minor units.
    pub amount_minor: i64,
    /// Human-readable reason shown to the customer.
    pub reason: String,
    /// `issued`, `applied` or `reversed`.
    pub state: String,
    /// Verified actual non-plan Cash and any retained historical correction.
    pub cash_effect: Option<crate::NonplanRefundEffect>,
    /// When the note was issued.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// One page of the business's order-linked credit notes.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderCreditNotePage {
    /// Credit notes in this page.
    pub notes: Vec<OrderCreditNote>,
    /// Cursor for the next page; `None` at the end.
    pub next_cursor: Option<Uuid>,
}

// The select list joins the refund's credit note (at most one — a resolution
// issues exactly one) so every read carries `note_id` without a second query.
pub(crate) const REFUND_SELECT: &str = "SELECT r.refund_id,r.order_id,r.organization_id,r.business_id,\
     r.amount_minor,r.display_amount_minor,r.display_currency,r.reason,r.state,\
     r.provider_refund_id,r.provider_payment_id,r.retry_count,r.next_retry_at,r.hyperswitch_body_id,\
     r.requested_by,r.resolved_by,r.audit_ref,r.request_key,r.created_at,r.updated_at,\
     n.credit_note_id AS note_id,e.effect AS cash_effect \
     FROM oxsum.refunds r \
     LEFT JOIN oxsum.credit_notes n ON n.refund_id = r.refund_id \
     LEFT JOIN oxsum.nonplan_refund_effects e ON e.refund_id=r.refund_id";

pub(crate) fn refund_from_row(row: &PgRow) -> Result<OrderRefund, WalletError> {
    Ok(OrderRefund {
        refund_id: row.try_get("refund_id")?,
        order_id: row.try_get("order_id")?,
        organization_id: row.try_get("organization_id")?,
        amount_minor: row.try_get("amount_minor")?,
        display_amount_minor: row.try_get("display_amount_minor")?,
        display_currency: row.try_get("display_currency")?,
        reason: row.try_get("reason")?,
        state: row.try_get("state")?,
        provider_refund_id: row.try_get("provider_refund_id")?,
        hyperswitch_body_id: row.try_get("hyperswitch_body_id")?,
        retry_count: row.try_get("retry_count")?,
        business_id: row.try_get("business_id")?,
        resolved_by: row.try_get("resolved_by")?,
        next_retry_at: row.try_get("next_retry_at")?,
        note_id: row.try_get("note_id")?,
        cash_effect: row
            .try_get::<Option<serde_json::Value>, _>("cash_effect")?
            .map(serde_json::from_value)
            .transpose()
            .map_err(crate::error::invalid)?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// The order columns a refund decision reads: the frozen terms, the
/// lifecycle, the business it audits under, and the merchant coordinates the
/// PSP call needs.
pub(super) struct RefundOrder {
    pub(super) business_id: Uuid,
    pub(super) organization_id: Uuid,
    pub(super) amount_minor: i64,
    pub(super) display_amount_minor: i64,
    pub(super) display_currency: String,
    pub(super) provider_payment_id: Option<String>,
    pub(super) status: String,
    pub(super) purpose: String,
    pub(super) provider_refund_route: bool,
}

pub(super) fn refund_order(row: &PgRow) -> Result<RefundOrder, WalletError> {
    Ok(RefundOrder {
        business_id: row.try_get("business_id")?,
        organization_id: row.try_get("organization_id")?,
        amount_minor: row.try_get("amount_minor")?,
        display_amount_minor: row.try_get("display_amount_minor")?,
        display_currency: row.try_get("display_currency")?,
        provider_payment_id: row.try_get("provider_payment_id")?,
        status: row.try_get("status")?,
        purpose: row.try_get("purpose")?,
        provider_refund_route: row.try_get("provider_refund_route")?,
    })
}

pub(super) const REFUND_ORDER_COLS: &str = "business_id,organization_id,amount_minor,\
     display_amount_minor,display_currency,provider_payment_id,status,purpose,\
     (source='provider' AND merchant_id IS NOT NULL AND merchant_version_id IS NOT NULL \
      AND provider_payment_id IS NOT NULL) AS provider_refund_route";

pub(super) async fn refund_order_in(
    tx: &mut crate::FinancialOp,
    order_id: Uuid,
) -> Result<Option<RefundOrder>, WalletError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {REFUND_ORDER_COLS} FROM oxsum.payment_orders WHERE order_id=$1 FOR UPDATE"
    )))
    .bind(order_id)
    .fetch_optional(tx.connection())
    .await?;
    row.as_ref().map(refund_order).transpose()
}

pub(super) async fn refund_in(
    tx: &mut crate::FinancialOp,
    refund_id: Uuid,
) -> Result<Option<OrderRefund>, WalletError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{REFUND_SELECT} WHERE r.refund_id=$1 FOR UPDATE OF r"
    )))
    .bind(refund_id)
    .fetch_optional(tx.connection())
    .await?;
    row.as_ref().map(refund_from_row).transpose()
}

/// What one order has already refunded or reserved: succeeded refunds plus
/// the requested/provider_pending reservations still holding a bound.
/// A retained actual cash effect still consumes its bound when a declined,
/// failed or released approval state remains unchanged.
pub(super) async fn committed_minor_in(
    tx: &mut crate::FinancialOp,
    order_id: Uuid,
) -> Result<i64, WalletError> {
    let committed: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount_minor),0)::bigint FROM oxsum.refunds \
         WHERE order_id=$1 AND (state IN ('requested','provider_pending','succeeded') OR EXISTS(SELECT 1 FROM oxsum.plan_refund_effects e WHERE e.refund_id=refunds.refund_id) OR EXISTS(SELECT 1 FROM oxsum.nonplan_refund_effects e WHERE e.refund_id=refunds.refund_id) OR EXISTS(SELECT 1 FROM oxsum.statement_payment_effects e WHERE e.kind='refund' AND e.source_ref=refunds.refund_id))",
    )
    .bind(order_id)
    .fetch_one(tx.connection())
    .await?;
    Ok(committed)
}

/// The display figure already committed by live refunds on the order — the
/// fiat counterpart of [`committed_minor_in`].
pub(super) async fn committed_display_minor_in(
    tx: &mut crate::FinancialOp,
    order_id: Uuid,
) -> Result<i64, WalletError> {
    let committed: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(display_amount_minor),0)::bigint FROM oxsum.refunds \
         WHERE order_id=$1 AND (state IN ('requested','provider_pending','succeeded') OR EXISTS(SELECT 1 FROM oxsum.plan_refund_effects e WHERE e.refund_id=refunds.refund_id) OR EXISTS(SELECT 1 FROM oxsum.nonplan_refund_effects e WHERE e.refund_id=refunds.refund_id) OR EXISTS(SELECT 1 FROM oxsum.statement_payment_effects e WHERE e.kind='refund' AND e.source_ref=refunds.refund_id))",
    )
    .bind(order_id)
    .fetch_one(tx.connection())
    .await?;
    Ok(committed)
}

/// The credit-minor a refund of `credit_minor` carries back in display terms:
/// proportional at the order's frozen rate, except the refund that completes
/// the order's refundable total takes the display leftover so the last
/// partial refund never strands a rounding cent.
pub(super) fn display_refund_minor(
    order: &RefundOrder,
    credit_minor: i64,
    committed_credit: i64,
    committed_display: i64,
) -> i64 {
    if committed_credit + credit_minor == order.amount_minor {
        (order.display_amount_minor - committed_display).max(0)
    } else {
        // Integer division toward zero: a partial refund may under-claim its
        // share by a fraction of a cent, which the final refund picks up.
        order
            .display_amount_minor
            .saturating_mul(credit_minor)
            .checked_div(order.amount_minor)
            .unwrap_or(0)
    }
}

/// What a refund-request create carries: the credit amount asked back (the
/// full refundable remainder when `None`) and the customer's reason, anchored
/// by `request_key` — the idempotency key the replay returns the standing
/// refund under.
#[derive(Debug, Clone)]
pub struct NewRefundRequest {
    /// Credit amount to refund in minor units; `None` refunds the full
    /// refundable remainder.
    pub amount_minor: Option<i64>,
    /// Customer's reason, up to 500 bytes.
    pub reason: String,
    /// Idempotency key scoped to the organization.
    pub request_key: String,
    /// The session user asking — audit, never authorization: the row records
    /// who asked; only staff resolves.
    pub requested_by: Option<Uuid>,
}

/// One immutable `finance_audit` row as the audit page answers it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinanceAuditEntry {
    /// Audit row identifier.
    pub audit_id: Uuid,
    /// Staff user who made the decision.
    pub actor_user_id: Uuid,
    /// Dotted action name, such as `refund.approve`.
    pub action: String,
    /// Identifier of the affected resource.
    pub target: String,
    /// Action-specific detail, including the reason and amounts.
    pub detail: serde_json::Value,
    /// Credit note the action produced, when it produced one.
    pub note_id: Option<Uuid>,
    /// When the audit row was written.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// One page of the business's finance audit.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinanceAuditPage {
    /// Audit rows in this page, newest first.
    pub entries: Vec<FinanceAuditEntry>,
    /// The last row's audit id; the next call resolves it back to the
    /// `(created_at, audit_id)` keyset against the same business.
    pub next_cursor: Option<Uuid>,
}

pub(super) fn dispute_from_row(row: &PgRow) -> Result<OrderDispute, WalletError> {
    Ok(OrderDispute {
        dispute_id: row.try_get("dispute_id")?,
        order_id: row.try_get("order_id")?,
        organization_id: row.try_get("organization_id")?,
        provider_dispute_id: row.try_get("provider_dispute_id")?,
        amount_minor: row.try_get("amount_minor")?,
        currency: row.try_get("currency")?,
        state: row.try_get("state")?,
        recharge_entry_id: row.try_get("recharge_entry_id")?,
        cash_correction: row
            .try_get::<Option<serde_json::Value>, _>("cash_correction")?
            .map(serde_json::from_value)
            .transpose()
            .map_err(crate::error::invalid)?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// What [`Db::refund_retry_target`] returns — the reservation plus the
/// merchant coordinates its PSP call needs.
pub struct RefundRetryTarget {
    /// The refund reservation to re-issue.
    pub refund: OrderRefund,
    /// Merchant account whose credentials sign the call.
    pub merchant_id: Uuid,
    /// Merchant configuration version to sign with.
    pub merchant_version_id: Uuid,
    /// PSP payment the refund points at.
    pub provider_payment_id: Option<String>,
}

/// A dispute outcome as the staff resolution or the provider event spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DisputeResolution {
    /// Evidence was requested — the dispute is being contested.
    EvidenceDue,
    /// The charge stands — the platform won; no money moves.
    Won,
    /// The chargeback stands — the platform lost; the drawn receivable
    /// re-charges through the dispute's own ledger entry.
    Lost,
    /// Withdrawn or settled without arbitration.
    Closed,
}
impl DisputeResolution {
    fn as_str(self) -> &'static str {
        match self {
            Self::EvidenceDue => "evidence_due",
            Self::Won => "won",
            Self::Lost => "lost",
            Self::Closed => "closed",
        }
    }
}
