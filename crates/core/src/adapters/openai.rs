//! OpenAI-shaped usage adapters (chat, responses, embeddings, rerank, media).

use serde_json::Value;

use super::{OPENAI, UsageAdapter};
use crate::usage::UsageRecord;

/// Native media requires complete token totals; per-second and binary responses are not token reports.
pub(super) struct OpenAiMedia;
impl UsageAdapter for OpenAiMedia {
    fn protocol(&self) -> &'static str {
        OPENAI
    }
    fn upstream_path(&self) -> &'static str {
        "images/generations"
    }
    fn usage(&self, body: &Value) -> Option<UsageRecord> {
        let usage = body.get("usage")?;
        let input = usage.get("input_tokens")?.as_i64()?;
        let output = usage.get("output_tokens")?.as_i64()?;
        if !(0..=1_000_000_000).contains(&input) || !(0..=1_000_000_000).contains(&output) {
            return None;
        }
        if let Some(total) = usage.get("total_tokens")
            && total.as_i64()? != input.checked_add(output)?
        {
            return None;
        }
        let record = OpenAiResponses.usage(body)?;
        record.validate().ok()?;
        Some(record)
    }
    fn answer_text(&self, body: &Value) -> String {
        body.get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }
    fn ends_stream(&self, _: &str) -> bool {
        false
    }
    fn closing_frame(&self) -> &'static [u8] {
        b""
    }
}

/// The OpenAI chat-completions protocol — and the OpenAI-compatible providers that
/// speak it (DeepSeek, Groq and friends).
pub(super) struct OpenAiChat;

impl UsageAdapter for OpenAiChat {
    fn protocol(&self) -> &'static str {
        OPENAI
    }

    fn upstream_path(&self) -> &'static str {
        "chat/completions"
    }

    /// `usage.prompt_tokens` already includes the cached subset and
    /// `usage.completion_tokens` the reasoning subset, so the details objects only
    /// fill columns — never add. The audio counts land in their own columns the
    /// same way: they sit inside the side's total, and the price book's
    /// fail-closed check flags them `unpriced` until a set prices them
    /// (issue #110). The usage object itself is kept verbatim as `provider_raw`
    /// for the reconciliation window; it never reaches a ledger description.
    ///
    /// The OpenAI-compatible providers drift on the report's spelling (issue
    /// #441). This adapter tolerates what `~/dev/projects/references/portkey`
    /// shows across the shape:
    ///
    /// - **Top-level subsets.** sglang and vLLM report `reasoning_tokens` at the
    ///   top level instead of inside `completion_tokens_details` (bifrost's
    ///   `NormalizeReasoningTokens` exists for exactly this); DeepSeek spells
    ///   the cached count `prompt_cache_hit_tokens` and some providers use
    ///   `cached_tokens` directly on `usage` — the nested spelling wins, the
    ///   alias fills only when the nested one is absent.
    /// - **One side plus the total.** A streamed `usage` carrying only
    ///   `total_tokens` and one side derives the missing side as `total −
    ///   present`, clamped at 0 — the difference between a report that can
    ///   price input against output and one that cannot. `total_tokens` alone
    ///   with neither side stays no-report: it names a sum, not a split.
    fn usage(&self, body: &Value) -> Option<UsageRecord> {
        let usage = body.get("usage")?;
        let count = |field: &str| usage.get(field).and_then(Value::as_i64);
        let nested = |object: &str, field: &str| {
            usage
                .get(object)
                .and_then(|details| details.get(field))
                .and_then(Value::as_i64)
        };
        // The sides: the canonical fields first, the derived half second — a
        // report carrying `total_tokens` and one side has the other as the
        // remainder. A report of `total_tokens` alone names a sum it cannot
        // split and stays no-report, like a usage object with no counts at all.
        let total = count("total_tokens");
        let mut input = count("prompt_tokens");
        let mut output = count("completion_tokens");
        if input.is_none()
            && output.is_some()
            && let Some(total) = total
        {
            input = Some((total - output.unwrap_or(0)).max(0));
        }
        if output.is_none()
            && input.is_some()
            && let Some(total) = total
        {
            output = Some((total - input.unwrap_or(0)).max(0));
        }
        if input.is_none() && output.is_none() {
            return None;
        }
        // A nested subset wins its column; the top-level spellings fill only
        // when the nested object names nothing — sglang's `reasoning_tokens`,
        // DeepSeek's `prompt_cache_hit_tokens`, and the bare `cached_tokens`
        // some providers flatten upward.
        let cached = nested("prompt_tokens_details", "cached_tokens")
            .or_else(|| count("prompt_cache_hit_tokens"))
            .or_else(|| count("cached_tokens"))
            .unwrap_or(0);
        let reasoning = nested("completion_tokens_details", "reasoning_tokens")
            .or_else(|| count("reasoning_tokens"))
            .unwrap_or(0);
        let record = UsageRecord {
            input_tokens: input.unwrap_or(0),
            output_tokens: output.unwrap_or(0),
            cached_tokens: cached,
            audio_input_tokens: nested("prompt_tokens_details", "audio_tokens").unwrap_or(0),
            reasoning_tokens: reasoning,
            audio_output_tokens: nested("completion_tokens_details", "audio_tokens").unwrap_or(0),
            usage_details: Some(serde_json::json!({"provider_raw": usage.clone()})),
            ..UsageRecord::default()
        }
        .clamped();
        record.validate().ok()?;
        Some(record)
    }

    /// A streamed chunk carries its delta under `choices[].delta`, a whole
    /// body its message under `choices[].message`; the estimate needs whichever
    /// text the payload happens to carry.
    fn answer_text(&self, body: &Value) -> String {
        body.get("choices")
            .and_then(Value::as_array)
            .map(|choices| {
                choices
                    .iter()
                    .filter_map(|choice| {
                        choice
                            .get("delta")
                            .or_else(|| choice.get("message"))
                            .and_then(|message| message.get("content"))
                            .and_then(Value::as_str)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn ends_stream(&self, payload: &str) -> bool {
        payload == "[DONE]"
    }

    fn closing_frame(&self) -> &'static [u8] {
        b"data: [DONE]\n\n"
    }
}

/// The OpenAI Responses API (issue #495): `/v1/responses`, the successor wire the
/// newer OpenAI SDKs default to. The surface serves the same `openai` channels —
/// the Bearer credential and the error shape are the same protocol — but calls
/// upstream at `responses` rather than `chat/completions`, so the usage dialect
/// differs enough to want its own adapter:
///
/// - A whole answer reports `usage.input_tokens` / `usage.output_tokens` (the
///   Responses spellings of `prompt_tokens`/`completion_tokens`), with
///   `input_tokens_details.cached_tokens` and
///   `output_tokens_details.reasoning_tokens` the subsets. The report carries
///   both sides or is no report — there is no `total_tokens`-only derivation to
///   mirror, because a Responses body always reports the split.
/// - On a stream, `response.completed` (or `response.failed` /
///   `response.incomplete`) carries the finished `response` object with the
///   same usage block; the delta events (`response.output_text.delta`) carry
///   their text under `delta`, and a `response.output_item.done` item carries
///   structured output that counts toward the estimate.
/// - There is no `[DONE]`: the terminal event is `response.completed`,
///   `response.failed` or `response.incomplete`, so `ends_stream` reads the
///   event type and `closing_frame` stays empty — like Gemini, upstream's own
///   close is the close.
pub(super) struct OpenAiResponses;

impl UsageAdapter for OpenAiResponses {
    fn protocol(&self) -> &'static str {
        OPENAI
    }

    fn upstream_path(&self) -> &'static str {
        "responses"
    }

    /// Reads `usage` off a whole body or off the `response` object a terminal
    /// stream event carries — the report sits at the same place either way.
    /// `input_tokens` already includes the cached subset and `output_tokens`
    /// the reasoning subset, matching the record's invariants.
    fn usage(&self, body: &Value) -> Option<UsageRecord> {
        let usage = body
            .get("usage")
            .or_else(|| body.get("response").and_then(|r| r.get("usage")))?;
        let count = |field: &str| usage.get(field).and_then(Value::as_i64);
        let nested = |object: &str, field: &str| {
            usage
                .get(object)
                .and_then(|details| details.get(field))
                .and_then(Value::as_i64)
        };
        let input = count("input_tokens");
        let output = count("output_tokens");
        // A Responses report always names both sides; one that names neither is
        // no report, never a guessed split.
        if input.is_none() && output.is_none() {
            return None;
        }
        let record = UsageRecord {
            input_tokens: input.unwrap_or(0),
            output_tokens: output.unwrap_or(0),
            cached_tokens: nested("input_tokens_details", "cached_tokens").unwrap_or(0),
            reasoning_tokens: nested("output_tokens_details", "reasoning_tokens").unwrap_or(0),
            audio_input_tokens: nested("input_tokens_details", "audio_tokens").unwrap_or(0),
            audio_output_tokens: nested("output_tokens_details", "audio_tokens").unwrap_or(0),
            usage_details: Some(serde_json::json!({"provider_raw": usage.clone()})),
            ..UsageRecord::default()
        }
        .clamped();
        record.validate().ok()?;
        Some(record)
    }

    /// The text one payload carries: a delta event's `delta`, or a whole
    /// body's — or a terminal event's `response.` — `output[]` items. An item
    /// of type `message` contributes its `content[].text` (`output_text`
    /// parts); a `function_call`/`reasoning` item contributes its serialized
    /// JSON, the computable bound for whatever it carried.
    fn answer_text(&self, body: &Value) -> String {
        if let Some(delta) = body.get("delta").and_then(Value::as_str) {
            return delta.to_owned();
        }
        let response = body.get("response").unwrap_or(body);
        response
            .get("output")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|item| {
                        if item.get("type").and_then(Value::as_str) == Some("message") {
                            item.get("content")
                                .and_then(Value::as_array)
                                .map(|parts| {
                                    parts
                                        .iter()
                                        .filter(|part| {
                                            part.get("type").and_then(Value::as_str)
                                                == Some("output_text")
                                        })
                                        .filter_map(|part| part.get("text").and_then(Value::as_str))
                                        .collect::<String>()
                                })
                                .unwrap_or_default()
                        } else {
                            String::new()
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `response.completed` ends a finished stream; `response.failed` and
    /// `response.incomplete` end one that stopped early. Either way upstream
    /// has nothing more to say — and all three carry the final usage.
    fn ends_stream(&self, payload: &str) -> bool {
        let Ok(value) = serde_json::from_str::<Value>(payload) else {
            return false;
        };
        matches!(
            value.get("type").and_then(Value::as_str),
            Some("response.completed" | "response.failed" | "response.incomplete")
        )
    }

    /// Nothing to synthesize: the Responses stream's own terminal event is the
    /// close, and there is no `[DONE]` sentinel to imitate.
    fn closing_frame(&self) -> &'static [u8] {
        b""
    }
}

/// The OpenAI embeddings endpoint (issue #170): the same protocol as chat —
/// Bearer credential, OpenAI-shaped errors — metered on input alone. Its usage
/// report is `usage.prompt_tokens`; `total_tokens` stands in when the prompt
/// count is absent, and the embeddings themselves are vectors, never answer
/// text, so a missing report settles estimated on the request's own bound.
pub(super) struct OpenAiEmbeddings;

impl UsageAdapter for OpenAiEmbeddings {
    fn protocol(&self) -> &'static str {
        OPENAI
    }

    fn upstream_path(&self) -> &'static str {
        "embeddings"
    }

    fn usage(&self, body: &Value) -> Option<UsageRecord> {
        let usage = body.get("usage")?;
        let input = usage
            .get("prompt_tokens")
            .or_else(|| usage.get("total_tokens"))
            .and_then(Value::as_i64)?;
        let record = UsageRecord {
            input_tokens: input,
            usage_details: Some(serde_json::json!({"provider_raw": usage.clone()})),
            ..UsageRecord::default()
        }
        .clamped();
        record.validate().ok()?;
        Some(record)
    }

    /// An embeddings answer is vectors, not text: nothing to estimate from.
    fn answer_text(&self, _body: &Value) -> String {
        String::new()
    }

    /// The surface never streams, so no payload ends one; the impls exist for
    /// the trait's shape, not the wire's.
    fn ends_stream(&self, payload: &str) -> bool {
        payload == "[DONE]"
    }

    fn closing_frame(&self) -> &'static [u8] {
        b"data: [DONE]\n\n"
    }
}

/// The OpenAI-compatible rerank endpoint (issue #170): Jina's and Cohere's
/// shared shape — `query` plus `documents`, ranked back with a
/// `usage.total_tokens` report that counts query and documents together as the
/// billed input.
pub(super) struct OpenAiRerank;

impl UsageAdapter for OpenAiRerank {
    fn protocol(&self) -> &'static str {
        OPENAI
    }

    fn upstream_path(&self) -> &'static str {
        "rerank"
    }

    fn usage(&self, body: &Value) -> Option<UsageRecord> {
        let usage = body.get("usage")?;
        let input = usage.get("total_tokens").and_then(Value::as_i64)?;
        let record = UsageRecord {
            input_tokens: input,
            usage_details: Some(serde_json::json!({"provider_raw": usage.clone()})),
            ..UsageRecord::default()
        }
        .clamped();
        record.validate().ok()?;
        Some(record)
    }

    /// A rerank answer is scores, not text: nothing to estimate from.
    fn answer_text(&self, _body: &Value) -> String {
        String::new()
    }

    fn ends_stream(&self, payload: &str) -> bool {
        payload == "[DONE]"
    }

    fn closing_frame(&self) -> &'static [u8] {
        b"data: [DONE]\n\n"
    }
}
