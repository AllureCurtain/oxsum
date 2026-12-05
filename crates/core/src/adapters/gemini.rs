//! Google Gemini generateContent usage adapter.

use serde_json::Value;

use super::{GEMINI, UsageAdapter};
use crate::usage::UsageRecord;

/// The Gemini `generateContent` protocol (issue #494): one usage object named
/// `usageMetadata`, on the whole body and again on the last chunk of a stream.
///
/// Gemini reports like OpenAI does, with its own field names: `promptTokenCount`
/// is the input side and *includes* `cachedContentTokenCount`;
/// `candidatesTokenCount` is the generated side and *excludes* the thinking
/// share, which `thoughtsTokenCount` reports separately — the record's own rule
/// (`output_tokens` includes the reasoning subset) folds it back in.
/// `toolUsePromptTokenCount` sits outside `promptTokenCount` on the API's own
/// accounting, so it is added into the billed input rather than left to vanish
/// into `provider_raw` — a turn that called a tool really spent those tokens.
/// Modality detail arrays (`promptTokensDetails` and friends) name audio
/// shares; they sit inside their side's total and land in the audio columns,
/// which an unpriced set flags `unpriced` like any other detail (issue #110).
///
/// A Gemini stream has no sentinel: the last event carries a candidate
/// `finishReason` and the socket close is the terminator, so `ends_stream`
/// reads that field and `closing_frame` is empty — there is no protocol close
/// to synthesize for the client.
pub(super) struct GeminiGenerate;

impl UsageAdapter for GeminiGenerate {
    fn protocol(&self) -> &'static str {
        GEMINI
    }

    /// The fixed half of the upstream path: the model and the action sit in
    /// the surface's own route (`:generateContent` vs
    /// `:streamGenerateContent?alt=sse`), and the relay appends them when it
    /// builds the call.
    fn upstream_path(&self) -> &'static str {
        "generateContent"
    }

    fn usage(&self, body: &Value) -> Option<UsageRecord> {
        let usage = body.get("usageMetadata")?;
        let count = |field: &str| usage.get(field).and_then(Value::as_i64);
        let prompt = count("promptTokenCount");
        let tool_prompt = count("toolUsePromptTokenCount").unwrap_or(0);
        let candidates = count("candidatesTokenCount");
        let thoughts = count("thoughtsTokenCount").unwrap_or(0);
        if prompt.is_none() && candidates.is_none() && tool_prompt == 0 && thoughts == 0 {
            return None;
        }
        // A modality detail row is `{modality, tokenCount}` under each side's
        // `*TokensDetails`; audio is the dimension the price book can name.
        let audio = |field: &str| {
            usage
                .get(field)
                .and_then(Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .filter(|row| row.get("modality").and_then(Value::as_str) == Some("AUDIO"))
                        .filter_map(|row| row.get("tokenCount").and_then(Value::as_i64))
                        .sum()
                })
                .unwrap_or(0)
        };
        let record = UsageRecord {
            input_tokens: prompt.unwrap_or(0) + tool_prompt,
            output_tokens: candidates.unwrap_or(0) + thoughts,
            cached_tokens: count("cachedContentTokenCount").unwrap_or(0),
            audio_input_tokens: audio("promptTokensDetails"),
            reasoning_tokens: thoughts,
            audio_output_tokens: audio("candidatesTokensDetails"),
            usage_details: Some(serde_json::json!({"provider_raw": usage.clone()})),
            ..UsageRecord::default()
        }
        .clamped();
        record.validate().ok()?;
        Some(record)
    }

    /// Text lives under `candidates[].content.parts[].text` — every part's
    /// text concatenated, same on a whole body and on a streamed chunk. A
    /// part that is a `functionCall` or `inlineData` contributes nothing, so
    /// an estimate of a tool-heavy answer prices only the text it could see.
    fn answer_text(&self, body: &Value) -> String {
        body.get("candidates")
            .and_then(Value::as_array)
            .map(|candidates| {
                candidates
                    .iter()
                    .filter_map(|candidate| candidate.get("content"))
                    .filter_map(|content| content.get("parts"))
                    .filter_map(Value::as_array)
                    .flat_map(|parts| parts.iter())
                    .filter_map(|part| part.get("text").and_then(Value::as_str))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A candidate carrying `finishReason` is the protocol's end-of-turn
    /// marker — Gemini streams have no `[DONE]` to send, the socket close is
    /// the close. An absent reason means more events follow.
    fn ends_stream(&self, payload: &str) -> bool {
        let Ok(value) = serde_json::from_str::<Value>(payload) else {
            return false;
        };
        value
            .get("candidates")
            .and_then(Value::as_array)
            .is_some_and(|candidates| {
                candidates
                    .iter()
                    .any(|candidate| candidate.get("finishReason").is_some())
            })
    }

    /// Nothing to synthesize: Gemini's close is upstream ending the body, not
    /// a frame the client waits for.
    fn closing_frame(&self) -> &'static [u8] {
        b""
    }
}
