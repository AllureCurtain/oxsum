//! Bounded protocol events and terminal bytes withheld until financial closure.

use axum::body::Bytes;
use oxsum_core::UsageAdapter;
use serde_json::Value;

const MAX_EVENT_BYTES: usize = 256 * 1024;
const MAX_TERMINAL_BYTES: usize = 256 * 1024;

/// Incremental SSE framing for the legacy protocol adapters.
#[derive(Default)]
pub(super) struct Events {
    pending: Vec<u8>,
}

impl Events {
    /// Read one complete event, retaining at most one bounded partial event.
    pub fn next(&mut self, input: &mut &[u8]) -> Result<Option<Bytes>, &'static str> {
        while let Some((&byte, rest)) = input.split_first() {
            *input = rest;
            if self.pending.len() == MAX_EVENT_BYTES {
                return Err("stream_event_too_large");
            }
            self.pending.push(byte);
            if self.pending.ends_with(b"\n\n") || self.pending.ends_with(b"\r\n\r\n") {
                return Ok(Some(std::mem::take(&mut self.pending).into()));
            }
        }
        Ok(None)
    }

    pub fn incomplete(&self) -> bool {
        !self.pending.is_empty()
    }
}

/// The bounded suffix beginning with a protocol success indicator.
#[derive(Default)]
pub(super) struct Tail {
    held: Vec<u8>,
    started: bool,
}

impl Tail {
    /// Return false when this event belongs to the withheld terminal suffix.
    pub fn forward(&mut self, event: &Bytes, success: bool) -> Result<bool, &'static str> {
        self.started |= success;
        if !self.started {
            return Ok(true);
        }
        if self.held.len() + event.len() > MAX_TERMINAL_BYTES {
            return Err("stream_terminal_too_large");
        }
        self.held.extend_from_slice(event);
        Ok(false)
    }

    pub fn release(self) -> Bytes {
        self.held.into()
    }
}

/// Detect early SDK success markers as well as the adapter's final terminator.
pub(super) fn success(event: &[u8], adapter: &dyn UsageAdapter) -> bool {
    let text = String::from_utf8_lossy(event);
    let payload = text
        .lines()
        .filter_map(|line| line.strip_prefix("data:").map(str::trim))
        .collect::<Vec<_>>()
        .join("\n");
    if adapter.ends_stream(&payload) {
        return true;
    }
    let Ok(value) = serde_json::from_str::<Value>(&payload) else {
        return false;
    };
    value
        .get("choices")
        .and_then(Value::as_array)
        .is_some_and(|choices| {
            choices.iter().any(|choice| {
                choice
                    .get("finish_reason")
                    .is_some_and(|reason| !reason.is_null())
            })
        })
        || value
            .get("delta")
            .and_then(|delta| delta.get("stop_reason"))
            .is_some_and(|reason| !reason.is_null())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn fragmented_events_keep_content_live_and_bound_terminal_tail() {
        let adapter = oxsum_core::adapter_for(oxsum_core::OPENAI).unwrap();
        let content =
            b"data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":null}]}\n\n";
        let finish = b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\r\n\r\n";
        let mut events = Events::default();
        let mut tail = Tail::default();
        let mut forwarded = Vec::new();
        for byte in content.iter().chain(finish).chain(b"data: [DONE]\n\n") {
            if let Some(event) = events.next(&mut &[*byte][..]).unwrap()
                && tail.forward(&event, success(&event, adapter)).unwrap()
            {
                forwarded.extend_from_slice(&event);
            }
        }
        assert_eq!(forwarded, content);
        assert_eq!(
            tail.release().as_ref(),
            [finish.as_slice(), b"data: [DONE]\n\n"].concat()
        );
        assert!(!events.incomplete());
        assert!(
            Events::default()
                .next(&mut &vec![b'x'; MAX_EVENT_BYTES + 1][..])
                .is_err()
        );
        let mut tail = Tail::default();
        assert!(
            !tail
                .forward(&Bytes::from(vec![b'x'; MAX_TERMINAL_BYTES]), true)
                .unwrap()
        );
        assert!(tail.forward(&Bytes::from_static(b"x"), false).is_err());
    }

    #[test]
    fn recognizes_all_stream_protocol_completion_markers() {
        for (adapter, payload) in [
            (
                oxsum_core::adapter_for_endpoint(oxsum_core::OPENAI, "responses").unwrap(),
                r#"{"type":"response.completed"}"#,
            ),
            (
                oxsum_core::adapter_for(oxsum_core::GEMINI).unwrap(),
                r#"{"candidates":[{"finishReason":"STOP"}]}"#,
            ),
        ] {
            assert!(success(format!("data: {payload}\n\n").as_bytes(), adapter));
        }
        for (protocol, payload) in [
            (
                oxsum_core::ANTHROPIC,
                r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
            ),
            (oxsum_core::ANTHROPIC, r#"{"type":"message_stop"}"#),
            (oxsum_core::OPENAI, "[DONE]"),
        ] {
            let adapter = oxsum_core::adapter_for(protocol).unwrap();
            assert!(success(format!("data: {payload}\n\n").as_bytes(), adapter));
        }
    }
}
