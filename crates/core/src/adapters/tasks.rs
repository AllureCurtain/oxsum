//! Asynchronous task-relay usage adapter.

use serde_json::Value;

use super::{TASKS, UsageAdapter};
use crate::usage::UsageRecord;

/// The task-relay protocol's usage (issue #503): a terminal `GET
/// {baseUrl}/tasks/{id}` answer's `usage` object. Token-shaped reports read
/// `input_tokens`/`output_tokens`; task-shaped units — `image_count`,
/// `seconds`, `unit_count` — carry no token columns and ride in
/// `usage_details` under `provider_raw` for the price book's `event`-mode
/// rules to itemize. The stream-side methods are unused: the task surface
/// never opens an SSE stream, so `ends_stream`/`closing_frame`/`answer_text`
/// exist only to satisfy the trait and are never reached.
pub(super) struct TaskUsage;

impl UsageAdapter for TaskUsage {
    fn protocol(&self) -> &'static str {
        TASKS
    }

    fn upstream_path(&self) -> &'static str {
        "tasks"
    }

    /// `usage.input_tokens`/`usage.output_tokens` when upstream counts tokens;
    /// the whole `usage` object is kept verbatim as `provider_raw` for the
    /// reconciliation window. A body with no `usage` is no report — the
    /// settle falls back to a zero-count record, which still charges a
    /// `cost_per_request` price its flat rate.
    fn usage(&self, body: &Value) -> Option<UsageRecord> {
        let usage = body.get("usage")?;
        let record = UsageRecord {
            input_tokens: usage
                .get("input_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            output_tokens: usage
                .get("output_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            cached_tokens: usage
                .get("cached_tokens")
                .or_else(|| {
                    usage
                        .get("input_tokens_details")
                        .and_then(|d| d.get("cached_tokens"))
                })
                .and_then(Value::as_i64)
                .unwrap_or(0),
            reasoning_tokens: usage
                .get("reasoning_tokens")
                .or_else(|| {
                    usage
                        .get("output_tokens_details")
                        .and_then(|d| d.get("reasoning_tokens"))
                })
                .and_then(Value::as_i64)
                .unwrap_or(0),
            usage_details: Some(serde_json::json!({ "provider_raw": usage })),
            ..UsageRecord::default()
        }
        .clamped();
        Some(record)
    }

    fn answer_text(&self, _body: &Value) -> String {
        String::new()
    }

    fn ends_stream(&self, _payload: &str) -> bool {
        false
    }

    fn closing_frame(&self) -> &'static [u8] {
        b""
    }
}
