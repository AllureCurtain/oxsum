//! Financial facts, cost coverage and reconciliation (issue #613, task T22).
//!
//! Financial facts separate service, recognition, billing and cash. A customer asks
//! "what did my turns cost" (`usage`); finance asks "what would those turns
//! have cost at catalog rate" (`rated`, so a discount's size is visible); the
//! plan asks "what did the subscription cover" (`entitlement`); the rail asks
//! "what cash arrived" (`funding`); the ledger asks "what did the business
//! earn" (`earned`); the receivable asks "what was collected" (`collected`)
//! and "what is still owed" (`receivable`); the refund log asks "what went
//! back" (`refund`). This module is the read model that answers them from
//! the same source rows, so the customer's filtered view
//! (`GET /api/v1/org/usage-report`) and the staff's
//! (`GET /api/v1/business/financial-facts`) are one projection, never two
//! totals that could disagree.
//!
//! The amounts are *separate* by design: `usage` and `funding` will not equal
//! each other inside a period — a customer spends from a topped-up wallet, so
//! the period's charges and the period's cash are different facts. What must
//! hold for a single source is `billed - collected = receivable`. Different
//! report clocks do not imply equality between differently filtered cohorts.
//! Usage, quota coverage and provider costs retain their separate operational
//! reports; financial reconciliation explicitly excludes them from actual totals.
//!
//! Reconciliation independently reconstructs official ledger entries on one
//! repeatable-read transaction and compares original accounting sources. Every
//! attempt retains immutable evidence and explicit coverage; unsupported fields
//! are excluded rather than copied into `actual_totals`. Runtime implementation
//! lives in `financial_reconciliation`; reads and explicit exception resolutions
//! remain here. A repair is audited and never silently performed by a scan.

use std::str::FromStr;

use serde::{Deserialize, Serialize};
use sqlx::Row;
use sqlx::postgres::PgRow;
use time::Date;
use uuid::Uuid;

mod queries;
mod reconciliation;

use crate::error::WalletError;
use crate::usage::UsageRecord;
pub(crate) use reconciliation::run_from_row;
pub use reconciliation::{
    ReconciliationException, ReconciliationRepair, ReconciliationReport, ReconciliationRun,
};

// ---------------------------------------------------------------------------
// Financial categories
// ---------------------------------------------------------------------------

/// The figures a period's books answer, all integer minor units. The
/// serde names are the contract's camelCase (`usageMinor`, `ratedMinor`, …).
///
/// Every figure is a *sum over a filtered set of source rows*, never a
/// snapshot a writer could have updated independently — the read model
/// derives, it does not store, so a repair that corrects a source row moves
/// the next read's figure automatically.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinancialFacts {
    /// Σ `usage_records.charged_minor` over settled turns: what the customer
    /// was billed for usage in the period.
    pub usage_minor: i64,
    /// Purchased wallet corrections posted in the UTC period, independent of
    /// model/channel/time basis. Separate from gross usage, cash and plan fees.
    pub request_credits_minor: i64,
    /// The same turns re-priced at their recorded `price_version`'s catalog
    /// rate — before any discount — so `rated − usage` is the discount the
    /// period's sale terms granted. A row whose price version no longer
    /// resolves contributes its `charged_minor` (a deleted price cannot
    /// re-rate, so the honest figure is what was charged).
    pub rated_minor: i64,
    /// What the plan covered: Σ `subscription_draws.settled_minor` plus the
    /// `plan_periods.consumed_minor` the period's quota absorbed. The part of
    /// `usage` the customer did not pay out of wallet.
    pub entitlement_minor: i64,
    /// Cash in: Σ `payment_orders.amount_minor` over `paid`/`fulfilled`
    /// orders, plus credited `deposits.amount_minor` — every rail that funds
    /// a wallet or a receivable.
    pub funding_minor: i64,
    /// Net recognized plan fees: legacy closing totals plus immutable v2
    /// recognition/correction effects, never the prepaid invoice total.
    pub earned_minor: i64,
    /// Net billed plan fees, separate from recognition timing.
    pub billed_minor: i64,
    /// Net v2 deferred fee movement under the selected source clock.
    pub deferred_minor: i64,
    /// Noncash discounts/promotions; confirmed cash refunds are separate.
    pub discount_minor: i64,
    /// What was collected: Σ `invoice_journals.settled_minor` over the same
    /// journals — the part of `billed` already paid.
    pub collected_minor: i64,
    /// Cash returned once, from exact allocations or proven historical entries.
    /// A matching journal discount is not a second cash return.
    pub refund_minor: i64,
    /// Still owed: Σ `(total_minor − paid_minor)` over `issued`/`past_due`
    /// plan statements plus `(total_minor − settled_minor)` over `posted`
    /// invoice journals with no live statement — the open receivable.
    pub receivable_minor: i64,
}

/// Which clock a facts read periodizes under — the contract's `timeBasis`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TimeBasis {
    /// `usage_records.settled_at` — when the charge booked.
    #[default]
    Booking,
    /// The settlement entry's `booking_date` — the service day.
    Service,
    /// `payment_orders.paid_at` (and the money tables' own paid stamps).
    Payment,
}

impl TimeBasis {
    /// Parse the contract spelling.
    ///
    /// # Errors
    /// [`WalletError::InvalidInput`] on an unknown basis.
    pub fn parse(value: &str) -> Result<Self, WalletError> {
        value.parse()
    }
}

impl FromStr for TimeBasis {
    type Err = WalletError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "booking" => Ok(Self::Booking),
            "service" => Ok(Self::Service),
            "payment" => Ok(Self::Payment),
            other => Err(WalletError::InvalidInput(format!(
                "timeBasis must be booking|service|payment, not {other:?}"
            ))),
        }
    }
}

/// The filter a facts read takes. `organization_id` scopes the business read
/// to one customer; the customer read always carries its own. `model`/`channel`
/// narrow the usage-derived categories — the money categories ignore them,
/// since a payment has no model.
#[derive(Debug, Default, Clone)]
pub struct FactFilter {
    /// The customer organization to scope to — `None` on the business read
    /// spans every customer.
    pub organization_id: Option<Uuid>,
    /// Narrow the usage-derived categories to one model.
    pub model: Option<String>,
    /// Narrow the usage-derived categories to one channel.
    pub channel: Option<String>,
    /// Period start, inclusive — under `time_basis`'s column.
    pub from: Option<Date>,
    /// Period end, inclusive — under `time_basis`'s column.
    pub to: Option<Date>,
    /// Which clock the period counts under.
    pub time_basis: TimeBasis,
}

// ---------------------------------------------------------------------------
// Cost coverage
// ---------------------------------------------------------------------------

/// One `cost_basis` bucket in the coverage report: how many settled turns and
/// how much upstream cost the bucket carries. The counts never blur "cost not
/// tracked" from "cost was zero" — `missing`/NULL basis rows count their
/// turns but contribute no cost figure, while a `real_attempt` row with
/// `upstream_cost_minor = 0` is a failed-but-billed attempt: the platform's
/// real zero, kept distinct from an untracked one.
#[derive(Debug, Default, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CostBasisCount {
    /// Settled turns in the bucket.
    pub turns: i64,
    /// Σ `upstream_cost_minor` over the bucket — the NULLs ignored as
    /// untracked, so a `missing` bucket's `turns` with no `costMinor` is the
    /// coverage gap, not a free lunch.
    pub cost_minor: i64,
    /// Turns whose cost is untracked (`upstream_cost_minor IS NULL`).
    pub untracked_turns: i64,
}

/// The failed-attempt count the coverage report separates: turns that
/// settled `errored` or `refused` — a refused turn paid nothing but still
/// names the attempt, an errored one may have burned an upstream call.
#[derive(Debug, Default, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedAttempts {
    /// `errored` turns — upstream error, unreachable, swept.
    pub errored: i64,
    /// `refused` turns — admission refused before a hold.
    pub refused: i64,
}

/// One provider/day grain of the coverage report — the
/// `(service_date, channel, model)` triple the upstream-bill reconciliation
/// reads. `service_date` is `settled_at::date`, the day the provider's own
/// cost roll-up reports under.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CostCoverageDay {
    /// The UTC day the turns settled.
    pub service_date: Date,
    /// The channel the turns ran on.
    pub channel: String,
    /// The model billed.
    pub model: String,
    /// Settled turns on the grain.
    pub turns: i64,
    /// Σ `upstream_cost_minor` on the grain.
    pub cost_minor: i64,
    /// Cache-reuse turns (`upstream_attempts = 0` — no upstream call ran).
    pub cache_reuse_turns: i64,
    /// Turns whose cost is untracked.
    pub untracked_turns: i64,
}

/// The cost-coverage report: the `cost_basis` breakdown at summary grain and
/// the provider/day detail the upstream-bill reconciliation reads.
#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CostCoverage {
    /// Turns whose cost a real upstream attempt reported.
    pub real_attempt: CostBasisCount,
    /// Cache-reuse turns — no upstream call ran, cost already paid by the
    /// turn that produced the answer.
    pub cache_reuse: CostBasisCount,
    /// Locally-estimated cost (degraded policy, client-cancel estimate).
    pub estimate: CostBasisCount,
    /// Untracked cost: no `upstream` block, a swept turn, pre-column history.
    /// The coverage gap — `turns` names how much usage cannot be reconciled
    /// to a provider bill.
    pub missing: CostBasisCount,
    /// Turns reconciled against the provider's own bill (reserved).
    pub provider_reconciled: CostBasisCount,
    /// Failed attempts — errored and refused turns, separated so a
    /// failed-but-billed upstream charge (an `errored` turn's real cost) is
    /// never mistaken for a clean zero.
    pub failed_attempts: FailedAttempts,
    /// The provider/day detail.
    pub by_provider_day: Vec<CostCoverageDay>,
}

// ---------------------------------------------------------------------------
// Query plumbing
// ---------------------------------------------------------------------------

/// One bound parameter, in placeholder order. sqlx binds positionally, so the
/// WHERE builder appends `$N` and pushes the matching value here in lockstep.
pub(super) enum Bind<'a> {
    Text(&'a str),
    Date(Date),
    Uuid(Uuid),
    Tenants(&'a [String]),
}

/// Placeholder counter: each `clause` rewrites its `?` to `$N` and bumps the
/// counter, so a WHERE built left-to-right binds in the order `bind_all`
/// replays.
pub(super) struct Where {
    next: usize,
}

impl Where {
    pub(super) fn new() -> Self {
        Self { next: 1 }
    }
    pub(super) fn clause(&mut self, template: &str) -> String {
        let clause = template.replace('?', &format!("${}", self.next));
        self.next += 1;
        clause
    }
}

/// A usage row re-priced to catalog rate: the token dims and the
/// `(channel, model, price_version)` that priced it.
pub(super) struct RatedRow {
    pub(super) channel: String,
    pub(super) model: String,
    pub(super) price_version: i64,
    pub(super) charged_minor: i64,
    pub(super) usage: UsageRecord,
}

pub(super) fn rated_row(row: &PgRow) -> Result<RatedRow, WalletError> {
    Ok(RatedRow {
        channel: row.try_get("channel")?,
        model: row.try_get("model")?,
        price_version: row.try_get("price_version")?,
        charged_minor: row.try_get("charged_minor")?,
        usage: UsageRecord {
            input_tokens: row.try_get("input_tokens")?,
            output_tokens: row.try_get("output_tokens")?,
            cached_tokens: row.try_get("cached_tokens")?,
            cache_write_5m_tokens: row.try_get("cache_write_5m_tokens")?,
            cache_write_1h_tokens: row.try_get("cache_write_1h_tokens")?,
            reasoning_tokens: row.try_get("reasoning_tokens")?,
            tool_calls: row.try_get("tool_calls")?,
            image_input_tokens: row.try_get("image_input_tokens")?,
            audio_input_tokens: row.try_get("audio_input_tokens")?,
            video_input_tokens: row.try_get("video_input_tokens")?,
            image_output_tokens: row.try_get("image_output_tokens")?,
            audio_output_tokens: row.try_get("audio_output_tokens")?,
            service_tier: row.try_get("service_tier")?,
            event_type: row.try_get("event_type")?,
            end_user: None,
            tags: Default::default(),
            usage_details: None,
        },
    })
}

/// The usage SELECT column list shared by the booking and service reads.
pub(super) const RATED_COLS: &str = "u.channel, u.model, u.price_version, u.charged_minor, \
     u.input_tokens, u.output_tokens, u.cached_tokens, u.cache_write_5m_tokens, \
     u.cache_write_1h_tokens, u.reasoning_tokens, u.tool_calls, u.image_input_tokens, \
     u.audio_input_tokens, u.video_input_tokens, u.image_output_tokens, \
     u.audio_output_tokens, u.service_tier, u.event_type";

// The binds a built WHERE produced, replayed onto the query in order.
pub(super) fn bind_all<'q>(
    mut query: sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>,
    binds: &[Bind<'q>],
) -> sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments> {
    for bind in binds {
        query = match bind {
            Bind::Text(value) => query.bind(*value),
            Bind::Date(value) => query.bind(*value),
            Bind::Uuid(value) => query.bind(*value),
            Bind::Tenants(value) => query.bind(*value),
        };
    }
    query
}

// The same replay onto a scalar query — `QueryScalar` is its own type, so the
// one-bind-at-a-time replay is spelled separately.
pub(super) fn bind_scalar<'q>(
    mut query: sqlx::query::QueryScalar<'q, sqlx::Postgres, i64, sqlx::postgres::PgArguments>,
    binds: &[Bind<'q>],
) -> sqlx::query::QueryScalar<'q, sqlx::Postgres, i64, sqlx::postgres::PgArguments> {
    for bind in binds {
        query = match bind {
            Bind::Text(value) => query.bind(*value),
            Bind::Date(value) => query.bind(*value),
            Bind::Uuid(value) => query.bind(*value),
            Bind::Tenants(value) => query.bind(*value),
        };
    }
    query
}
