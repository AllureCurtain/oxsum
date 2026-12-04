//! Records for billing.
use super::rules::RuleMatch;
use super::settlement::{DESCRIPTION_VERSION, SettlementGuardrail, SettlementKind};
use super::usage::{BillLine, MeteredUsage};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A settlement entry's description, read back into owned fields.
///
/// The reader of [`Settlement`], in the same module as the writer so the two shapes are
/// one definition: the requests page lists a request out of its settlement entry, and the
/// fields it shows (the model, the token counts, the charge) are the ones the entry's
/// content hash covers. The round trip is pinned by
/// `a_settlement_description_reads_back`.
///
/// A hold's own record does not parse into this type: it carries no channel, no token
/// counts and no prices, and its `kind` (`"hold"`) is not a [`SettlementKind`]. A
/// settlement written through the wallet API carries no description at all, and a record
/// naming a `v` other than this build's is left to the verifier's dispatch, not guessed
/// at here. Neither is read as a gateway request.
#[derive(Debug, Clone)]
pub struct SettlementRecord {
    /// The request id from `x-oxsum-request-id`; the ledger keys are derived from it.
    pub request: String,
    /// The channel that served the request.
    pub channel: String,
    /// The model that answered — the served name (v12's `servedModel` echoes
    /// it; `requestedModel` differs only when a fallback served).
    pub model: String,
    /// The capability the caller asked for (v12, issue #500): `request.model`
    /// as sent, before any fallback. Reads back as `model` on records that
    /// predate the field — they named no model but the served one.
    pub requested_model: String,
    /// The model that actually answered (v12, issue #500): the fallback that
    /// served, or the requested model — the model `price_version` prices.
    /// Reads back as `model` on records that predate the field.
    pub served_model: String,
    /// The upstream model the served name resolved to (v8, issue #286):
    /// `Some` on an aliased turn, `None` when the caller's name is the
    /// upstream's own — and on records that predate aliases.
    pub upstream_model: Option<String>,
    /// The price version in force when the request started.
    pub price_version: i64,
    /// How this turn was priced, in the record's own spelling.
    pub kind: SettlementKind,
    /// Tokens billed as input — `usage.input_tokens`, kept flat for the lists.
    pub input_tokens: i64,
    /// Tokens billed as output — `usage.output_tokens`.
    pub output_tokens: i64,
    /// Minor units per million input tokens at the time of the request — the
    /// `input` line's rate.
    pub input_price: i64,
    /// Minor units per million output tokens at the time of the request — the
    /// `output` line's rate.
    pub output_price: i64,
    /// What was charged, never more than `freeze`.
    pub charged: i64,
    /// What was frozen before the call.
    pub freeze: i64,
    /// The metered usage the turn was priced on, every dimension.
    pub usage: MeteredUsage,
    /// The priced lines the charge is the sum of.
    pub lines: Vec<BillLine>,
    /// The rule that priced the turn, when one did.
    pub matched_rule: Option<RuleMatch>,
    /// The discount the settlement applied (v4); `None` when none did — and for
    /// a v3 record, which never carried one.
    pub discount_percent: Option<i64>,
    /// How many upstream calls the turn made (v5, issue #168); a v3/v4 record
    /// predates failover, so it reads back as 1 — the one attempt it made. A
    /// metered event (v6) called no upstream, so it reads back as 0.
    pub upstream_attempts: i64,
    /// The reporting service credential's name (v6, issue #172); `None` on a
    /// gateway turn's record, which has no reporter.
    pub service: Option<String>,
    /// The mandate the turn ran under (v7, issue #262): `{id, hash}`; `None`
    /// when the turn was not delegated and on records that predate it.
    pub mandate: Option<MandateRef>,
    /// The subscription the turn's hold drew on (v9, issue #496): `{subscriptionId,
    /// periodId, drawnMinor, chargedMinor}`; `None` when the wallet alone paid.
    pub subscription: Option<SubscriptionRef>,
    /// The cached answer a cache-hit turn reused (v10, issue #497):
    /// `{sourceEntryId, similarity}`; `None` on a fresh turn.
    pub cache: Option<CacheRef>,
    /// The guardrail verdicts the turn's pipeline produced (v11, issue #502):
    /// `{policy, verdict, reason, streamed}` each; empty on a turn no policy
    /// acted on and on records that predate it.
    pub guardrail: Vec<GuardrailRef>,
    /// Why the turn refused or errored, when the writer recorded one (issue
    /// #233); `None` on a clean settle and on records that predate it.
    pub reason: Option<String>,
    /// Complete long reason identity (v15); full text is retained separately.
    pub reason_commitment: Option<oxsum_verify::ReasonCommitment>,
    /// The experiment the turn served under (v13, issue #509): `{id, variant}`;
    /// `None` on a turn no experiment served and on records that predate it.
    pub experiment: Option<ExperimentRef>,
    /// The customer sale terms the turn priced under (v14, issue #600):
    /// `{digest}` — the resolved snapshot's hash the `sale` link attests;
    /// `None` on a turn the wholesale channel catalog priced and on records
    /// that predate it.
    pub sale: Option<SaleRef>,
}

/// The customer sale terms a settled record names, read back (v14, issue #600):
/// the resolved `SalePriceSnapshot`'s digest the proof bundle's `sale` link
/// attests.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaleRef {
    /// The resolved snapshot's digest, lowercase hex.
    pub digest: String,
}

/// The experiment a settled record names, read back (v13, issue #509): which
/// experiment's pick chose the turn's model and which variant it landed on.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentRef {
    /// The experiment's own id (`oxsum.experiments.id`).
    pub id: Uuid,
    /// The variant the weighted pick landed on — a `variants[].model` name.
    pub variant: String,
}

/// The mandate a settled record names, read back: `{id, hash}` — the mandate's
/// id and the sha256 of the blob it was presented as.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MandateRef {
    /// The mandate's own id.
    pub id: Uuid,
    /// sha256 of the presented mandate blob, hex.
    pub hash: String,
}

/// The subscription a settled record names, read back (v9, issue #496): which
/// subscription, which period, and how much of the hold it covered.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionRef {
    /// The subscription's own id.
    pub subscription_id: Uuid,
    /// The period the draw counted inside.
    pub period_id: Uuid,
    /// How much of the freeze the subscription covered, minor units.
    pub drawn_minor: i64,
    /// How much of the draw the charge consumed, minor units.
    pub charged_minor: i64,
}

/// The cached answer a settled record names, read back (v10, issue #497):
/// which entry the reused answer came from and the match's score.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheRef {
    /// The ledger entry the served answer was produced under.
    pub source_entry_id: Uuid,
    /// The match's score: `1.0` on an exact-digest hit.
    pub similarity: f64,
}

/// The guardrail verdict a settled record names, read back (v11, issue #502):
/// which configured policy acted on the turn and how.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardrailRef {
    /// The policy that produced the verdict — its `guardrail_policies.name`.
    pub policy: String,
    /// `flagged` or `blocked`.
    pub verdict: String,
    /// The complete short reason; v15 long reasons carry a commitment instead.
    pub reason: Option<String>,
    /// Long complete reason identity (v15), exclusive with inline `reason`.
    pub reason_commitment: Option<oxsum_verify::ReasonCommitment>,
    /// Explicit evaluation phase on v15; older records did not carry one.
    pub phase: Option<String>,
    /// Whether the answer had already streamed when the verdict landed.
    #[serde(default)]
    pub streamed: bool,
}

/// A guardrail verdict owned for the settlement path (issue #502): the same
/// shape [`SettlementGuardrail`] writes, held by value so the turn can carry it
/// from the verdict's site to `Plan::write`. The borrowed form is built at
/// serialize time.
#[derive(Debug, Clone)]
pub struct SettlementGuardrailOwned {
    /// The policy that produced the verdict.
    pub policy: String,
    /// `flagged` or `blocked`.
    pub verdict: &'static str,
    /// The rule's own reason.
    pub reason: String,
    /// `pre_call` or `post_call`, independent of whether an answer streamed.
    pub phase: &'static str,
    /// Whether the answer had already streamed.
    pub streamed: bool,
}

impl SettlementGuardrailOwned {
    /// The borrowed form the description serializes.
    pub fn borrowed(&self) -> SettlementGuardrail<'_> {
        SettlementGuardrail {
            policy: &self.policy,
            verdict: self.verdict,
            reason: &self.reason,
            phase: self.phase,
            streamed: self.streamed,
        }
    }
}

/// The wire [`SettlementRecord::parse`] reads: [`SettlementV9`] owned, tolerant
/// of every version since v3 — the differences are fields the other writers
/// never carried.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SettlementRecordWire {
    v: i64,
    request: String,
    channel: String,
    model: String,
    /// The capability the caller asked for, written from v12 only when it
    /// differs from `servedModel` (issue #500); `None` on earlier versions —
    /// those named no model but the served one — and on a clean v12 serve.
    requested_model: Option<String>,
    /// The model that answered, written from v12; `None` earlier — `model`
    /// already carried it.
    served_model: Option<String>,
    /// The upstream name an alias resolved to — optional on every version:
    /// written from v8 on, absent earlier and on a turn that named the
    /// upstream's own model.
    upstream_model: Option<String>,
    price_version: i64,
    kind: SettlementKind,
    usage: MeteredUsage,
    lines: Vec<BillLine>,
    matched_rule: Option<RuleMatch>,
    discount_percent: Option<i64>,
    upstream_attempts: Option<i64>,
    service: Option<String>,
    mandate: Option<MandateRef>,
    /// The subscription a v9 record carries; `None` on earlier versions.
    subscription: Option<SubscriptionRef>,
    /// The cached-answer a v10 record carries; `None` on earlier versions.
    cache: Option<CacheRef>,
    charged: i64,
    freeze: i64,
    reason: Option<String>,
    /// The experiment a v13 record carries; `None` on earlier versions.
    experiment: Option<ExperimentRef>,
    /// The sale a v14 record carries; `None` on earlier versions and on a turn
    /// the wholesale channel catalog priced.
    sale: Option<SaleRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GuardrailReasonWire {
    #[serde(default)]
    guardrail: Vec<GuardrailRef>,
    reason_commitment: Option<oxsum_verify::ReasonCommitment>,
}

#[derive(Deserialize)]
pub(super) struct LegacyGuardrailWire {
    policy: String,
    verdict: String,
    reason: String,
    #[serde(default)]
    streamed: bool,
}

#[derive(Deserialize)]
pub(super) struct LegacyGuardrailReasonWire {
    #[serde(default)]
    guardrail: Vec<LegacyGuardrailWire>,
}

impl SettlementRecord {
    /// The record one entry's description carries, or `None` when the description is not a
    /// settlement's — a hold's record, an empty description, a version this build does not
    /// write, or text from a writer that is not this one.
    #[must_use]
    pub fn parse(description: &str) -> Option<Self> {
        let wire: SettlementRecordWire = serde_json::from_str(description).ok()?;
        if !(3..=DESCRIPTION_VERSION).contains(&wire.v) {
            return None;
        }
        let reasons = if wire.v < 15 {
            // Parse directly from original JSON so older required text,
            // duplicate known fields and ignored unknown fields keep their
            // original behavior, including names first introduced by v15.
            let legacy: LegacyGuardrailReasonWire = serde_json::from_str(description).ok()?;
            GuardrailReasonWire {
                guardrail: legacy
                    .guardrail
                    .into_iter()
                    .map(|note| GuardrailRef {
                        policy: note.policy,
                        verdict: note.verdict,
                        reason: Some(note.reason),
                        reason_commitment: None,
                        phase: None,
                        streamed: note.streamed,
                    })
                    .collect(),
                reason_commitment: None,
            }
        } else {
            serde_json::from_str(description).ok()?
        };
        let price_of = |item: &str| {
            wire.lines
                .iter()
                .find(|line| line.item == item)
                .map(|line| line.price_per_m)
        };
        // A refused turn's marker carries no priced lines — there was no hold
        // to price against — so the rates read back as zero rather than making
        // the record unparseable and the refusal invisible (issue #233).
        let refused = wire.kind == SettlementKind::Refused;
        Some(Self {
            input_tokens: wire.usage.input_tokens,
            output_tokens: wire.usage.output_tokens,
            input_price: if refused {
                price_of("input").unwrap_or(0)
            } else {
                price_of("input")?
            },
            output_price: if refused {
                price_of("output").unwrap_or(0)
            } else {
                price_of("output")?
            },
            request: wire.request,
            channel: wire.channel,
            model: wire.model.clone(),
            // On records predating v12 the two model fields are absent: the
            // only model they ever named is `model`, so both read back as it.
            requested_model: wire.requested_model.unwrap_or_else(|| wire.model.clone()),
            served_model: wire.served_model.unwrap_or_else(|| wire.model.clone()),
            upstream_model: wire.upstream_model,
            price_version: wire.price_version,
            kind: wire.kind,
            charged: wire.charged,
            freeze: wire.freeze,
            usage: wire.usage,
            lines: wire.lines,
            matched_rule: wire.matched_rule,
            discount_percent: wire.discount_percent,
            // The absent field means what the version knows: a gateway record
            // predating v5 made the one attempt; a metered event made none.
            upstream_attempts: wire
                .upstream_attempts
                .unwrap_or(if wire.v >= 6 { 0 } else { 1 }),
            service: wire.service,
            mandate: wire.mandate,
            subscription: wire.subscription,
            cache: wire.cache,
            guardrail: reasons.guardrail,
            reason: wire.reason,
            reason_commitment: reasons.reason_commitment,
            experiment: wire.experiment,
            sale: wire.sale,
        })
    }
}

/// What the hold entry records, so a bill can pair the freeze with the request that caused it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HoldRecord<'a> {
    pub(super) request: &'a str,
    pub(super) model: &'a str,
    pub(super) freeze: i64,
    pub(super) kind: &'static str,
}
