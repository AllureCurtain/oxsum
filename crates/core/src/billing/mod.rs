//! What a gateway turn costs: the freeze taken before upstream is contacted, the charge settled
//! after it answers, plus versioned historical estimation and receipt formats.
//! The current gateway charges only reported usage; input estimates bound admission holds.
//!
//! Everything here is integer arithmetic in minor units. A price is quoted per million tokens, so a
//! price times a token count is a product of two large integers and both divisions round **up**: the
//! freeze must never come out below what the turn can cost, and the charge must never come out above
//! the freeze. Nothing on this path is floating point.

mod evidence;
mod media;
pub use media::MediaPricing;

pub use evidence::{
    GATEWAY_SETTLEMENT_JSON_BYTES, INLINE_REASON_JSON_BYTES, retain_reason_evidence,
    validate_gateway_description,
};

/// Tokens a price is quoted per.
const PER_MILLION: i64 = 1_000_000;

/// Bytes added per message to the input upper bound: the role, the delimiters and the newlines a
/// chat message costs on top of its text. Sixteen is a deliberate overshoot of the handful of bytes
/// a real format adds; every byte of overshoot is refunded at settlement.
const PER_MESSAGE_OVERHEAD: i64 = 16;

mod book;
mod estimation;
mod prices;
mod records;
mod rules;
mod serialization;
mod settlement;
mod usage;

#[cfg(test)]
mod tests;
pub use book::{PriceBook, hold_description};
pub use estimation::{estimate_tokens, input_upper_bound};
pub use prices::{BillingMode, PriceSet, UpstreamPrices};
pub use records::{
    CacheRef, ExperimentRef, GuardrailRef, MandateRef, SaleRef, SettlementGuardrailOwned,
    SettlementRecord, SubscriptionRef,
};
pub use rules::{ItemizedCharge, Price, PriceRule, RuleMatch};
pub use serialization::MeteredSettlement;
pub use settlement::{
    Settlement, SettlementCache, SettlementExperiment, SettlementGuardrail, SettlementKind,
    SettlementMandate, SettlementSale, SettlementSubscription,
};
pub use usage::{BillLine, MeteredUsage};
