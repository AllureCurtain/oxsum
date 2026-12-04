//! Rules for billing.

use super::prices::{BillingMode, PriceSet, UpstreamPrices};
use super::usage::BillLine;
use super::{MediaPricing, PER_MILLION, estimation};
use crate::error::WalletError;
use crate::usage::UsageRecord;
use serde::{Deserialize, Serialize};

/// The conditions a request must satisfy for a rule's set to price it. Every
/// present field must hold; the count of present fields is the rule's
/// specificity, and the most specific matching rule wins.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RuleMatch {
    /// Matches when the caller asked for this service tier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    /// Matches when the turn's input reaches this count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_input_tokens: Option<i64>,
    /// Matches when the turn's input stays under this count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_input_tokens: Option<i64>,
}

impl RuleMatch {
    /// The match's specificity: how many conditions it carries.
    fn specificity(&self) -> usize {
        usize::from(self.service_tier.is_some())
            + usize::from(self.min_input_tokens.is_some())
            + usize::from(self.max_input_tokens.is_some())
    }

    /// Checks the conditions themselves: at least one must exist — a rule that
    /// always matches is the base price wearing a costume — and a token window
    /// must not be empty.
    fn validate(&self) -> Result<(), String> {
        if self.specificity() == 0 {
            return Err("a price rule needs at least one condition".into());
        }
        if self.service_tier.as_deref().is_some_and(str::is_empty) {
            return Err("a rule's serviceTier cannot be empty".into());
        }
        if let (Some(min), Some(max)) = (self.min_input_tokens, self.max_input_tokens)
            && min > max
        {
            return Err("a rule's minInputTokens cannot exceed its maxInputTokens".into());
        }
        if self.min_input_tokens.is_some_and(|bound| bound < 0)
            || self.max_input_tokens.is_some_and(|bound| bound < 0)
        {
            return Err("a rule's token bounds cannot be negative".into());
        }
        Ok(())
    }

    /// Whether this usage satisfies every condition present.
    fn matches(&self, usage: &UsageRecord) -> bool {
        self.service_tier
            .as_ref()
            .is_none_or(|tier| usage.service_tier.as_ref() == Some(tier))
            && self
                .min_input_tokens
                .is_none_or(|bound| usage.input_tokens >= bound)
            && self
                .max_input_tokens
                .is_none_or(|bound| usage.input_tokens <= bound)
    }

    /// Whether a request asking for `service_tier` could match at all. The
    /// token bounds are not knowable before the turn runs, so they never
    /// disqualify — a freeze that prices the dearest possible tier must keep
    /// every rule they do not exclude.
    fn could_match(&self, service_tier: Option<&str>) -> bool {
        self.service_tier
            .as_deref()
            .is_none_or(|tier| Some(tier) == service_tier)
    }

    /// Whether some request could satisfy both matches at once: compatible
    /// tiers and intersecting token windows.
    fn overlaps(&self, other: &Self) -> bool {
        if self.service_tier.is_some()
            && other.service_tier.is_some()
            && self.service_tier != other.service_tier
        {
            return false;
        }
        let low = [self.min_input_tokens, other.min_input_tokens]
            .into_iter()
            .flatten()
            .max();
        let high = [self.max_input_tokens, other.max_input_tokens]
            .into_iter()
            .flatten()
            .min();
        low.zip(high).is_none_or(|(low, high)| low <= high)
    }
}

/// A conditional price: when the request matches, the rule's set replaces the
/// whole base set — never a field-level diff (docs/decisions.md, "Pricing").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PriceRule {
    /// The conditions, spelled `match` on the wire.
    #[serde(rename = "match")]
    pub cond: RuleMatch,
    /// The price set that takes over when `match` holds.
    pub price: PriceSet,
}

/// One model's price: the base set every request pays, the mode it applies to,
/// and the conditional rules that may swap the set in whole.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Price {
    /// Minor units per million input tokens. Zero is a model that is free to prompt.
    pub input_price_per_million: i64,
    /// Minor units per million output tokens. Zero on the input-only modes:
    /// embeddings and rerank bill no output side (issue #170).
    #[serde(default)]
    pub output_price_per_million: i64,
    /// The most output the model can produce. A request asking for more, or for nothing, gets this.
    /// Zero on the input-only modes, which have no output ceiling.
    #[serde(default)]
    pub max_output_tokens: i64,
    /// Minor units per million cached input tokens, when the cached part prices
    /// differently from fresh input.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read_price_per_million: Option<i64>,
    /// Minor units per million tokens written into the 5-minute provider cache tier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write_5m_price_per_million: Option<i64>,
    /// Minor units per million tokens written into the 1-hour provider cache tier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write_1h_price_per_million: Option<i64>,
    /// Minor units per million reasoning tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_price_per_million: Option<i64>,
    /// A flat amount in minor units, charged once per billed request on top of
    /// the token lines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_per_request: Option<i64>,
    /// What upstream charges for the same usage.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream: Option<UpstreamPrices>,
    /// The billing mode: which surface serves the model and what its usage
    /// counts mean. `chat` prices both token sides; `embeddings` and `rerank`
    /// price the input side only (issue #170).
    #[serde(default)]
    pub mode: BillingMode,
    /// Explicit modality consent and the provider's conservative input context bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaPricing>,
    /// The conditional price sets, resolved most-specific-wins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<PriceRule>,
}

/// A turn's charge decomposed: the priced lines and the rule whose set priced
/// them. [`ItemizedCharge::total_minor`] is one ceiling over the lines'
/// combined numerator — one rounding per turn, not per line, so the user never
/// pays a fraction of a minor unit per line.
#[derive(Debug)]
pub struct ItemizedCharge {
    /// The lines the settlement description writes.
    pub lines: Vec<BillLine>,
    /// The match that chose the set, when a conditional rule priced the turn.
    pub matched_rule: Option<RuleMatch>,
}

impl ItemizedCharge {
    /// The lines' summed cost before the division — what `total_minor` and the
    /// discount variant divide once.
    fn numerator(&self) -> Result<i128, WalletError> {
        self.lines.iter().try_fold(0_i128, |sum, line| {
            if line.units < 0 || line.price_per_m < 0 {
                return Err(WalletError::InvalidInput("negative bill line".into()));
            }
            sum.checked_add(i128::from(line.units) * i128::from(line.price_per_m))
                .ok_or_else(Self::overflow)
        })
    }

    fn overflow() -> WalletError {
        WalletError::InvalidInput("the amount does not fit in 64 bits".into())
    }

    /// The charge the lines sum to, ceiling-divided as one amount.
    ///
    /// # Errors
    ///
    /// Refuses a total that does not fit in 64 bits.
    pub fn total_minor(&self) -> Result<i64, WalletError> {
        Self::ceiling(self.numerator()?, i128::from(PER_MILLION))
    }

    /// The charge after an organization discount (issue #158): the single most
    /// favorable applicable discount, taken off the priced sum — the numerator
    /// scaled by `100 - percent` before the one ceiling division, the same rule
    /// `verify_charge`'s v4 recompute applies. `percent` is 1..=100 — a
    /// `pricing_discounts` check constrains it — and 100 settles at zero.
    ///
    /// # Errors
    ///
    /// Refuses a percent outside 1..=100 or a total that does not fit in 64 bits.
    pub fn discounted_minor(&self, percent: i64) -> Result<i64, WalletError> {
        if !(1..=100).contains(&percent) {
            return Err(WalletError::InvalidInput(
                "a discount percent is 1..=100".into(),
            ));
        }
        Self::ceiling(
            self.numerator()?
                .checked_mul(i128::from(100 - percent))
                .ok_or_else(Self::overflow)?,
            i128::from(PER_MILLION) * 100,
        )
    }

    /// Discount and cap before narrowing to i64, so a hostile report cannot strand a hold.
    pub(crate) fn capped_minor(
        &self,
        discount: i64,
        ceiling: i64,
    ) -> Result<(i64, bool), WalletError> {
        if !(0..=100).contains(&discount) || ceiling < 0 {
            return Err(Self::overflow());
        }
        let numerator = self
            .numerator()?
            .checked_mul(i128::from(100 - discount))
            .ok_or_else(Self::overflow)?;
        let divisor = i128::from(PER_MILLION) * 100;
        let amount = numerator / divisor + i128::from(numerator % divisor != 0);
        Ok((
            i64::try_from(amount.min(i128::from(ceiling))).map_err(|_| Self::overflow())?,
            amount > i128::from(ceiling),
        ))
    }
    /// One ceiling division, by hand: both sides are non-negative, and
    /// `i128::div_ceil` is still unstable.
    fn ceiling(numerator: i128, denominator: i128) -> Result<i64, WalletError> {
        let minor = numerator / denominator + i128::from(numerator % denominator != 0);
        i64::try_from(minor).map_err(|_| Self::overflow())
    }
}

impl Price {
    /// The base set: the part of this price a matching rule replaces.
    pub(super) fn set(&self) -> PriceSet {
        PriceSet {
            input_price_per_million: self.input_price_per_million,
            output_price_per_million: self.output_price_per_million,
            max_output_tokens: self.max_output_tokens,
            cache_read_price_per_million: self.cache_read_price_per_million,
            cache_write_5m_price_per_million: self.cache_write_5m_price_per_million,
            cache_write_1h_price_per_million: self.cache_write_1h_price_per_million,
            reasoning_price_per_million: self.reasoning_price_per_million,
            cost_per_request: self.cost_per_request,
            upstream: self.upstream.clone(),
        }
    }

    /// Checks the parts of a price that no arithmetic downstream can repair:
    /// the base set's sanity, every rule's match and set, the mode's own field
    /// rules — a `chat` set needs a positive output ceiling and the input-only
    /// modes carry no output rate or ceiling at all — and that no two rules
    /// could match the same request at the same specificity — an ambiguous
    /// price book is refused when it is written, not discovered at a bill.
    ///
    /// # Errors
    ///
    /// Names the field when a rate is negative, the output ceiling does not
    /// fit the mode, a rule is malformed, or two rules overlap ambiguously.
    pub fn validate(&self) -> Result<(), String> {
        self.set().validate()?;
        if let Some(media) = &self.media {
            media.validate()?;
        }
        for rule in &self.rules {
            rule.cond.validate()?;
            rule.price.validate()?;
        }
        let mode_error = |set: &PriceSet| match self.mode {
            BillingMode::Chat if set.max_output_tokens <= 0 => {
                Some("a chat price needs a positive maxOutputTokens".to_owned())
            }
            BillingMode::Embeddings | BillingMode::Rerank
                if set.output_price_per_million != 0 || set.max_output_tokens != 0 =>
            {
                Some(
                    "an embeddings or rerank price has no output side: outputPricePerMillion and \
                     maxOutputTokens are absent or zero"
                        .to_owned(),
                )
            }
            BillingMode::Event if set.max_output_tokens != 0 => Some(
                "an event price is never forwarded: maxOutputTokens is absent or zero".to_owned(),
            ),
            _ => None,
        };
        if let Some(error) = mode_error(&self.set()) {
            return Err(error);
        }
        for rule in &self.rules {
            if let Some(error) = mode_error(&rule.price) {
                return Err(error);
            }
        }
        for (index, rule) in self.rules.iter().enumerate() {
            for other in &self.rules[index + 1..] {
                if rule.cond.specificity() == other.cond.specificity()
                    && rule.cond.overlaps(&other.cond)
                {
                    return Err(
                        "two rules could match the same request at the same specificity".into(),
                    );
                }
            }
        }
        Ok(())
    }

    /// The output upper bound for one request: what the caller asked for, or the model's ceiling,
    /// and never more than the ceiling — the freeze is only a promise if upstream cannot exceed it.
    /// An input-only mode has no output side: the bound is zero.
    ///
    /// # Errors
    ///
    /// Refuses a `max_tokens` of zero or less; the caller asked for a completion it cannot get.
    pub fn output_upper_bound(&self, asked: Option<i64>) -> Result<i64, WalletError> {
        if !self.mode.meters_output() {
            return Ok(0);
        }
        let asked = asked.unwrap_or(self.max_output_tokens);
        if asked <= 0 {
            return Err(WalletError::InvalidInput(
                "max_tokens must be positive".into(),
            ));
        }
        Ok(asked.min(self.max_output_tokens))
    }

    /// The most this request could cost: the input and output upper bounds
    /// priced at the dearest rate any candidate set bills them at, plus the
    /// highest flat fee, rounded up to the minor unit.
    ///
    /// A candidate is the base set plus every rule the caller's declared
    /// `service_tier` does not already disqualify — token bounds cannot be
    /// known before the turn runs, so a rule they do not exclude stays a
    /// candidate and the freeze covers its price (docs/decisions.md: the hold
    /// prices the highest applicable tier).
    ///
    /// # Errors
    ///
    /// Refuses a `max_tokens` of zero or less, and an amount that does not fit in 64 bits.
    pub fn freeze_minor(
        &self,
        texts: &[&str],
        asked_output: Option<i64>,
        service_tier: Option<&str>,
    ) -> Result<i64, WalletError> {
        self.bound(
            estimation::input_upper_bound(texts),
            asked_output,
            service_tier,
        )
    }

    /// The same upper bound for a declared token shape — what `estimate-price`
    /// answers without a request ever running.
    ///
    /// The arithmetic is `freeze_minor`'s own: the input count stands in for the
    /// text upper bound, so the estimate is exactly what the gateway would freeze
    /// for a request that spent this shape, and a real settle never exceeds it.
    ///
    /// # Errors
    ///
    /// Refuses a negative input, a non-positive or overflowing output, and an
    /// amount that does not fit in 64 bits.
    pub fn estimate_minor(
        &self,
        input_tokens: i64,
        asked_output: Option<i64>,
        service_tier: Option<&str>,
    ) -> Result<i64, WalletError> {
        if input_tokens < 0 {
            return Err(WalletError::InvalidInput(
                "inputTokens must be zero or more".into(),
            ));
        }
        self.bound(input_tokens, asked_output, service_tier)
    }

    /// Dearest-candidate arithmetic behind `freeze_minor` and `estimate_minor`:
    /// the dearest rate any still-applicable set bills each side at, the highest
    /// flat fee, and `asked` clamped to the widest output ceiling.
    pub(super) fn bound(
        &self,
        input: i64,
        asked_output: Option<i64>,
        service_tier: Option<&str>,
    ) -> Result<i64, WalletError> {
        let base = self.set();
        let candidates = std::iter::once(&base).chain(
            self.rules
                .iter()
                .filter(|rule| rule.cond.could_match(service_tier))
                .map(|rule| &rule.price),
        );
        let (mut input_rate, mut output_rate, mut flat, mut ceiling) = (0_i64, 0_i64, 0_i64, 0_i64);
        for set in candidates {
            input_rate = input_rate.max(set.input_ceiling());
            output_rate = output_rate.max(set.output_ceiling());
            flat = flat.max(set.cost_per_request.unwrap_or(0));
            ceiling = ceiling.max(set.max_output_tokens);
        }
        // The input-only modes have no output side: nothing is asked and
        // nothing is priced there (issue #170).
        let output = if self.mode.meters_output() {
            let asked = asked_output.unwrap_or(ceiling);
            if asked <= 0 {
                return Err(WalletError::InvalidInput(
                    "max_tokens must be positive".into(),
                ));
            }
            asked.min(ceiling)
        } else {
            0
        };
        // i128 so the multiplication cannot overflow before the division brings it back down.
        let numerator = i128::from(input) * i128::from(input_rate)
            + i128::from(output) * i128::from(output_rate)
            + i128::from(flat) * i128::from(PER_MILLION);
        let per_million = i128::from(PER_MILLION);
        let minor = (numerator + per_million - 1) / per_million;
        i64::try_from(minor)
            .map_err(|_| WalletError::InvalidInput("the amount does not fit in 64 bits".into()))
    }

    /// The set that bills this usage, and the rule that chose it — the most
    /// specific match, which [`validate`](Self::validate) guarantees is unique.
    pub(crate) fn resolve(&self, usage: &UsageRecord) -> (PriceSet, Option<RuleMatch>) {
        let best = self
            .rules
            .iter()
            .filter(|rule| rule.cond.matches(usage))
            .max_by_key(|rule| rule.cond.specificity());
        match best {
            Some(rule) => (rule.price.clone(), Some(rule.cond.clone())),
            None => (self.set(), None),
        }
    }

    /// The lines a settlement decomposes the charge into, under the set the
    /// usage matched, and the rule that chose it when one did.
    ///
    /// # Errors
    ///
    /// Refuses usage that violates its own invariants — a record the verifier
    /// could never confirm must not be written in the first place.
    pub fn itemize(
        &self,
        usage: &UsageRecord,
        billable: bool,
    ) -> Result<ItemizedCharge, WalletError> {
        usage.validate()?;
        let (set, rule) = self.resolve(usage);
        Ok(ItemizedCharge {
            lines: set.lines(usage, billable),
            matched_rule: rule,
        })
    }

    /// What upstream billed the platform for the same turn: the set the turn
    /// priced under resolves the same way — a matched rule's `upstream` block
    /// wins with it — and the usage prices at upstream's rates. `None` when
    /// that set carries no `upstream` block: untracked, not zero.
    ///
    /// # Errors
    ///
    /// [`WalletError::InvalidInput`] when the usage is invalid or the total
    /// does not fit in 64 bits.
    pub fn upstream_cost(
        &self,
        usage: &UsageRecord,
        billable: bool,
    ) -> Result<Option<i64>, WalletError> {
        usage.validate()?;
        let (set, _) = self.resolve(usage);
        set.upstream_minor(usage, billable)
    }

    /// The metered dimensions no price set can cover, named: the counts that sit
    /// outside both sides' totals — tool calls and the media tokens — and a
    /// foreign event kind. A turn carrying any of them settles `unpriced`: the
    /// part the book *can* bill is charged and the rest is the platform's
    /// recorded loss, never zero billed nor folded into a rate the dimension
    /// does not belong to (fail-closed, docs/decisions.md).
    ///
    /// `serviceTier` is not here: rules may match on it, so it is priced input,
    /// not usage. `usage_details` is not either: it is the record's data escape
    /// hatch, not a metered dimension — an adapter that learns to read a new
    /// count names it a column, which is what makes it priceable or flagged.
    #[must_use]
    pub fn unpriced_dimensions(&self, usage: &UsageRecord) -> Vec<&'static str> {
        let mut unpriced = Vec::new();
        let media_input_in_total = usage
            .image_input_tokens
            .checked_add(usage.audio_input_tokens)
            .is_some_and(|count| count <= usage.input_tokens);
        let media_output_in_total = usage
            .image_output_tokens
            .checked_add(usage.audio_output_tokens)
            .is_some_and(|count| count <= usage.output_tokens);
        for (name, count) in [
            ("toolCalls", usage.tool_calls),
            ("imageInputTokens", usage.image_input_tokens),
            ("audioInputTokens", usage.audio_input_tokens),
            ("videoInputTokens", usage.video_input_tokens),
            ("imageOutputTokens", usage.image_output_tokens),
            ("audioOutputTokens", usage.audio_output_tokens),
        ] {
            let included = match name {
                "imageInputTokens" | "audioInputTokens" => media_input_in_total,
                "imageOutputTokens" | "audioOutputTokens" => media_output_in_total,
                _ => false,
            };
            if count > 0 && !(included && self.media.as_ref().is_some_and(|m| m.prices(name))) {
                unpriced.push(name);
            }
        }
        // The input-only modes have no output rate, so an output report on an
        // embeddings or rerank turn is a dimension the book cannot bill —
        // flagged, never billed at zero (issue #170).
        if !self.mode.meters_output() {
            for (name, count) in [
                ("outputTokens", usage.output_tokens),
                ("reasoningTokens", usage.reasoning_tokens),
            ] {
                if count > 0 {
                    unpriced.push(name);
                }
            }
        }
        // On an `event` price the eventType is what is being billed, not a
        // foreign dimension; on every gateway-served mode it is one (issue #172).
        if self.mode != BillingMode::Event && usage.event_type.is_some() {
            unpriced.push("eventType");
        }
        unpriced
    }
}
