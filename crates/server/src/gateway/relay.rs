//! Deprecated HTTP transport; the financial owner lives in billing.
pub(super) use super::billing::{Charge, OperationContext, SalePricing, Turn};
use axum::body::Bytes;
use axum::http::{HeaderMap, HeaderValue};
use futures_core::Stream;
use http_body::Frame;
use oxsum_core::SettlementKind;
/// Translate output when requested while metering only original supplier events.
pub(super) fn stream_with_bridge(
    mut turn: Turn,
    mut upstream: reqwest::Response,
    bridge_model: Option<String>,
) -> impl Stream<Item = Result<Frame<Bytes>, std::io::Error>> + Send + 'static {
    // The heartbeat starts with the stream and runs until the settle CAS ends
    // it — `heartbeat` returns `false` on a terminal or lost lease, which is
    // the loop's own exit, and `Drop` aborts it for the client-hung-up case.
    turn.start_heartbeat();
    async_stream::stream! {
        if turn.is_provider_stream() {
            use futures_util::StreamExt as _;
            let strict = reported_stream(turn, upstream);
            tokio::pin!(strict);
            while let Some(frame) = strict.next().await { yield frame; }
            return;
        }
        let Some(adapter) = turn.adapter() else { return; };
        let mut bridge = bridge_model.as_deref().map(super::chat_bridge::Stream::new);
        let mut events = super::success_tail::Events::default();
        let mut tail = super::success_tail::Tail::default();
        let mut terminated = false;
        let mut failure = None;
        'read: loop {
            match upstream.chunk().await {
                Ok(Some(chunk)) => {
                    let mut remaining = chunk.as_ref();
                    while !remaining.is_empty() {
                        let event = match events.next(&mut remaining) {
                            Ok(Some(event)) => event,
                            Ok(None) => continue,
                            Err(reason) => { failure = Some(reason); break 'read; }
                        };
                        let success = super::success_tail::success(&event, adapter);
                        let output = if let Some(bridge) = bridge.as_mut() {
                            match bridge.event(&event) {
                                Ok(output) => output,
                                Err(reason) => { failure = Some(reason); break 'read; }
                            }
                        } else { event.clone() };
                        if bridge.is_some() {
                            let payload = String::from_utf8_lossy(&event).lines()
                                .filter_map(|line| line.strip_prefix("data:").map(str::trim))
                                .collect::<Vec<_>>().join("\n");
                            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&payload) {
                                terminated |= turn.observe(format!("data: {value}\n\n").as_bytes());
                                if let Some(id) = value.pointer("/message/id").and_then(serde_json::Value::as_str) {
                                    turn.note_attempt_external(id.to_owned());
                                }
                            }
                        } else {
                            terminated |= turn.observe(&event);
                        }
                        match tail.forward(&output, success) {
                            Ok(true) if !output.is_empty() => yield Ok(Frame::data(output)),
                            Ok(true) => {},
                            Ok(false) => {},
                            Err(reason) => { failure = Some(reason); break 'read; }
                        }
                        // A final protocol marker carries all required evidence.
                        // Gemini has no final sentinel and continues through EOF.
                        if terminated && !adapter.closing_frame().is_empty() { break 'read; }
                    }
                }
                Ok(None) => {
                    if events.incomplete() { failure = Some("stream_incomplete"); }
                    break;
                }
                Err(error) => { failure = Some(stream_failure(&error)); break; }
            }
        }
        drop(upstream);
        if bridge.as_ref().is_some_and(|bridge| !bridge.complete()) && failure.is_none() {
            failure = Some("anthropic_stream_incomplete");
        }
        if failure.is_none() { turn.note_upstream_end(); }
        turn.evaluate_response_guardrails().await;
        let closing_frame = turn.closing_frame();
        let (kind, charge) = turn.closing();
        let outcome = turn.settle(kind, charge, failure).await;
        if let Some(reason) = failure {
            yield Ok(Frame::data(stream_error(reason)));
        } else if outcome.is_success() {
            let terminal = tail.release();
            if !terminal.is_empty() { yield Ok(Frame::data(terminal)); }
            if !terminated && !closing_frame.is_empty() {
                yield Ok(Frame::data(Bytes::from_static(closing_frame)));
            }
        } else {
            yield Ok(Frame::data(stream_error("SETTLEMENT_UNCONFIRMED")));
        }
        if let Some(trailers) = charge_trailers(outcome.charge()) {
            yield Ok(Frame::trailers(trailers));
        }
    }
}

/// Strict stream transport: validate and retain evidence before exposing each event.
fn reported_stream(
    mut turn: Turn,
    mut upstream: reqwest::Response,
) -> impl Stream<Item = Result<Frame<Bytes>, std::io::Error>> + Send + 'static {
    async_stream::stream! {
        let mut decoder = super::reported_stream::Decoder::default();
        let mut tail = super::success_tail::Tail::default();
        let failure;
        'read: loop {
            match upstream.chunk().await {
                Ok(Some(chunk)) => {
                    turn.note_first_byte();
                    let mut remaining = chunk.as_ref();
                    while !remaining.is_empty() {
                        let event = match decoder.next(&mut remaining) {
                            Ok(Some(event)) => event,
                            Ok(None) => continue,
                            Err(reason) => {
                                decoder.invalidate(reason);
                                turn.provider_terminal("stream_invalid");
                                let _ = turn.checkpoint_provider_stream(&decoder.observed).await;
                                failure = "stream_invalid";
                                break 'read;
                            }
                        };
                        if turn.checkpoint_provider_stream(&decoder.observed).await.is_err() {
                            turn.provider_terminal("stream_invalid");
                            failure = "stream_evidence_unavailable";
                            break 'read;
                        }
                        if let Some(text) = &event.text { turn.note_text(text); }
                        turn.note_stream_progress();
                        let forward = match tail.forward(&event.bytes, event.success) {
                            Ok(forward) => forward,
                            Err(_) => { failure = "stream_incomplete"; break 'read; }
                        };
                        if event.done {
                            turn.provider_terminal("answered");
                            turn.evaluate_response_guardrails().await;
                            let charged = turn.settle(SettlementKind::Usage, Charge::Estimated, None).await;
                            // Never wait for provider EOF after its final protocol marker.
                            drop(upstream);
                            if charged.is_success() {
                                yield Ok(Frame::data(tail.release()));
                            } else {
                                yield Ok(Frame::data(stream_error("SETTLEMENT_UNCONFIRMED")));
                            }
                            if let Some(trailers) = charge_trailers(charged.charge()) { yield Ok(Frame::trailers(trailers)); }
                            return;
                        }
                        if forward { yield Ok(Frame::data(event.bytes)); }
                    }
                }
                Ok(None) => { failure = "stream_incomplete"; break; }
                Err(error) => {
                    failure = stream_failure(&error);
                    break;
                }
            }
        }
        turn.provider_terminal(if failure == "stream_evidence_unavailable" { "stream_invalid" } else { failure });
        turn.evaluate_response_guardrails().await;
        let charged = turn.settle(SettlementKind::UpstreamError, Charge::Estimated, Some(failure)).await;
        drop(upstream);
        let error = serde_json::json!({"error":{"type":"upstream_error","code":failure,"message":"The provider stream did not complete. Check the charge receipt for recorded usage and released funds."}});
        yield Ok(Frame::data(Bytes::from(format!("data: {error}\n\n"))));
        if let Some(trailers) = charge_trailers(charged.charge()) { yield Ok(Frame::trailers(trailers)); }
    }
}

/// Protocol-native error shape; no success marker accompanies it.
fn stream_error(code: &str) -> Bytes {
    let error = serde_json::json!({"type":"error","error":{"type":"api_error","code":code,"message":"The response could not complete. Check the charge receipt; recorded usage may still be billed. Retain the original Idempotency-Key."}});
    Bytes::from(format!("event: error\ndata: {error}\n\n"))
}

/// Preserve a body-read timeout separately from other interrupted transports.
fn stream_failure(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "stream_timeout"
    } else {
        "stream_incomplete"
    }
}

fn charge_trailers(charged: Option<i64>) -> Option<HeaderMap> {
    let value = HeaderValue::from_str(&charged?.to_string()).ok()?;
    let mut trailers = HeaderMap::new();
    trailers.insert(crate::gateway::error::CHARGED_MINOR, value);
    Some(trailers)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use axum::body::Body;
    use axum::http::StatusCode;
    use axum::{Router, routing};
    use std::time::Duration;
    #[tokio::test]
    async fn stream_body_timeout_uses_strict_timeout_classification() {
        let app = Router::new().route(
            "/",
            routing::get(|| async {
                Body::from_stream(async_stream::stream! {
                    yield Ok::<Bytes, std::io::Error>(Bytes::from_static(b": ready\n\n"));
                    std::future::pending::<()>().await;
                })
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .read_timeout(Duration::from_millis(100))
            .build()
            .unwrap();
        // The outer bound fails promptly if body-read timeout handling regresses.
        let result = tokio::time::timeout(Duration::from_secs(2), async {
            let mut response = client.get(url).send().await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let mut first_event = Vec::new();
            while first_event.len() < b": ready\n\n".len() {
                first_event.extend_from_slice(&response.chunk().await.unwrap().unwrap());
            }
            assert_eq!(first_event, b": ready\n\n");
            // Headers and a first chunk arrived; this is a stalled response body,
            // not a connect timeout or a refused upstream request.
            let error = response.chunk().await.unwrap_err();
            assert!(error.is_timeout());
            assert_eq!(stream_failure(&error), "stream_timeout");
        })
        .await;
        server.abort();
        let _ = server.await;
        result.expect("the stalled response body must time out within the test bound");
    }
}
