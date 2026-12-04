//! Prices for billing.
use super::PER_MILLION;
use super::usage::BillLine;
use crate::error::WalletError;
use crate::usage::UsageRecord;
use serde::{Deserialize, Serialize};

// ── prices ───────────────────────────────────────────────────────────────────

/// The billing mode a price applies to: what the usage record's counts mean.
/// The field is versioned with the price so a new mode is an addition, not a
/// reinterpretation of an old row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BillingMode {
    /// A chat-completion turn, priced on token usage both ways.
    #[default]
    Chat,
    /// An embeddings call: input tokens only, no output side (issue #170).
    Embeddings,
    /// A rerank call: the query plus documents tokenize as input (issue #170).
    Rerank,
    /// An external billable event a service reports on `/api/v1/metering`
    /// (issue #172): nothing is forwarded, so there is no output bound — the
    /// declared usage is the event's own units, in the billableCode's
    /// denomination, and an output side is still allowed when the service
    /// meters one.
    Event,
}

impl BillingMode {
    /// The spelling `channel_prices.mode` stores.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Embeddings => "embeddings",
            Self::Rerank => "rerank",
            Self::Event => "event",
        }
    }

    /// Reads a stored mode back; an unknown one is a price this build cannot
    /// apply, and the caller refuses it rather than guess.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "chat" => Some(Self::Chat),
            "embeddings" => Some(Self::Embeddings),
            "rerank" => Some(Self::Rerank),
            "event" => Some(Self::Event),
            _ => None,
        }
    }

    /// Whether the mode meters an output side: `chat` and `event` do, so the
    /// input-only modes freeze and bill with the output count at zero.
    #[must_use]
    pub fn meters_output(&self) -> bool {
        matches!(self, Self::Chat | Self::Event)
    }

    /// Whether the mode forwards a request and so needs a `maxOutputTokens`
    /// ceiling to bound it: only `chat` does. `event` usage is declared after
    /// the fact — a ceiling would bound nothing.
    #[must_use]
    pub fn needs_output_ceiling(&self) -> bool {
        matches!(self, Self::Chat)
    }
}

/// The upstream's side of the price: what the channel costs the deployment for
/// the same usage, in the same units as the customer price. Sparse — only the
/// dimensions upstream actually meters are written. The margin view and the
/// upstream-misbilling checks read it (roadmap P1-6); it never reaches an
/// organization's bill.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct UpstreamPrices {
    /// Minor units per million input tokens upstream charges.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_price_per_million: Option<i64>,
    /// Minor units per million output tokens upstream charges.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_price_per_million: Option<i64>,
    /// Minor units per million cached input tokens upstream charges.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read_price_per_million: Option<i64>,
    /// Minor units per million tokens written into upstream's 5-minute cache tier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write_5m_price_per_million: Option<i64>,
    /// Minor units per million tokens written into upstream's 1-hour cache tier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write_1h_price_per_million: Option<i64>,
    /// Minor units per million reasoning tokens upstream charges.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_price_per_million: Option<i64>,
    /// A flat minor-unit amount upstream charges per request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_per_request: Option<i64>,
}

impl UpstreamPrices {
    /// The non-negativity check every price is under.
    pub(super) fn validate(&self) -> Result<(), String> {
        for rate in [
            self.input_price_per_million,
            self.output_price_per_million,
            self.cache_read_price_per_million,
            self.cache_write_5m_price_per_million,
            self.cache_write_1h_price_per_million,
            self.reasoning_price_per_million,
            self.cost_per_request,
        ]
        .into_iter()
        .flatten()
        {
            if rate < 0 {
                return Err("upstream prices must be zero or more".into());
            }
        }
        Ok(())
    }
}

/// A whole price set: what a matched rule swaps in, and what the base price is
/// made of. The rates are minor units per million units; a dimension with no
/// rate is not free — it bills at its side's base rate and folds into the
/// `input` or `output` line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PriceSet {
    /// Minor units per million input tokens.
    pub input_price_per_million: i64,
    /// Minor units per million output tokens. Absent and zero on an input-only
    /// mode's set — there is no output side to price (issue #170).
    #[serde(default)]
    pub output_price_per_million: i64,
    /// The most output the model may produce; the ceiling `max_tokens` clamps to.
    /// Absent and zero on an input-only mode's set.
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
    /// Minor units per million reasoning tokens, when reasoning prices
    /// differently from ordinary output.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_price_per_million: Option<i64>,
    /// A flat amount in minor units, charged once per billed request on top of
    /// the token lines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_per_request: Option<i64>,
    /// What upstream charges for the same usage.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream: Option<UpstreamPrices>,
}

impl PriceSet {
    /// Checks the parts of a set that no arithmetic downstream can repair.
    pub(super) fn validate(&self) -> Result<(), String> {
        for rate in [
            Some(self.input_price_per_million),
            Some(self.output_price_per_million),
            self.cache_read_price_per_million,
            self.cache_write_5m_price_per_million,
            self.cache_write_1h_price_per_million,
            self.reasoning_price_per_million,
        ]
        .into_iter()
        .flatten()
        {
            if rate < 0 {
                return Err("prices must be zero or more minor units per million units".into());
            }
        }
        if self.max_output_tokens < 0 {
            return Err("maxOutputTokens cannot be negative".into());
        }
        // The flat fee rides a line whose rate is per million requests, so the
        // encode must still fit a minor unit count.
        if let Some(flat) = self.cost_per_request
            && !(0..=i64::MAX / PER_MILLION).contains(&flat)
        {
            return Err("costPerRequest must be a non-negative amount".into());
        }
        if let Some(upstream) = &self.upstream {
            upstream.validate()?;
        }
        Ok(())
    }

    /// The dearest rate a token on the input side can bill at: the base rate or
    /// a configured cache rate, whichever is largest. The freeze is only a
    /// promise when it covers the most expensive path.
    pub(super) fn input_ceiling(&self) -> i64 {
        self.input_price_per_million
            .max(self.cache_read_price_per_million.unwrap_or(0))
            .max(self.cache_write_5m_price_per_million.unwrap_or(0))
            .max(self.cache_write_1h_price_per_million.unwrap_or(0))
    }

    /// As [`input_ceiling`](Self::input_ceiling), for the output side.
    pub(super) fn output_ceiling(&self) -> i64 {
        self.output_price_per_million
            .max(self.reasoning_price_per_million.unwrap_or(0))
    }

    /// The lines a settlement decomposes into under this set: one per dimension
    /// the price actually prices, the rest folded into the side's base line —
    /// a cache dimension with no configured rate is billed at the input rate,
    /// which is what "no cache discount" means. `billable` is whether the
    /// request ran: a failed or swept turn owes no flat fee.
    pub(crate) fn lines(&self, usage: &UsageRecord, billable: bool) -> Vec<BillLine> {
        let mut input_units = usage.input_tokens;
        let mut lines = Vec::with_capacity(6);
        for (units, rate, item) in [
            (
                usage.cached_tokens,
                self.cache_read_price_per_million,
                "cache_read",
            ),
            (
                usage.cache_write_5m_tokens,
                self.cache_write_5m_price_per_million,
                "cache_write_5m",
            ),
            (
                usage.cache_write_1h_tokens,
                self.cache_write_1h_price_per_million,
                "cache_write_1h",
            ),
        ] {
            if let Some(rate) = rate.filter(|_| units > 0) {
                input_units -= units;
                lines.push(BillLine {
                    item: item.into(),
                    units,
                    price_per_m: rate,
                });
            }
        }
        let mut output_units = usage.output_tokens;
        let reasoning = (self.reasoning_price_per_million.is_some())
            .then_some(usage.reasoning_tokens)
            .filter(|units| *units > 0);
        if let Some(units) = reasoning {
            output_units -= units;
        }
        let mut result = Vec::with_capacity(lines.len() + 3);
        result.push(BillLine {
            item: "input".into(),
            units: input_units,
            price_per_m: self.input_price_per_million,
        });
        result.append(&mut lines);
        result.push(BillLine {
            item: "output".into(),
            units: output_units,
            price_per_m: self.output_price_per_million,
        });
        if let Some(units) = reasoning {
            result.push(BillLine {
                item: "reasoning".into(),
                units,
                price_per_m: self.reasoning_price_per_million.unwrap_or(0),
            });
        }
        if let Some(flat) = self.cost_per_request {
            result.push(BillLine {
                item: "request".into(),
                units: i64::from(billable),
                price_per_m: flat * PER_MILLION,
            });
        }
        result
    }

    /// What upstream's rates make of the same usage, in minor units — the
    /// platform's cost for the turn, beside what the customer was charged
    /// (roadmap P1-6, issue #112).
    ///
    /// The same convention the customer lines follow: a subset bills at its
    /// upstream rate when one is written, else folds into the side's upstream
    /// base rate; a side with no upstream base rate contributes nothing, and
    /// the upstream flat fee applies once on a billed turn. A set with no
    /// `upstream` block answers `None` — untracked, not zero, which is what
    /// `untrackedTurns` counts on the margin view. No freeze cap: the cap is a
    /// promise to the customer, not a ceiling on what upstream bills.
    ///
    /// # Errors
    ///
    /// [`WalletError::InvalidInput`] when the total does not fit in 64 bits.
    pub fn upstream_minor(
        &self,
        usage: &UsageRecord,
        billable: bool,
    ) -> Result<Option<i64>, WalletError> {
        let Some(upstream) = &self.upstream else {
            return Ok(None);
        };
        let mut numerator: i128 = 0;
        let mut input_units = usage.input_tokens;
        for (units, rate) in [
            (usage.cached_tokens, upstream.cache_read_price_per_million),
            (
                usage.cache_write_5m_tokens,
                upstream.cache_write_5m_price_per_million,
            ),
            (
                usage.cache_write_1h_tokens,
                upstream.cache_write_1h_price_per_million,
            ),
        ] {
            if let Some(rate) = rate.filter(|_| units > 0) {
                input_units -= units;
                numerator += i128::from(units) * i128::from(rate);
            }
        }
        numerator +=
            i128::from(input_units) * i128::from(upstream.input_price_per_million.unwrap_or(0));
        let mut output_units = usage.output_tokens;
        if let Some(rate) = upstream
            .reasoning_price_per_million
            .filter(|_| usage.reasoning_tokens > 0)
        {
            output_units -= usage.reasoning_tokens;
            numerator += i128::from(usage.reasoning_tokens) * i128::from(rate);
        }
        numerator +=
            i128::from(output_units) * i128::from(upstream.output_price_per_million.unwrap_or(0));
        if let Some(flat) = upstream.cost_per_request.filter(|_| billable) {
            numerator += i128::from(flat) * i128::from(PER_MILLION);
        }
        // Ceiling division, by hand, like `ItemizedCharge::total_minor`.
        let per_million = i128::from(PER_MILLION);
        let minor = (numerator + per_million - 1) / per_million;
        i64::try_from(minor)
            .map(Some)
            .map_err(|_| WalletError::InvalidInput("the amount does not fit in 64 bits".into()))
    }
}
