//! What one settled turn used, in every dimension the price book can look at.
//!
//! [`UsageRecord`] is the normalized shape every upstream protocol is read into (the
//! adapter layer owns that normalization). Two invariants are what make one record
//! comparable across protocols: `input_tokens` *includes* the cached part and
//! `output_tokens` *includes* the reasoning part, with `cached_tokens` and
//! `reasoning_tokens` naming the subsets — a provider that does not follow that
//! convention is normalized by its adapter, not by the pricing layer.
//!
//! The settled row ([`UsageRow`], `oxsum.usage_records`) is the record's mutable
//! home. It is written beside the settlement write — the ledger entry stays the
//! source of truth — because it holds what a proof's content hash deliberately
//! does not: `end_user` and `tags` are pseudonymized when an organization is
//! deleted, and `usage_details.provider_raw` is nulled after the retention
//! window, both impossible inside an immutable entry description.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::billing::SettlementKind;
use crate::error::WalletError;
mod queries;
#[cfg(test)]
mod tests;
mod write;

/// The longest a caller-declared end-user id may be (docs/decisions.md: `endUser`
/// writes freely but bounded).
pub const MAX_END_USER: usize = 128;

/// The most tag pairs a record may carry.
pub const MAX_TAGS: usize = 10;

/// The longest a tag key or value may be.
pub const MAX_TAG: usize = 64;

/// The longest a service-tier or event-type name may be: a slot the price book
/// matches on, not free text.
pub const MAX_CONTEXT_NAME: usize = 64;

/// One turn's usage, normalized: the token-metered dimensions as columns, plus the
/// context the caller supplied, plus the escape hatch for everything else.
///
/// The structured fields hold token-metered quantities only. Units that are not
/// tokens — per image, per second, per request — ride in `usage_details`
/// instead, so the columns never mix units (docs/decisions.md).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UsageRecord {
    /// Prompt-side tokens, *including* the cached subset. What upstream reported,
    /// or a local estimate standing in for it.
    pub input_tokens: i64,
    /// Completion-side tokens, *including* the reasoning subset.
    pub output_tokens: i64,
    /// The part of `input_tokens` that hit a provider cache, billed at its own
    /// (lower) price. Never more than `input_tokens`.
    pub cached_tokens: i64,
    /// Tokens written into a short-lived provider cache (Anthropic's 5-minute
    /// tier), a billing dimension of its own.
    pub cache_write_5m_tokens: i64,
    /// Tokens written into a long-lived provider cache (the 1-hour tier), priced
    /// separately from the short tier.
    pub cache_write_1h_tokens: i64,
    /// The part of `output_tokens` that is model reasoning, billed at its own
    /// price when the price book prices it. Never more than `output_tokens`.
    pub reasoning_tokens: i64,
    /// Billable tool invocations the turn made (web search and friends), priced
    /// per call.
    pub tool_calls: i64,
    /// Media tokens, metered the same way as text but priced on their own rows.
    pub image_input_tokens: i64,
    /// Audio tokens fed to the model, priced on the audio-input row.
    pub audio_input_tokens: i64,
    /// Video tokens fed to the model, priced on the video-input row.
    pub video_input_tokens: i64,
    /// Image tokens the model emitted, priced on the image-output row.
    pub image_output_tokens: i64,
    /// Audio tokens the model emitted, priced on the audio-output row.
    pub audio_output_tokens: i64,
    /// The service tier the caller asked for (OpenAI's `service_tier` and its
    /// equivalents): a schema slot — it is recorded and forwarded, and prices
    /// may match on it, but nothing prices it yet.
    pub service_tier: Option<String>,
    /// What kind of billable event this record is (`None` for a native gateway
    /// turn; external metering events name theirs).
    pub event_type: Option<String>,
    /// The caller's own end-user id, for attribution — which of the customer's
    /// users spent. Never an input to pricing.
    pub end_user: Option<String>,
    /// The caller's own tags on the turn: cost-centre attribution and, later,
    /// tag-scoped limits. Writes are free within the bounds; no allowlist.
    pub tags: BTreeMap<String, String>,
    /// Provider-specific extras that fit no column, including `provider_raw`:
    /// upstream's usage object verbatim, retained for the reconciliation window
    /// and then nulled — it may carry prompt fragments, so it never reaches a
    /// ledger description (docs/decisions.md, data retention).
    pub usage_details: Option<Value>,
}

/// The caller-supplied part of a turn's usage record: attribution and the tier
/// slot. What a request declares; the token counts are upstream's, not the
/// caller's.
#[derive(Debug, Clone, Default)]
pub struct Attribution {
    /// [`UsageRecord::end_user`], bounded to [`MAX_END_USER`].
    pub end_user: Option<String>,
    /// [`UsageRecord::tags`], bounded to [`MAX_TAGS`] pairs of [`MAX_TAG`].
    pub tags: BTreeMap<String, String>,
    /// [`UsageRecord::service_tier`], bounded to [`MAX_CONTEXT_NAME`].
    pub service_tier: Option<String>,
}

impl UsageRecord {
    /// A record of the two counts alone: what a local estimate produces.
    ///
    /// # Errors
    ///
    /// Refuses a negative count, as [`validate`](Self::validate).
    pub fn tokens(input_tokens: i64, output_tokens: i64) -> Result<Self, WalletError> {
        let record = Self {
            input_tokens,
            output_tokens,
            ..Self::default()
        };
        record.validate()?;
        Ok(record)
    }

    /// What this record would have been before normalization: subset counts clamped
    /// into the totals they belong to.
    ///
    /// An adapter calls this rather than rejecting upstream's report outright: a
    /// provider that reports `cached > input` is wrong, and clamping bills the
    /// bounded claim instead of discarding the counts for an estimate.
    pub fn clamped(mut self) -> Self {
        self.cached_tokens = self.cached_tokens.clamp(0, self.input_tokens.max(0));
        // The cache-write tiers belong to the input total too, behind the
        // cached read: clamp what is left.
        let rest = self.input_tokens - self.cached_tokens;
        self.cache_write_5m_tokens = self.cache_write_5m_tokens.clamp(0, rest.max(0));
        self.cache_write_1h_tokens = self
            .cache_write_1h_tokens
            .clamp(0, (rest - self.cache_write_5m_tokens).max(0));
        self.reasoning_tokens = self.reasoning_tokens.clamp(0, self.output_tokens.max(0));
        self
    }

    /// A stream that reports usage across several frames folds them into one record.
    ///
    /// Anthropic reports the input side in `message_start` and the output side,
    /// cumulatively, in `message_delta`; OpenAI reports once. The merge is per
    /// field: a count keeps the larger of the two reports, because the counts a
    /// protocol reports mid-stream are cumulative, and the provider's raw object
    /// merges shallowly so both frames' fields survive. A record produced this
    /// way is validated exactly like a single-frame one before it is settled.
    pub fn merge_report(&mut self, later: &Self) {
        self.input_tokens = self.input_tokens.max(later.input_tokens);
        self.output_tokens = self.output_tokens.max(later.output_tokens);
        self.cached_tokens = self.cached_tokens.max(later.cached_tokens);
        self.cache_write_5m_tokens = self.cache_write_5m_tokens.max(later.cache_write_5m_tokens);
        self.cache_write_1h_tokens = self.cache_write_1h_tokens.max(later.cache_write_1h_tokens);
        self.reasoning_tokens = self.reasoning_tokens.max(later.reasoning_tokens);
        self.tool_calls = self.tool_calls.max(later.tool_calls);
        self.image_input_tokens = self.image_input_tokens.max(later.image_input_tokens);
        self.audio_input_tokens = self.audio_input_tokens.max(later.audio_input_tokens);
        self.video_input_tokens = self.video_input_tokens.max(later.video_input_tokens);
        self.image_output_tokens = self.image_output_tokens.max(later.image_output_tokens);
        self.audio_output_tokens = self.audio_output_tokens.max(later.audio_output_tokens);
        if later.service_tier.is_some() {
            self.service_tier.clone_from(&later.service_tier);
        }
        if later.event_type.is_some() {
            self.event_type.clone_from(&later.event_type);
        }
        if later.end_user.is_some() {
            self.end_user.clone_from(&later.end_user);
        }
        self.tags.extend(
            later
                .tags
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        if let Some(Value::Object(theirs)) = later.usage_details.as_ref() {
            match self.usage_details.as_mut() {
                Some(Value::Object(mine)) => {
                    for (key, value) in theirs {
                        // `provider_raw` is one object per frame: the two frames'
                        // fields merge, so `message_start`'s input side survives
                        // `message_delta`'s output side.
                        if let (Some(Value::Object(existing)), Value::Object(incoming)) =
                            (mine.get_mut(key.as_str()), value)
                        {
                            for (inner, incoming) in incoming {
                                existing.insert(inner.clone(), incoming.clone());
                            }
                        } else {
                            mine.insert(key.clone(), value.clone());
                        }
                    }
                }
                _ => self.usage_details.clone_from(&later.usage_details),
            }
        }
    }

    /// Checks the invariants no downstream arithmetic can repair.
    ///
    /// # Errors
    ///
    /// Names the field when a count is negative, a subset exceeds its total, or an
    /// attribution field exceeds its bound.
    pub fn validate(&self) -> Result<(), WalletError> {
        for (name, count) in [
            ("inputTokens", self.input_tokens),
            ("outputTokens", self.output_tokens),
            ("cachedTokens", self.cached_tokens),
            ("cacheWrite5mTokens", self.cache_write_5m_tokens),
            ("cacheWrite1hTokens", self.cache_write_1h_tokens),
            ("reasoningTokens", self.reasoning_tokens),
            ("toolCalls", self.tool_calls),
            ("imageInputTokens", self.image_input_tokens),
            ("audioInputTokens", self.audio_input_tokens),
            ("videoInputTokens", self.video_input_tokens),
            ("imageOutputTokens", self.image_output_tokens),
            ("audioOutputTokens", self.audio_output_tokens),
        ] {
            if count < 0 {
                return Err(WalletError::InvalidInput(format!(
                    "{name} cannot be negative"
                )));
            }
        }
        // Cached reads and both cache-write tiers are all part of `inputTokens` —
        // a provider whose writes sit outside the prompt count must fold them in
        // at the adapter, or the charge's input-side lines cannot account for it.
        if i128::from(self.cached_tokens)
            + i128::from(self.cache_write_5m_tokens)
            + i128::from(self.cache_write_1h_tokens)
            > i128::from(self.input_tokens)
        {
            return Err(WalletError::InvalidInput(
                "the cached and cache-write tokens together cannot exceed inputTokens".into(),
            ));
        }
        if self.reasoning_tokens > self.output_tokens {
            return Err(WalletError::InvalidInput(
                "reasoningTokens cannot exceed outputTokens".into(),
            ));
        }
        validate_attribution(
            self.end_user.as_deref(),
            &self.tags,
            self.service_tier.as_deref(),
        )?;
        if let Some(event_type) = &self.event_type
            && event_type.len() > MAX_CONTEXT_NAME
        {
            return Err(WalletError::InvalidInput(format!(
                "eventType is at most {MAX_CONTEXT_NAME} characters"
            )));
        }
        Ok(())
    }
}

/// Checks the bounds on caller-declared attribution: what a request parser and
/// the record's own [`validate`](UsageRecord::validate) both enforce.
///
/// # Errors
///
/// Names the offending field with its bound.
pub fn validate_attribution(
    end_user: Option<&str>,
    tags: &BTreeMap<String, String>,
    service_tier: Option<&str>,
) -> Result<(), WalletError> {
    if let Some(end_user) = end_user
        && end_user.len() > MAX_END_USER
    {
        return Err(WalletError::InvalidInput(format!(
            "endUser is at most {MAX_END_USER} characters"
        )));
    }
    if tags.len() > MAX_TAGS {
        return Err(WalletError::InvalidInput(format!(
            "tags carry at most {MAX_TAGS} entries"
        )));
    }
    for (key, value) in tags {
        if key.is_empty() || key.len() > MAX_TAG {
            return Err(WalletError::InvalidInput(format!(
                "a tag key is 1-{MAX_TAG} characters"
            )));
        }
        if value.len() > MAX_TAG {
            return Err(WalletError::InvalidInput(format!(
                "a tag value is at most {MAX_TAG} characters"
            )));
        }
    }
    if let Some(service_tier) = service_tier
        && service_tier.len() > MAX_CONTEXT_NAME
    {
        return Err(WalletError::InvalidInput(format!(
            "serviceTier is at most {MAX_CONTEXT_NAME} characters"
        )));
    }
    Ok(())
}

/// Who counted a settled turn's billed counts (issue #230).
///
/// The four `usage_records` columns this maps onto are nullable singly: a
/// degraded settle counts only the input side, so a `Local` provenance may
/// carry `output: None` — NULL means "not counted", which is a different
/// statement from a counted zero.
#[derive(Debug, Clone, Copy, Default)]
pub enum CountsProvenance {
    /// Upstream's usage report produced the counts (`provider_*` columns).
    Provider {
        /// Input tokens upstream reported.
        input: i64,
        /// Output tokens upstream reported.
        output: i64,
    },
    /// A local estimate produced them (`local_*` columns): tiktoken over the
    /// request text and, where the policy counts it, the forwarded prefix.
    /// `output: None` is the degraded settle — only the input side is counted.
    Local {
        /// Input tokens the estimate counted.
        input: i64,
        /// Output tokens the estimate counted; `None` on a degraded settle.
        output: Option<i64>,
    },
    /// Nothing was counted — a refusal, or a swept turn the watch row timed out.
    #[default]
    None,
}

/// How a settled turn's `upstream_cost_minor` was derived (issue #604, roadmap
/// T13): the provenance a cost-allocation pass reads so a NULL figure is never
/// mistaken for a zero the platform really paid, and a reused answer is never
/// billed as a fresh upstream attempt.
///
/// `CountsProvenance` says who counted the billed *tokens*; `CostBasis` says
/// how the platform's own *cost* figure was produced. The two are independent:
/// a real attempt and a local estimate can both carry `Some` upstream cost, and
/// a swept turn carries neither figure nor basis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CostBasis {
    /// A real upstream attempt reported usage and the price's `upstream` block
    /// priced it — including a failed-but-billed attempt upstream still charged
    /// for (partial bytes, a timeout after accept). The cost is real, never a
    /// fabricated zero.
    RealAttempt,
    /// A semantic-cache hit: no upstream call ran this turn
    /// (`upstream_attempts` is 0), so the reused answer's cost was already paid
    /// once by the turn that produced it.
    CacheReuse,
    /// The priced usage came from a local estimate — the degraded policy, or a
    /// client-cancel estimate — not an upstream report.
    Estimate,
    /// `upstream_cost_minor` is NULL: the price carried no `upstream` block, a
    /// swept turn had no price to price from, or the row predates the column.
    /// The platform's cost is untracked, not zero.
    #[default]
    Missing,
    /// Reserved: a later pass reconciled this row's figure against the
    /// provider's own bill (`oxsum.upstream_bills`, at (channel, day) grain).
    /// No writer sets it yet; the value reserves the spelling so an allocation
    /// backfill never has to invent one.
    ProviderReconciled,
}

impl CostBasis {
    /// The spelling `usage_records.cost_basis` stores.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::RealAttempt => "real_attempt",
            Self::CacheReuse => "cache_reuse",
            Self::Estimate => "estimate",
            Self::Missing => "missing",
            Self::ProviderReconciled => "provider_reconciled",
        }
    }
}

/// One settled turn's row in `oxsum.usage_records`: the normalized record plus
/// the context of what charged it.
///
/// A row is written only by the path whose settlement landed — the turn itself,
/// or the sweeper for a timed-out hold — never for a settlement the ledger
/// refused, so `request_id` can be the primary key: a second writer can only be
/// the same turn replaying and is ignored.
#[derive(Debug, Clone)]
pub struct UsageRow {
    /// From `x-oxsum-request-id`.
    pub request_id: String,
    /// The organization whose ledger settled the turn, as its ledger tenant id.
    pub tenant_id: String,
    /// The key that paid, where the hold attributed one.
    pub key_id: Option<Uuid>,
    /// The mandate the turn's hold ran under (issue #262): the delegation the
    /// settled charge attributes to on the bills page. `None` on an undelegated
    /// turn. The mandate's committed spend is summed from the ledger, not here.
    pub mandate_id: Option<Uuid>,
    /// What the turn was priced by, copied from the settlement record.
    pub model: String,
    /// The channel the turn served through, by name.
    pub channel: String,
    /// The price book version the settlement priced against.
    pub price_version: i64,
    /// How the turn was priced, the settlement record's kind.
    pub kind: SettlementKind,
    /// The settlement entry's id: derived from the hold's key, so it is known
    /// before the write answers.
    pub entry_id: Uuid,
    /// How the turn ended — [`SettlementKind::status`]'s spelling (issue #233):
    /// `settled` for every settled outcome including the anomalous kinds,
    /// `errored` for the turns that served nothing after their hold, `refused`
    /// for the requests admission turned away before a hold.
    pub status: String,
    /// Why the turn refused or errored, when it did — the words the answer
    /// already carried, so the billing page can show a terminal cause instead
    /// of leaving it in server logs (issue #233).
    pub failure_reason: Option<String>,
    /// The normalized usage — what the settlement billed.
    pub usage: UsageRecord,
    /// Who counted the billed counts (issue #230): the provider's own report
    /// when it made one, the local estimate when it did not, `None` on a
    /// refusal or a sweep that counts nothing. The row's `provider_*`/`local_*`
    /// columns keep the two apart — `kind` says *that* an estimate happened,
    /// the columns say *which* figures it produced. A degraded settle counts
    /// only the input side, so `local` may carry a `None` output: NULL means
    /// "not counted", never a silently-zero bill.
    pub counts: CountsProvenance,
    /// What the settlement charged and what it had frozen, in minor units.
    pub charged_minor: i64,
    /// The hold's upper bound, in minor units, before settlement adjusted it.
    pub freeze_minor: i64,
    /// What the channel's `upstream` prices made of the same usage — the
    /// platform's cost for the turn (roadmap P1-6, issue #112). `None` means
    /// untracked, not zero: a price with no `upstream` block, a swept turn
    /// whose watch row carries no price, or history from before the column.
    pub upstream_cost_minor: Option<i64>,
    /// How the `upstream_cost_minor` figure was derived (issue #604): a real
    /// attempt's report, a cache hit, a local estimate, or untracked. Kept
    /// beside the figure so a cost-allocation pass never has to infer it from
    /// `kind`.
    pub cost_basis: CostBasis,
    /// How many upstream calls the turn made (issue #168): above 1 means it
    /// failed over between channels under the one hold, or waited out a
    /// bounded `Retry-After` on a lone channel's 429.
    pub upstream_attempts: i64,
}

// `day` serializes as a bare `YYYY-MM-DD` — the contract's `format: date`.
time::serde::format_description!(usage_day, Date, "[year]-[month]-[day]");

/// One daily rollup row of `oxsum.usage_daily` — what the usage dashboard sums
/// into its chart and table.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageDay {
    /// The settlement entries' `booking_date` these turns were booked under.
    #[serde(with = "usage_day")]
    pub day: time::Date,
    /// The key that paid for these turns; `None` is the shared unattributed
    /// usage (session settles) every member may see.
    pub key_id: Option<Uuid>,
    /// The channel the day's turns served through, by name.
    pub channel: String,
    /// The model the day's turns were priced by.
    pub model: String,
    /// The settled turns the row sums.
    pub turns: i64,
    /// Token sums over the turns, the normalized record's same four counts.
    pub input_tokens: i64,
    /// Completion-side tokens, including the reasoning subset.
    pub output_tokens: i64,
    /// The part of `input_tokens` that hit a provider cache.
    pub cached_tokens: i64,
    /// The part of `output_tokens` that is model reasoning.
    pub reasoning_tokens: i64,
    /// What the turns charged, in minor units.
    pub charged_minor: i64,
}

/// What one `(channel, model)` pair charged against what upstream cost it, as the
/// margin view answers it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Margin {
    /// The channel the pair served through, by name.
    pub channel: String,
    /// The model the turns were priced by.
    pub model: String,
    /// The settled turns the row sums.
    pub turns: i64,
    /// What the organizations were charged, in minor units.
    pub charged_minor: i64,
    /// What the channel's `upstream` prices made of the same usage, over the
    /// turns that track it. `chargedMinor` minus this is the margin, computed
    /// at the edge rather than stored.
    pub upstream_cost_minor: i64,
    /// What the provider actually billed this channel, summed across every
    /// `(channel, day)` bill row the `upstream-bill-sync` pass has written —
    /// channel-scoped, so the same value repeats on each of that channel's
    /// model rows (issue #283). `None` when the pass has never billed the
    /// channel: a null is "no provider answer", not "the provider billed zero".
    /// Sum only distinct channel values — a naive column total double-counts.
    pub provider_billed_minor: Option<i64>,
    /// Settled turns with no upstream cost recorded — an untracked price, a
    /// swept hold, or history.
    pub untracked_turns: i64,
}
