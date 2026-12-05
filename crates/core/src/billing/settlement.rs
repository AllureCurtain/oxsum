//! Settlement for billing.
use super::evidence;
use super::rules::RuleMatch;
use super::usage::BillLine;
use crate::usage::UsageRecord;
use serde::{Deserialize, Serialize};

// ── what the ledger records ──────────────────────────────────────────────────

/// The settlement types of product.md's table, as they are written into the entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettlementKind {
    /// Upstream reported usage, and it was priced.
    Usage,
    /// Upstream reported no usage; the turn was priced from a local estimate.
    Estimated,
    /// The client disconnected mid-stream: the upstream call was cancelled and the forwarded part
    /// was priced from a local estimate.
    ClientCancelled,
    /// Upstream answered with an error before emitting anything. Nothing was charged.
    UpstreamError,
    /// Upstream could not be reached at all. Nothing was charged.
    UpstreamUnreachable,
    /// Upstream's usage priced above the freeze. The freeze was charged and the excess is an anomaly.
    Capped,
    /// The hold timed out with no settlement (e.g. the gateway crashed). Nothing was charged:
    /// the sweeper released the whole freeze, and the record marks the anomaly for the admin page.
    Swept,
    /// Upstream's usage named a dimension the price book cannot cover — a tool
    /// call, a media token, a foreign event kind. The computable part was
    /// charged, capped by the freeze; the unpriced rest is the platform's loss,
    /// flagged for the anomalies page rather than billed at zero or at a rate
    /// the dimension does not belong to (fail-closed, roadmap P1-5).
    Unpriced,
    /// A metering hold the reporting service let go: the event never billed,
    /// settled at zero on the service's own word — deliberate, unlike `swept`,
    /// which is the sweeper's answer to a hold nobody settled (issue #172).
    Released,
    /// The request never took a hold: admission refused it (rate limit,
    /// insufficient funds, model not served, a saturated pool). Nothing
    /// charged and nothing moved — the marker entry exists so a refused call
    /// lands on the billing page with its reason instead of only in server
    /// logs (issue #233).
    Refused,
}

impl SettlementKind {
    /// The kinds the anomalies review lists — the stored spellings, shared by
    /// the endpoint's filter and the anomaly scorer's repeat-offender count.
    pub const ANOMALOUS_STRS: &'static [&'static str] = &[
        "capped",
        "estimated",
        "client_cancelled",
        "swept",
        "unpriced",
    ];

    /// The spelling a usage row stores for the kind: the record's own serde form.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Usage => "usage",
            Self::Estimated => "estimated",
            Self::ClientCancelled => "client_cancelled",
            Self::UpstreamError => "upstream_error",
            Self::UpstreamUnreachable => "upstream_unreachable",
            Self::Capped => "capped",
            Self::Swept => "swept",
            Self::Unpriced => "unpriced",
            Self::Released => "released",
            Self::Refused => "refused",
        }
    }

    /// How the turn ended, as `BillingRecord.status` and the usage row's
    /// `status` column spell it (issue #233): `settled` covers every settled
    /// outcome including the anomalous kinds, `errored` the turns that served
    /// nothing after their hold, `refused` the requests admission turned away
    /// before a hold.
    #[must_use]
    pub fn status(&self) -> &'static str {
        match self {
            Self::UpstreamError | Self::UpstreamUnreachable | Self::Swept => "errored",
            Self::Refused => "refused",
            _ => "settled",
        }
    }
}

/// What a settlement entry records, serialised into its description.
///
/// The description is part of the entry and covered by its content hash, so a bill proves not only
/// what was charged but by how many tokens at what price — the arithmetic is verifiable, not just
/// the total. It is built only from what the request itself decided (the request id, the channel and
/// the price version it started on, the model, the prices, the counts), never from a clock or a
/// counter, so a retry under the same idempotency key reproduces the same entry instead of colliding
/// with it.
///
/// The channel and the version are what keep those prices checkable later: a price change appends a
/// version rather than replacing one (docs/product.md, "Channels and prices"), so "this turn was
/// priced by version 3" stays a statement about a row that is still there.
/// The version the settlement description writes on the wire.
/// [`SettlementRecord::parse`] reads this and v3 — the shape it superseded,
/// which differs only by the absent `discountPercent`. A record that names
/// another one is not this build's to interpret: `oxsum_verify`'s
/// `verify_charge` dispatches on `v` and leaves those to inclusion proof alone
/// (docs/decisions.md, T1-2). v8 adds the optional `upstreamModel` — the
/// upstream name an alias resolved to, absent when the served name is the
/// upstream's own (issue #286). v9 adds the optional `subscription` — which
/// subscription period a subscription-covered turn drew on (issue #496).
/// v10 adds the optional `cache` — which cached response the turn reused
/// (issue #497): `{sourceEntryId, similarity}`, the proof link to the entry
/// the answer was first produced under. v11 adds the optional `guardrail` —
/// the pipeline's verdict on the turn (issue #502). v12 adds `servedModel`,
/// always, and `requestedModel` when it differs — the capability the caller
/// asked for and the model that actually answered when a fallback served it
/// (issue #500); `model` stays the served name for back-compat readers, and
/// the two differ only when a fallback ran. v13 adds the optional
/// `experiment` — `{id, variant}`, the binding an experiment-served turn ran
/// under (issue #509); absent on every turn no experiment picked. v14 adds the
/// optional `sale` — `{digest}`, the resolved customer sale snapshot's hash the
/// proof bundle's `sale` link attests (issue #600); absent on a turn the
/// wholesale channel catalog priced. v15 makes guardrail evaluation phase
/// explicit and uses complete inline reasons or exact UTF-8 commitments.
pub(super) const DESCRIPTION_VERSION: i64 = 15;

/// The canonical settlement description a turn writes into its ledger entry:
/// what was frozen, what was charged, and every input a verifier needs to
/// recompute the charge from the proof bundle alone.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settlement<'a> {
    /// The request id from `x-oxsum-request-id`; the ledger keys are derived from it.
    pub request: &'a str,
    /// The channel that served the request.
    pub channel: &'a str,
    /// The model that answered — the served name for back-compat readers
    /// (v12's `servedModel` echoes it; they differ from `requestedModel` only
    /// when a fallback served the turn, issue #500).
    pub model: &'a str,
    /// The capability the caller asked for (v12, issue #500): `request.model`
    /// as sent, before any fallback served it. Equals `served_model` when no
    /// fallback ran — the description emits it only when the two differ, avoiding a
    /// redundant name in the bounded settlement evidence.
    pub requested_model: &'a str,
    /// The model that actually answered (v12, issue #500): the fallback that
    /// served the turn, or the requested model when none ran. This is the
    /// model whose price version priced the charge — the value `price_version`
    /// and `lines` are read against.
    pub served_model: &'a str,
    /// The upstream model name the served name resolved to (issue #286): the
    /// alias's target, present only when `model` is an alias — absent means the
    /// caller's name is the upstream's own.
    pub upstream_model: Option<&'a str>,
    /// The price version in force when the request started.
    pub price_version: i64,
    /// How this turn was priced.
    pub kind: SettlementKind,
    /// What the turn used. Written into the record as [`MeteredUsage`]: the
    /// metered dimensions only, because `end_user`, `tags` and
    /// `usage_details.provider_raw` may carry caller or prompt data — they live
    /// in the mutable usage row and never reach an immutable ledger description
    /// (docs/decisions.md, data retention).
    pub usage: &'a UsageRecord,
    /// The priced lines the charge decomposes into — [`Price::itemize`]'s
    /// output: one per dimension the price prices, the rest folded into the
    /// side's base line.
    pub lines: &'a [BillLine],
    /// The match that chose the set, when a conditional rule priced the turn:
    /// the audit answer to "which rule hit", recorded under the hash.
    pub matched_rule: Option<&'a RuleMatch>,
    /// The discount the turn's organization qualified for (issue #158):
    /// snapshotted because the row may change or end after — the multiplier in
    /// D10's `price × multiplier`. Absent when none applied.
    pub discount_percent: Option<i64>,
    /// What was charged, never more than `freeze`.
    pub charged: i64,
    /// What was frozen before the call.
    pub freeze: i64,
    /// How many upstream calls the turn made under the one hold (issue #168):
    /// above 1 means it failed over between channels, or waited out a bounded
    /// `Retry-After` on a lone channel's 429. Written by the v5 description.
    pub upstream_attempts: i64,
    /// The spend mandate the turn's hold ran under (issue #262): `{id, hash}` —
    /// the mandate's own digest lands inside the hashed description, so a
    /// settled bill proves which delegation authorized it. Absent on a turn no
    /// mandate was presented for.
    pub mandate: Option<SettlementMandate<'a>>,
    /// The subscription quota the turn's hold drew on (issue #496):
    /// `{subscriptionId, periodId, drawnMinor, chargedMinor}` — the
    /// subscription's share of the freeze and what of it the charge consumed.
    /// The bill proves which entitlement window paid the same way it proves the
    /// figure. Absent on a turn the wallet alone paid for.
    pub subscription: Option<SettlementSubscription<'a>>,
    /// The cached answer a cache-hit turn reused (issue #497): `{sourceEntryId,
    /// similarity}` — the ledger entry the answer was first produced under and
    /// the match's score (1.0 on an exact-digest hit, the only kind this build
    /// serves). Absent on a turn upstream answered fresh.
    pub cache: Option<SettlementCache<'a>>,
    /// The guardrail verdict a turn's pipeline produced (issue #502):
    /// `{policy, verdict, reason, streamed}` — which configured rule flagged or
    /// blocked the turn, and whether the answer had already streamed when it
    /// judged. Empty on a turn no policy acted on — the common case, since a
    /// turn only carries the field when a verdict named itself.
    pub guardrail: Vec<SettlementGuardrail<'a>>,
    /// Why the turn refused or errored, when it did (issue #233): the refusal
    /// or upstream error in the caller-facing words the answer already carried.
    /// Long complete text uses an explicit v15 commitment under the entry hash.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'a str>,
    /// The experiment a settled turn served under (issue #509): `{id, variant}`
    /// — the binding that picked this turn's model and which variant it landed
    /// on, so a report groups spend by variant. Absent on a turn no experiment
    /// served — the common case.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub experiment: Option<SettlementExperiment<'a>>,
    /// The customer sale terms the turn priced under (issue #600): `{digest}` —
    /// the resolved `SalePriceSnapshot`'s hash, committed so the proof bundle's
    /// `sale` link attests the customer terms, never a wholesale catalog row.
    /// Absent on a turn the wholesale channel catalog priced — the common case
    /// until sale books serve the gateway.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sale: Option<SettlementSale<'a>>,
}

/// The subscription a settled turn's hold drew on, as the v9 description's
/// `subscription` object: which subscription, which period it charged inside,
/// and how much of the hold's freeze it covered. `chargedMinor` is what the
/// settlement consumed of the draw; the released part is `drawnMinor -
/// chargedMinor`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettlementSubscription<'a> {
    /// The subscription's own id.
    pub subscription_id: &'a uuid::Uuid,
    /// The period the draw counted inside.
    pub period_id: &'a uuid::Uuid,
    /// How much of the freeze the subscription covered, minor units.
    pub drawn_minor: i64,
    /// How much of the draw the charge consumed, minor units — the
    /// subscription's settled share of `charged`.
    pub charged_minor: i64,
}

/// The mandate a settled turn ran under, as the v7 description's `mandate`
/// object: the mandate's id plus sha256 of the signed blob the delegate
/// carried, so a verifier holding the blob checks `hash(mandate)` against it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettlementMandate<'a> {
    /// The mandate's own id.
    pub id: &'a uuid::Uuid,
    /// sha256 of the presented mandate blob, hex.
    pub hash: &'a str,
}

/// The cached answer a cache-hit turn reused, as the v10 description's `cache`
/// object (issue #497): `sourceEntryId` names the ledger entry the answer was
/// first produced under — the link a verifier can follow to the turn that
/// actually ran upstream — and `similarity` is the match's score. Exact-digest
/// hits are the only kind this build serves, so the honest figure is 1.0; a
/// later similarity-search version writes the real score, never a threshold.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettlementCache<'a> {
    /// The ledger entry the served answer was produced under.
    pub source_entry_id: &'a uuid::Uuid,
    /// The match's score: `1.0` on an exact-digest hit.
    pub similarity: f64,
}

/// The experiment a settled turn served under, as the v13 description's
/// `experiment` object (issue #509): `id` names the `oxsum.experiments` row
/// that picked this turn's model and `variant` the label it landed on, so an
/// offline read can group the billed spend by variant. A turn no experiment
/// served omits the field — the common case, so it costs nothing.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettlementExperiment<'a> {
    /// The experiment's own id (`oxsum.experiments.id`).
    pub id: &'a uuid::Uuid,
    /// The variant the weighted pick landed on — a `variants[].model` name.
    pub variant: &'a str,
}

/// The customer sale terms a settled turn priced under, as the v14
/// description's `sale` object (issue #600): `digest` is the resolved
/// `SalePriceSnapshot`'s tagged-BLAKE3 hash — the same value the proof bundle's
/// `sale` link attests. Inside the content hash, so the bill proves *which*
/// customer terms it charged without ever writing a supplier rate into the
/// ledger. Absent on a turn the wholesale channel catalog priced — the common
/// case until sale books serve the gateway.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettlementSale<'a> {
    /// The resolved snapshot's digest, lowercase hex.
    pub digest: &'a str,
}

/// The guardrail verdict a settled turn's pipeline produced, as the v11
/// description's `guardrail` object (issue #502): which configured policy
/// acted and how — the audit trail a `Flag` exists to leave, and the reason a
/// `Block`'s refunded turn reads on the bill.
#[derive(Debug, Clone)]
pub struct SettlementGuardrail<'a> {
    /// The policy that produced the verdict — its `guardrail_policies.name`.
    pub policy: &'a str,
    /// `flagged` or `blocked` — the verdict the turn carried. `flagged` settled
    /// normally (the exposure is the record); `blocked` means the turn was
    /// refused or its hold refunded.
    pub verdict: &'a str,
    /// The rule's complete reason; the encoder selects inline text or commitment.
    pub reason: &'a str,
    /// Evaluation phase: `pre_call` or `post_call`.
    pub phase: &'a str,
    /// Whether the answer had already streamed when the verdict landed: a
    /// streamed `Block` cannot un-send bytes, so it settles as a flag and this
    /// says so — `true` only on the post-call judgment of a finished stream.
    pub streamed: bool,
}

impl Serialize for SettlementGuardrail<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Verdict<'a> {
            policy: &'a str,
            verdict: &'a str,
            phase: &'a str,
            #[serde(flatten)]
            reason: evidence::ReasonFields<'a>,
            #[serde(skip_serializing_if = "std::ops::Not::not")]
            streamed: bool,
        }
        Verdict {
            policy: self.policy,
            verdict: self.verdict,
            phase: self.phase,
            reason: evidence::ReasonFields::of(Some(self.reason)),
            streamed: self.streamed,
        }
        .serialize(serializer)
    }
}

/// Whether a metered count is zero: zero fields are not written, so the common
/// text-only description stays compact within the ledger's bounded evidence field.
pub(super) fn is_zero(count: &i64) -> bool {
    *count == 0
}
