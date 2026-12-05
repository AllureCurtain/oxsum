//! Anthropic Messages API usage adapter.

use serde_json::Value;

use super::{ANTHROPIC, UsageAdapter};
use crate::usage::UsageRecord;

/// The Anthropic Messages protocol.
///
/// Where OpenAI reports usage once at the end of a stream, Anthropic reports
/// it twice: `message_start` knows the input side (including both cache counts)
/// and `message_delta` carries cumulative `output_tokens`. The relay merges the
/// two into one record, so each report only needs to say what it knows.
pub(super) struct AnthropicMessages;

impl UsageAdapter for AnthropicMessages {
    fn protocol(&self) -> &'static str {
        ANTHROPIC
    }

    fn upstream_path(&self) -> &'static str {
        "messages"
    }

    /// Anthropic's `usage.input_tokens` *excludes* the cache counts — the
    /// opposite of OpenAI — so the normalized record adds `cache_read` and
    /// `cache_creation` back in for the record's own invariant to hold. The
    /// creation lump splits across the two write tiers when `cache_creation`
    /// details it; a lump with no split lands in the 5-minute tier.
    fn usage(&self, body: &Value) -> Option<UsageRecord> {
        let usage = if body.get("type").and_then(Value::as_str) == Some("message_start") {
            body.get("message")?.get("usage")?
        } else {
            body.get("usage")?
        };
        let count = |field: &str| usage.get(field).and_then(Value::as_i64);
        let input = count("input_tokens");
        let output = count("output_tokens");
        if input.is_none() && output.is_none() {
            return None;
        }
        let cache_read = count("cache_read_input_tokens").unwrap_or(0);
        let cache_write = count("cache_creation_input_tokens").unwrap_or(0);
        let split = |field: &str| {
            usage
                .get("cache_creation")
                .and_then(|detail| detail.get(field))
                .and_then(Value::as_i64)
                .unwrap_or(0)
        };
        let write_1h = split("ephemeral_1h_input_tokens");
        let write_5m = {
            let detailed = split("ephemeral_5m_input_tokens");
            if detailed > 0 {
                detailed
            } else {
                (cache_write - write_1h).max(0)
            }
        };
        let record = UsageRecord {
            input_tokens: input.unwrap_or(0) + cache_read + cache_write,
            output_tokens: output.unwrap_or(0),
            cached_tokens: cache_read,
            cache_write_5m_tokens: write_5m,
            cache_write_1h_tokens: write_1h,
            usage_details: Some(serde_json::json!({"provider_raw": usage.clone()})),
            ..UsageRecord::default()
        }
        .clamped();
        record.validate().ok()?;
        Some(record)
    }

    /// A `content_block_delta` frame carries its text — or a tool call's
    /// `partial_json` — under `delta`; a whole body under `content[]`'s text
    /// blocks.
    fn answer_text(&self, body: &Value) -> String {
        if body.get("type").and_then(Value::as_str) == Some("content_block_delta") {
            return body
                .get("delta")
                .and_then(|delta| delta.get("text").or_else(|| delta.get("partial_json")))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
        }
        body.get("content")
            .and_then(Value::as_array)
            .map(|blocks| {
                blocks
                    .iter()
                    .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                    .filter_map(|block| block.get("text").and_then(Value::as_str))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `message_stop` ends a normal stream and `error` an abnormal one; either
    /// way upstream has nothing more to say.
    fn ends_stream(&self, payload: &str) -> bool {
        let Ok(value) = serde_json::from_str::<Value>(payload) else {
            return false;
        };
        matches!(
            value.get("type").and_then(Value::as_str),
            Some("message_stop" | "error")
        )
    }

    fn closing_frame(&self) -> &'static [u8] {
        b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    }
}
