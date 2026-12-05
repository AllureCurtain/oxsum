//! Usage for billing.
use super::rules::RuleMatch;
use super::settlement::{
    SettlementCache, SettlementExperiment, SettlementGuardrail, SettlementKind, SettlementMandate,
    SettlementSale, SettlementSubscription,
};
use super::{evidence, settlement};
use crate::usage::UsageRecord;
use serde::{Deserialize, Serialize};

/// A usage record's metered dimensions, as a settlement description carries
/// them (v2's `usage`). A projection of [`UsageRecord`] minus its attribution:
/// `end_user`, `tags` and `usage_details` are deliberately absent — see
/// [`Settlement::usage`]. `service_tier` and `event_type` are here, not there:
/// prices may match on them, so a verifier recomputing the charge needs them
/// under the hash.
///
/// Zero fields are not written, so a text-only turn stays compact inside the
/// bounded ledger description; they read back as zero.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MeteredUsage {
    /// Prompt-side tokens, *including* the cached subset.
    #[serde(skip_serializing_if = "settlement::is_zero")]
    pub input_tokens: i64,
    /// Completion-side tokens, *including* the reasoning subset.
    #[serde(skip_serializing_if = "settlement::is_zero")]
    pub output_tokens: i64,
    /// The part of `input_tokens` billed at the cache-read price when one exists.
    #[serde(skip_serializing_if = "settlement::is_zero")]
    pub cached_tokens: i64,
    /// Tokens written into the 5-minute provider cache tier.
    #[serde(skip_serializing_if = "settlement::is_zero")]
    pub cache_write_5m_tokens: i64,
    /// Tokens written into the 1-hour provider cache tier.
    #[serde(skip_serializing_if = "settlement::is_zero")]
    pub cache_write_1h_tokens: i64,
    /// The part of `output_tokens` that is model reasoning.
    #[serde(skip_serializing_if = "settlement::is_zero")]
    pub reasoning_tokens: i64,
    /// Billable tool invocations.
    #[serde(skip_serializing_if = "settlement::is_zero")]
    pub tool_calls: i64,
    /// Media tokens, priced on their own lines when the price book prices them.
    #[serde(skip_serializing_if = "settlement::is_zero")]
    pub image_input_tokens: i64,
    /// Audio input tokens.
    #[serde(skip_serializing_if = "settlement::is_zero")]
    pub audio_input_tokens: i64,
    /// Video input tokens.
    #[serde(skip_serializing_if = "settlement::is_zero")]
    pub video_input_tokens: i64,
    /// Image output tokens.
    #[serde(skip_serializing_if = "settlement::is_zero")]
    pub image_output_tokens: i64,
    /// Audio output tokens.
    #[serde(skip_serializing_if = "settlement::is_zero")]
    pub audio_output_tokens: i64,
    /// The service tier the caller asked for: a pricing slot, not attribution.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    /// The billable event kind (`None` for a native gateway turn).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_type: Option<String>,
}

impl From<&UsageRecord> for MeteredUsage {
    /// The record's metered half: every priced dimension, none of its attribution.
    fn from(usage: &UsageRecord) -> Self {
        Self {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cached_tokens: usage.cached_tokens,
            cache_write_5m_tokens: usage.cache_write_5m_tokens,
            cache_write_1h_tokens: usage.cache_write_1h_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            tool_calls: usage.tool_calls,
            image_input_tokens: usage.image_input_tokens,
            audio_input_tokens: usage.audio_input_tokens,
            video_input_tokens: usage.video_input_tokens,
            image_output_tokens: usage.image_output_tokens,
            audio_output_tokens: usage.audio_output_tokens,
            service_tier: usage.service_tier.clone(),
            event_type: usage.event_type.clone(),
        }
    }
}

/// One priced dimension of a settlement: what was counted, and the rate it was
/// priced at. `price_per_m` is minor units per million units; `charged` is the
/// whole lines' summed cost ceiling-divided by a million, capped by `freeze` —
/// the rule `oxsum_verify::verify_charge` recomputes (v3's `lines`).
///
/// On the wire a line is a three-element array, `[item, units, pricePerMillion]`
/// — compact since the original 512-character limit, with an item name that
/// keeps the tuple self-describing. The encoding stays unchanged under the
/// 16,384-character bound (issue #873).
#[derive(Debug, Clone, PartialEq)]
pub struct BillLine {
    /// The dimension this line prices (`"input"`, `"output"`, `"cache_read"`,
    /// `"reasoning"`, `"request"`, …).
    pub item: String,
    /// How much of it the turn used, in the item's own units.
    pub units: i64,
    /// Minor units per million units.
    pub price_per_m: i64,
}

impl Serialize for BillLine {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (&self.item, self.units, self.price_per_m).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for BillLine {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (item, units, price_per_m) = <(String, i64, i64)>::deserialize(deserializer)?;
        Ok(Self {
            item,
            units,
            price_per_m,
        })
    }
}

/// A settlement's description on the wire, versioned.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SettlementV9<'a> {
    /// The schema version — [`DESCRIPTION_VERSION`]. Spelled `v` on the wire.
    pub(super) v: i64,
    pub(super) request: &'a str,
    pub(super) channel: &'a str,
    pub(super) model: &'a str,
    /// The capability the caller asked for, v12's addition (issue #500):
    /// `request.model` as sent. Written only when it differs from
    /// `servedModel` — a clean serve carries just the served name, so the
    /// two names cost their bytes only on the cross-model failover that made
    /// them differ. This compact v12 encoding is retained unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) requested_model: Option<&'a str>,
    /// The model that actually answered, v12's addition: the fallback that
    /// served, or the requested model — the model `priceVersion` prices.
    /// Always written: it is what `model` has always meant, spelled so a
    /// reader no longer has to know the convention.
    pub(super) served_model: &'a str,
    /// The upstream name an alias resolved to, v8's addition (issue #286):
    /// absent when the served name is the upstream's own — metadata for the
    /// audit, never a price input.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) upstream_model: Option<&'a str>,
    pub(super) price_version: i64,
    pub(super) kind: SettlementKind,
    pub(super) usage: MeteredUsage,
    pub(super) lines: &'a [BillLine],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) matched_rule: Option<&'a RuleMatch>,
    /// The multiplier the priced sum was scaled by, v4's addition: the applied
    /// discount's percent, absent when none applied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) discount_percent: Option<i64>,
    /// How many upstream calls the turn made, v5's addition (issue #168):
    /// failover between channels under the one hold, counted for the audit.
    pub(super) upstream_attempts: i64,
    pub(super) charged: i64,
    pub(super) freeze: i64,
    /// The mandate the turn ran under, v7's addition (issue #262): `{id, hash}`
    /// of the signed blob, absent when the turn was not delegated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) mandate: Option<SettlementMandate<'a>>,
    /// The subscription quota the turn's hold drew on, v9's addition (issue
    /// #496): `{subscriptionId, periodId, drawnMinor, chargedMinor}` — absent
    /// when the turn drew nothing from a subscription.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) subscription: Option<SettlementSubscription<'a>>,
    /// The cached answer a cache-hit turn reused, v10's addition (issue #497):
    /// `{sourceEntryId, similarity}` — absent when upstream answered fresh.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) cache: Option<SettlementCache<'a>>,
    /// The guardrail verdicts the turn's pipeline produced, v11's addition
    /// (issue #502): `{policy, verdict, reason, streamed}` each — absent when
    /// no policy acted on the turn.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) guardrail: Vec<SettlementGuardrail<'a>>,
    /// Why the turn refused or errored, when it did (issue #233): the caller's
    /// own answer words, under the content hash — absent for a clean settle.
    #[serde(flatten)]
    pub(super) reason: evidence::ReasonFields<'a>,
    /// The experiment the turn served under, v13's addition (issue #509):
    /// `{id, variant}` — the binding whose weighted pick chose the model.
    /// Absent on a turn no experiment served.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) experiment: Option<SettlementExperiment<'a>>,
    /// The customer sale terms the turn priced under, v14's addition (issue
    /// #600): `{digest}` — the resolved snapshot's hash the `sale` link attests.
    /// Absent on a turn the wholesale channel catalog priced.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) sale: Option<SettlementSale<'a>>,
}
