//! Sold plans and the customer plan lifecycle (issue #610, T19).
//!
//! The quota engine stays [`crate::subscriptions`]: a plan-bound entitlement
//! still counts its draws on `org_subscriptions.consumed_minor` and still
//! records them on `subscription_draws`, so `admit_subscription_draw` /
//! `settle_subscription_draw_in` / the v9 settlement description are unchanged.
//! What this module adds is the *sold* layer D06 requires on top:
//!
//! - [`SoldPlan`] is a versioned catalogue row — the terms a customer bought,
//!   immutable once published. A binding references one version; a later
//!   catalogue edit mints a new version and never rewrites a sold form.
//! - [`CustomerPlan`] is one customer's link to a version — at most one live
//!   row per organization — with the D06 state machine
//!   (`pending_payment → active → renewal_pending/past_due → active|expired`,
//!   `cancelled` the explicit exit) and the two boundary modifiers
//!   (`cancel_at_period_end`, `scheduled_change`) as explicit columns.
//! - [`PlanPeriod`] is the per-period authorization: a period exists only once
//!   its authorization does — a `payment_orders` row that fulfilled for a paid
//!   period, or a `complimentary` grant for a free plan. A timer can never
//!   open an unpaid period: the rollover path inserts the next row only when
//!   its authorization already exists.
//!
//! The boundary policy is versioned on the sold plan: `calendar_month`
//! preserves the legacy UTC-month semantics `subscription_periods` already
//! records, `anniversary` rolls on the activation date's monthly anniversary —
//! a distinct behavior, never a silent reinterpretation of the old one.

use time::OffsetDateTime;
use uuid::Uuid;

mod catalog;
mod helpers;
mod lifecycle;

use crate::error::WalletError;
pub(crate) use helpers::plan_bound_subscription;

pub(super) fn invalid(message: &str) -> WalletError {
    WalletError::InvalidInput(message.into())
}

/// How a sold plan's periods bound: the legacy UTC-month calendar boundary, or
/// the activation date's monthly anniversary. The wire spelling is camelCase
/// like every API enum; `as_str`/`parse` hold the snake_case the database
/// stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PeriodKind {
    /// The legacy policy: periods close at the next UTC month boundary,
    /// matching `subscription_periods`' existing semantics.
    CalendarMonth,
    /// The versioned policy: periods roll on the activation date's monthly
    /// anniversary, clamped to the month's last day for short months (a
    /// January 31 activation renews on February 28, then back to March 31 —
    /// the anchor is the activation's day-of-month, only clamped into months
    /// too short to hold it, never permanently drifted by a clamp).
    Anniversary,
}

impl PeriodKind {
    /// The spelling `sold_plans.period_kind` stores.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CalendarMonth => "calendar_month",
            Self::Anniversary => "anniversary",
        }
    }

    /// Reads a stored kind back; an unknown one refuses rather than guesses.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "calendar_month" => Some(Self::CalendarMonth),
            "anniversary" => Some(Self::Anniversary),
            _ => None,
        }
    }
}

/// The next period's close under `kind`, given the period that just ended.
///
/// `calendar_month` returns the first of the UTC month following `start`'s —
/// the same boundary `subscriptions::period_window(Monthly, _)` computes, so a
/// plan-bound subscription under the legacy policy closes on exactly the rows
/// the quota machinery would have written.
///
/// `anniversary` rolls on `anchor`'s day-of-month each month, clamped to the
/// target month's last day — the leap-month clamp. The anchor is the
/// activation date, carried unchanged through every roll so a clamped month
/// does not drift the anniversary back.
#[must_use]
pub fn period_end_for(
    kind: PeriodKind,
    anchor: time::Date,
    start: OffsetDateTime,
) -> OffsetDateTime {
    match kind {
        PeriodKind::CalendarMonth => {
            let date = start.date();
            let (year, month) = if date.month() == time::Month::December {
                (date.year() + 1, time::Month::January)
            } else {
                (date.year(), date.month().next())
            };
            // Day 1 always exists.
            let first = time::Date::from_calendar_date(year, month, 1)
                .unwrap_or_else(|_| unreachable!("the first of a month exists"));
            first.midnight().assume_utc()
        }
        PeriodKind::Anniversary => {
            let date = start.date();
            let (year, month) = if date.month() == time::Month::December {
                (date.year() + 1, time::Month::January)
            } else {
                (date.year(), date.month().next())
            };
            let day = anchor.day().min(days_in_month(year, month));
            let close = time::Date::from_calendar_date(year, month, day)
                .unwrap_or_else(|_| unreachable!("a clamped day exists"));
            close.midnight().assume_utc()
        }
    }
}

/// How many days `month` of `year` carries — the leap-month clamp's bound.
fn days_in_month(year: i32, month: time::Month) -> u8 {
    use time::Month::*;
    match month {
        January | March | May | July | August | October | December => 31,
        April | June | September | November => 30,
        February => {
            if time::util::is_leap_year(year) {
                29
            } else {
                28
            }
        }
    }
}

/// One version of a plan the business sells — the immutable terms a binding
/// references.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoldPlan {
    /// Pinned accounting policy: 1 closes revenue; 2 recognizes service days.
    pub accounting_policy_version: i16,
    /// The version row's own id — what a binding names.
    pub plan_version_id: Uuid,
    /// The plan's stable identity across versions.
    pub plan_id: Uuid,
    /// Business that owns the catalogue entry.
    pub business_id: Uuid,
    /// Monotonically increasing version number within `plan_id`.
    pub version: i32,
    /// Display name of the plan version.
    pub name: String,
    /// The catalogue price in ledger minor units; 0 is a free plan.
    pub price_minor: i64,
    /// The display currency the price is quoted in.
    pub currency: String,
    /// Quota per period in credit minor units; `None` is unmetered.
    pub quota_minor: Option<i64>,
    /// The boundary policy the version sells under.
    pub period_kind: PeriodKind,
    /// Whether an exhausted period may overflow into the wallet — opt-in.
    pub overage_enabled: bool,
    /// Catalogue display order, lowest first.
    pub sort_order: i32,
    /// Set once the version may be sold; `None` is a draft.
    #[serde(with = "time::serde::rfc3339::option")]
    pub published_at: Option<OffsetDateTime>,
    /// Set when the version stops accepting new binds.
    #[serde(with = "time::serde::rfc3339::option")]
    pub retired_at: Option<OffsetDateTime>,
    /// When the version row was created.
    pub created_at: OffsetDateTime,
}

/// What a create or publish-version call carries.
#[derive(Debug, Clone)]
pub struct NewSoldPlan {
    /// The plan's identity; `None` mints a new one (version 1).
    pub plan_id: Option<Uuid>,
    /// Display name for the new version.
    pub name: String,
    /// Price in ledger minor units; 0 makes the plan free.
    pub price_minor: i64,
    /// Three-letter uppercase ISO 4217 code the price is quoted in.
    pub currency: String,
    /// Quota per period in credit minor units; `None` is unmetered.
    pub quota_minor: Option<i64>,
    /// Boundary policy the version sells under.
    pub period_kind: PeriodKind,
    /// Whether an exhausted period may overflow into the wallet.
    pub overage_enabled: bool,
    /// Catalogue display order, lowest first.
    pub sort_order: i32,
}

/// The customer plan's lifecycle state — D06's machine. The wire spelling is
/// camelCase; `as_str`/`parse` hold the snake_case the database stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CustomerPlanState {
    /// Bound, awaiting the first period's authorization.
    PendingPayment,
    /// An authorized period is running.
    Active,
    /// The boundary passed; the booked change awaits its authorization.
    RenewalPending,
    /// A renewal is unpaid past the boundary — the ended period's remainder
    /// still serves, no fresh quota.
    PastDue,
    /// The past-due grace closed.
    Expired,
    /// The explicit exit — a boundary cancel or an immediate one.
    Cancelled,
}

impl CustomerPlanState {
    /// The spelling `customer_plans.state` stores.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::PendingPayment => "pending_payment",
            Self::Active => "active",
            Self::RenewalPending => "renewal_pending",
            Self::PastDue => "past_due",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
        }
    }
    /// Reads a stored state back; an unknown one refuses rather than guesses.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "pending_payment" => Some(Self::PendingPayment),
            "active" => Some(Self::Active),
            "renewal_pending" => Some(Self::RenewalPending),
            "past_due" => Some(Self::PastDue),
            "expired" => Some(Self::Expired),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

/// What authorized a plan period — the wire is camelCase, the row snake_case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PlanAuthorizationKind {
    /// A `payment_orders` row funded it.
    PaymentOrder,
    /// A free plan's explicit grant.
    Complimentary,
}
impl PlanAuthorizationKind {
    /// Reads a stored authorization kind back; an unknown one refuses rather
    /// than guesses.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "payment_order" => Some(Self::PaymentOrder),
            "complimentary" => Some(Self::Complimentary),
            _ => None,
        }
    }
}

/// A plan period's own lifecycle — camelCase on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PlanPeriodState {
    /// The period is running and may serve draws.
    Active,
    /// The period ended normally at its boundary.
    Closed,
    /// The period ended without a renewal authorization.
    Expired,
}
impl PlanPeriodState {
    /// Reads a stored period state back; an unknown one refuses rather than
    /// guesses.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "active" => Some(Self::Active),
            "closed" => Some(Self::Closed),
            "expired" => Some(Self::Expired),
            _ => None,
        }
    }
}

/// One customer's link to a sold plan version — the lifecycle the entitlement
/// surface reads.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomerPlan {
    /// Local customer plan identifier.
    pub customer_plan_id: Uuid,
    /// Customer organization the plan belongs to.
    pub organization_id: Uuid,
    /// The exact sold version the customer bought.
    pub plan_version_id: Uuid,
    /// The quota engine row this entitlement runs on; `None` until the first
    /// period activates.
    pub subscription_id: Option<Uuid>,
    /// `pendingPayment`, `active`, `renewalPending`, `pastDue`, `expired`
    /// or `cancelled` — D06's machine.
    pub state: CustomerPlanState,
    /// When the first period was authorized; `None` while pending payment.
    #[serde(with = "time::serde::rfc3339::option")]
    pub activated_at: Option<OffsetDateTime>,
    /// Serves through the paid period but blocks renewal when set.
    pub cancel_at_period_end: bool,
    /// A booked swap effective at the next boundary; `None` when unscheduled.
    pub scheduled_change: Option<Uuid>,
    /// When the customer plan row was created.
    pub created_at: OffsetDateTime,
    /// When the customer plan row last changed.
    pub updated_at: OffsetDateTime,
}

/// One authorized period — the row a timer alone can never write.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanPeriod {
    /// Immutable period accounting policy; historical periods retain 1.
    pub accounting_policy_version: i16,
    /// Local period identifier.
    pub plan_period_id: Uuid,
    /// Customer plan this period belongs to.
    pub customer_plan_id: Uuid,
    /// Zero-based period number within the customer plan.
    pub period_index: i32,
    /// Inclusive start of the period.
    #[serde(with = "time::serde::rfc3339")]
    pub period_start: OffsetDateTime,
    /// Exclusive end of the period.
    #[serde(with = "time::serde::rfc3339")]
    pub period_end: OffsetDateTime,
    /// Quota granted for the period in credit minor units; `None` is unmetered.
    pub quota_minor: Option<i64>,
    /// Quota reserved or consumed in this exact window, net of released
    /// reservations, in credit minor units. Closed windows retain their counter.
    pub consumed_minor: i64,
    /// `paymentOrder` or `complimentary` — what authorized the period.
    pub authorization_kind: PlanAuthorizationKind,
    /// The authorizing fact: the order id or the grant's key.
    pub authorization_ref: Uuid,
    /// `active`, `closed` or `expired`.
    pub state: PlanPeriodState,
    /// When the period row was created.
    pub created_at: OffsetDateTime,
}

/// The renewal authorization a `plan_periods` row needs: a paid order for a
/// priced plan, an explicit grant for a free one.
#[derive(Debug, Clone, Copy)]
pub enum PeriodAuthorization {
    /// A `payment_orders` row that funded the period — the order's id.
    PaymentOrder(Uuid),
    /// A free plan's complimentary grant — the grant's durable key.
    Complimentary(Uuid),
}

impl PeriodAuthorization {
    fn kind(&self) -> &'static str {
        match self {
            Self::PaymentOrder(_) => "payment_order",
            Self::Complimentary(_) => "complimentary",
        }
    }
    fn reference(&self) -> Uuid {
        match *self {
            Self::PaymentOrder(id) | Self::Complimentary(id) => id,
        }
    }
}
