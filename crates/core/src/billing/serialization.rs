//! Serialization for billing.
use super::evidence;
use super::rules::RuleMatch;
use super::settlement::{DESCRIPTION_VERSION, Settlement, SettlementKind};
use super::usage::{BillLine, MeteredUsage, SettlementV9};
use crate::error::WalletError;
use crate::usage::UsageRecord;
use serde::Serialize;

impl Settlement<'_> {
    /// The compact JSON the settlement entry's description carries: a
    /// self-contained billing credential — every input the charge recomputes
    /// from is inside the content hash (docs/decisions.md, T1-2).
    ///
    /// # Errors
    ///
    /// Refuses a description that cannot be serialised, which cannot happen for these fields; the
    /// `Result` keeps the caller honest rather than unwrapping a formality.
    pub fn description(&self) -> Result<String, WalletError> {
        serde_json::to_string(&SettlementV9 {
            v: DESCRIPTION_VERSION,
            request: self.request,
            channel: self.channel,
            model: self.model,
            // `requestedModel` is written only when the ask and the answer
            // differ — a clean serve's record names just `servedModel`, so the
            // second name costs its bytes only on the failover that produced
            // it and the description stays inside the ledger's cap.
            requested_model: (self.requested_model != self.served_model)
                .then_some(self.requested_model),
            served_model: self.served_model,
            upstream_model: self.upstream_model,
            price_version: self.price_version,
            kind: self.kind,
            usage: MeteredUsage::from(self.usage),
            lines: self.lines,
            matched_rule: self.matched_rule,
            discount_percent: self.discount_percent,
            upstream_attempts: self.upstream_attempts,
            charged: self.charged,
            freeze: self.freeze,
            mandate: self.mandate.clone(),
            subscription: self.subscription.clone(),
            cache: self.cache.clone(),
            guardrail: self.guardrail.clone(),
            reason: evidence::ReasonFields::of(self.reason),
            experiment: self.experiment.clone(),
            sale: self.sale.clone(),
        })
        .map_err(|error| WalletError::InvalidInput(format!("settlement record: {error}")))
    }
}

/// The version a metered event's settlement description writes on the wire.
/// v6 differs from v5 by what a metering turn does not have: `upstreamAttempts`
/// is absent — nothing was relayed — and `service` names the credential that
/// reported the event (issue #172). The arithmetic a verifier recomputes is
/// unchanged.
pub(super) const METERED_DESCRIPTION_VERSION: i64 = 6;

/// What a metered event's settlement entry records, serialised into its
/// description — [`Settlement`]'s shape for a turn no upstream served.
///
/// The same self-containment rules apply: every input the charge recomputes
/// from sits inside the entry's content hash, and the record is built only
/// from what the request decided, so a retried call reproduces the same entry.
/// `request` carries the service's event id (the hold key when it named none);
/// `model` carries the billableCode, which is the price book's model name.
#[derive(Debug, Clone)]
pub struct MeteredSettlement<'a> {
    /// The event's identifier on the service's side.
    pub request: &'a str,
    /// The reporting credential's display name — who wrote this charge.
    pub service: &'a str,
    /// The channel whose `event` price applied.
    pub channel: &'a str,
    /// The billable code the event priced under.
    pub model: &'a str,
    /// The price version in force — pinned at hold time, or latest for a
    /// one-shot settlement.
    pub price_version: i64,
    /// How the event settled: `usage`, `capped` or `released`.
    pub kind: SettlementKind,
    /// The usage the service declared, written as [`MeteredUsage`].
    pub usage: &'a UsageRecord,
    /// The priced lines the charge decomposes into.
    pub lines: &'a [BillLine],
    /// The rule that priced the event, when one did.
    pub matched_rule: Option<&'a RuleMatch>,
    /// The discount the organization qualified for; absent when none applied.
    pub discount_percent: Option<i64>,
    /// What was charged, never more than `freeze`.
    pub charged: i64,
    /// What the hold froze — the charged amount itself on a one-shot.
    pub freeze: i64,
}

/// The wire [`MeteredSettlement`] writes.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MeteredSettlementV6<'a> {
    v: i64,
    request: &'a str,
    /// The reporting service credential's name, v6's addition: the actor an
    /// upstream-served turn's description cannot have, because a gateway turn
    /// has no reporter.
    service: &'a str,
    channel: &'a str,
    model: &'a str,
    price_version: i64,
    kind: SettlementKind,
    usage: MeteredUsage,
    lines: &'a [BillLine],
    #[serde(skip_serializing_if = "Option::is_none")]
    matched_rule: Option<&'a RuleMatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    discount_percent: Option<i64>,
    charged: i64,
    freeze: i64,
}

impl MeteredSettlement<'_> {
    /// The compact JSON the settlement entry's description carries — v6, the
    /// metering shape of [`Settlement::description`].
    ///
    /// # Errors
    ///
    /// Refuses a description that cannot be serialised, which cannot happen for
    /// these fields; the `Result` keeps the caller honest.
    pub fn description(&self) -> Result<String, WalletError> {
        serde_json::to_string(&MeteredSettlementV6 {
            v: METERED_DESCRIPTION_VERSION,
            request: self.request,
            service: self.service,
            channel: self.channel,
            model: self.model,
            price_version: self.price_version,
            kind: self.kind,
            usage: MeteredUsage::from(self.usage),
            lines: self.lines,
            matched_rule: self.matched_rule,
            discount_percent: self.discount_percent,
            charged: self.charged,
            freeze: self.freeze,
        })
        .map_err(|error| WalletError::InvalidInput(format!("settlement record: {error}")))
    }
}
