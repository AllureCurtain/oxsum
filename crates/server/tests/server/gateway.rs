//! Gateway end-to-end tests: a real wallet, a real HTTP client, and a scripted upstream.
//!
//! The upstream is a second axum server on a free port that answers whatever the test told it to,
//! selected by the model name in the request. That keeps the tests independent of the network and
//! lets one of them stall, refuse, or break its own contract on purpose.
//!
//! Everything a turn leaves behind is checked against the ledger itself: what was reserved, what
//! settled, and what the settlement entry says it was. The tests need DATABASE_URL and skip without
//! it.

use std::time::Instant;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use http_body_util::BodyExt;
use oxsum_core::{Db, Tenants, input_upper_bound, sweep_stale_holds};
use oxsum_server::{BillingEvent, Config, Signup};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use time::OffsetDateTime;
use tokio::sync::broadcast;
use tower::ServiceExt;

/// The operator token the admin app in these tests is configured with.
const OPERATOR_TOKEN: &str = "operator-token-0123456789";

// ── the scripted upstream ────────────────────────────────────────────────────

/// What upstream answers for one model.
#[derive(Clone)]
enum Answer {
    /// A whole completion, with a usage report (`prompt_tokens`, `completion_tokens`) or without.
    Completion { usage: Option<(i64, i64)> },
    /// A whole completion whose usage object the test writes itself — for the
    /// reports the tuple shorthand cannot reach, like audio details (issue #110).
    RawUsage { usage: Value },
    /// A streamed completion; `terminated` says whether upstream closes it with `[DONE]`.
    Stream { usage: bool, terminated: bool },
    /// A stream that emits one chunk and then stays open, for as long as the client is there.
    Stall,
    /// A whole completion after `delay_ms` — keeps the turn in flight without
    /// stalling it forever, the shape a concurrent load check needs (issue #235).
    Slow { delay_ms: u64 },
    /// Usage, terminator, then a stream that never ends: how a real upstream looks to a
    /// client that hangs up on `[DONE]` — the relay is suspended after the terminator,
    /// not past the end of upstream's body (issue #178).
    StreamThenStall,
    /// Upstream refuses, in OpenAI's own error shape.
    Refuse { status: u16, body: Value },
    /// Refuses this model's first `refuse` requests with `status` — optionally
    /// naming a `Retry-After` — then answers a normal completion. How failover
    /// and bounded 429 waits are driven deterministically: the refusal count is
    /// per upstream, so two routes scripted alike fail over and recover in a
    /// fixed number of attempts (issue #168).
    Flaky {
        refuse: u32,
        status: u16,
        retry_after_secs: Option<u64>,
    },
    /// A 200 whose body is not JSON at all.
    Garbage,
    /// A whole Anthropic message — what `/v1/messages` upstreams answer with.
    Messages { usage: Option<Value> },
    /// An Anthropic event stream; `terminated` says whether upstream ends it with
    /// `message_stop`.
    MessagesStream { terminated: bool },
    /// Upstream refuses, in Anthropic's own error shape.
    MessagesRefuse { status: u16, body: Value },
    /// A whole Gemini `generateContent` answer — what `/v1beta` upstreams
    /// answer with (issue #494). `usage` is the `usageMetadata` object verbatim.
    Gemini { usage: Option<Value> },
    /// A Gemini `streamGenerateContent` event stream; `terminated` says whether
    /// the last event carries a candidate `finishReason`.
    GeminiStream { terminated: bool },
    /// A whole embeddings answer: vectors plus a `prompt_tokens` usage report,
    /// or no report at all when `tokens` is `None` (issue #170).
    Embeddings { tokens: Option<i64> },
    /// A whole rerank answer: ranked results plus a `total_tokens` usage report
    /// (issue #170).
    Rerank { tokens: Option<i64> },
    /// A whole Responses answer — what `/v1/responses` upstreams answer with
    /// (issue #495). `usage` is the Responses usage object verbatim.
    Responses { usage: Option<Value> },
    /// A Responses event stream; `terminated` says whether upstream ends it
    /// with `response.completed`.
    ResponsesStream { terminated: bool },
    /// [`Answer::Flaky`] for the embeddings path: refuses `refuse` requests,
    /// then answers a report-carrying embeddings body. Failover on the
    /// input-only surfaces is driven deterministically the same way (issue #170).
    EmbeddingsFlaky {
        refuse: u32,
        status: u16,
        retry_after_secs: Option<u64>,
    },
}

/// One request upstream received.
#[derive(Clone)]
struct Seen {
    authorization: Option<String>,
    api_key: Option<String>,
    goog_api_key: Option<String>,
    anthropic_version: Option<String>,
    body: Value,
}

/// The upstream's state: what to answer, and what it has been asked.
#[derive(Clone, Default)]
struct Script {
    answers: Arc<Mutex<HashMap<String, Answer>>>,
    seen: Arc<Mutex<Vec<Seen>>>,
}
impl Script {
    /// Teaches upstream how to answer for one model.
    fn answers(&self, model: &str, answer: Answer) {
        self.answers
            .lock()
            .unwrap()
            .insert(model.to_owned(), answer);
    }

    /// The requests upstream has received.
    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

/// Starts the scripted upstream and returns its base URL, as a deployment would configure it.
///
/// The base URL ends in `/v1` because that is what a provider publishes, and the gateway
/// appends the protocol's own path — `/chat/completions`, `/messages`, or a Gemini
/// `models/{model}:<action>` — to whatever it is given.
async fn start_upstream(script: Script) -> String {
    let app = Router::new()
        .route("/v1/chat/completions", post(upstream))
        .route("/v1/responses", post(responses_upstream))
        .route("/v1/messages", post(messages_upstream))
        .route("/v1/embeddings", post(aux_upstream))
        .route("/v1/rerank", post(aux_upstream))
        .route("/v1/models/{*target}", post(gemini_upstream))
        .with_state(script);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds a free port");
    let address = listener.local_addr().expect("the listener has an address");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{address}/v1")
}

/// Records one upstream request: the credential spellings and the body.
fn note(script: &Script, headers: &HeaderMap, body: &Value) {
    script.seen.lock().unwrap().push(Seen {
        authorization: headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned),
        api_key: headers
            .get("x-api-key")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned),
        goog_api_key: headers
            .get("x-goog-api-key")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned),
        anthropic_version: headers
            .get("anthropic-version")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned),
        body: body.clone(),
    });
}

async fn upstream(
    State(script): State<Script>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    note(&script, &headers, &body);
    let model = body["model"].as_str().unwrap_or_default().to_owned();
    let answer = script.answers.lock().unwrap().get(&model).cloned();
    let Some(answer) = answer else {
        return (
            StatusCode::NOT_FOUND,
            axum::Json(json!({"error": {"message": "no script for this model"}})),
        )
            .into_response();
    };
    match answer {
        Answer::Completion { usage } => completion(
            &model,
            usage.map(|(input, output)| {
                json!({
                    "prompt_tokens": input,
                    "completion_tokens": output,
                    "total_tokens": input + output,
                    "prompt_tokens_details": {"cached_tokens": input / 2},
                    "completion_tokens_details": {"reasoning_tokens": output},
                })
            }),
        ),
        Answer::RawUsage { usage } => completion(&model, Some(usage)),
        Answer::Stream { usage, terminated } => {
            let mut frames = String::from(
                "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}],\"usage\":null}\n\n\
                 data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}],\"usage\":null}\n\n\
                 data: {\"choices\":[{\"delta\":{\"content\":\" there\"}}],\"usage\":null}\n\n",
            );
            if usage {
                frames.push_str(
                    "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":2}}\n\n",
                );
            }
            if terminated {
                frames.push_str("data: [DONE]\n\n");
            }
            sse(Body::from(frames))
        }
        Answer::StreamThenStall => sse(Body::from_stream(async_stream::stream! {
            yield Ok::<Bytes, std::io::Error>(Bytes::from_static(
                b"data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}],\"usage\":null}\n\n\
                  data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":2}}\n\n\
                  data: [DONE]\n\n",
            ));
            // The terminator is out but the body stays open — exactly what a real
            // upstream's socket looks like to a client that leaves on `[DONE]`.
            std::future::pending::<()>().await;
        })),
        Answer::Stall => sse(Body::from_stream(async_stream::stream! {
            yield Ok::<Bytes, std::io::Error>(Bytes::from_static(
                b"data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}],\"usage\":null}\n\n",
            ));
            // Never finishes: the client stays connected until it gives up, which is the point.
            std::future::pending::<()>().await;
        })),
        Answer::Slow { delay_ms } => {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            completion(
                &model,
                Some(json!({
                    "prompt_tokens": 10,
                    "completion_tokens": 2,
                    "total_tokens": 12,
                })),
            )
        }
        Answer::Refuse { status, body } => (
            StatusCode::from_u16(status).expect("the test's own status"),
            axum::Json(body),
        )
            .into_response(),
        Answer::Flaky {
            refuse,
            status,
            retry_after_secs,
        } => {
            // The current request is already in `seen`, so its count is this
            // upstream's attempt number for the model.
            let asked = script
                .seen
                .lock()
                .unwrap()
                .iter()
                .filter(|seen| seen.body["model"].as_str() == Some(model.as_str()))
                .count() as u32;
            if asked <= refuse {
                let mut refusal = (
                    StatusCode::from_u16(status).expect("the test's own status"),
                    axum::Json(json!({"error": {"message": "scripted refusal"}})),
                )
                    .into_response();
                if let Some(secs) = retry_after_secs {
                    refusal.headers_mut().insert(
                        axum::http::header::RETRY_AFTER,
                        secs.to_string().parse().unwrap(),
                    );
                }
                refusal
            } else {
                completion(
                    &model,
                    Some(json!({
                        "prompt_tokens": 10,
                        "completion_tokens": 2,
                        "total_tokens": 12,
                    })),
                )
            }
        }
        Answer::Garbage => (
            StatusCode::OK,
            [("content-type", "text/plain")],
            "not json at all",
        )
            .into_response(),
        _ => (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error": {"message": "a foreign answer was scripted on the openai chat path"}})),
        )
            .into_response(),
    }
}

/// The `/v1/responses` side of the scripted upstream, in OpenAI's Responses
/// shapes (issue #495): the model still arrives in the body, the usage report
/// is the Responses spelling, and a stream ends on `response.completed` —
/// there is no `[DONE]` on this wire.
async fn responses_upstream(
    State(script): State<Script>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    note(&script, &headers, &body);
    let model = body["model"].as_str().unwrap_or_default().to_owned();
    let answer = script.answers.lock().unwrap().get(&model).cloned();
    let Some(answer) = answer else {
        return (
            StatusCode::NOT_FOUND,
            axum::Json(json!({"error": {"message": "no script for this model"}})),
        )
            .into_response();
    };
    match answer {
        Answer::Responses { usage } => {
            let mut response = json!({
                "id": "resp_1",
                "object": "response",
                "model": model,
                "status": "completed",
                "output": [{
                    "type": "message",
                    "role": "assistant",
                    "content": [{"type": "output_text", "text": "Hello there"}],
                }],
            });
            if let Some(usage) = usage {
                response["usage"] = usage;
            }
            axum::Json(response).into_response()
        }
        Answer::ResponsesStream { terminated } => {
            let mut frames = String::from(
                "event: response.created\n\
                 data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"status\":\"in_progress\"}}\n\n\
                 event: response.output_item.added\n\
                 data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}\n\n\
                 event: response.output_text.delta\n\
                 data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"Hello\"}\n\n\
                 event: response.output_text.delta\n\
                 data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\" there\"}\n\n",
            );
            if terminated {
                frames.push_str(
                    "event: response.completed\n\
                     data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"object\":\"response\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hello there\"}]}],\"usage\":{\"input_tokens\":10,\"output_tokens\":4,\"total_tokens\":14,\"output_tokens_details\":{\"reasoning_tokens\":2}}}}\n\n",
                );
            }
            sse(Body::from(frames))
        }
        Answer::Refuse { status, body } => (
            StatusCode::from_u16(status).expect("the test's own status"),
            axum::Json(body),
        )
            .into_response(),
        _ => (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error": {"message": "a foreign answer was scripted on the responses path"}})),
        )
            .into_response(),
    }
}

/// The `/v1/embeddings` and `/v1/rerank` side of the scripted upstream — one
/// handler, because both surfaces share the OpenAI protocol and differ only in
/// the body they answer (issue #170).
async fn aux_upstream(
    State(script): State<Script>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    note(&script, &headers, &body);
    let model = body["model"].as_str().unwrap_or_default().to_owned();
    let answer = script.answers.lock().unwrap().get(&model).cloned();
    let Some(answer) = answer else {
        return (
            StatusCode::NOT_FOUND,
            axum::Json(json!({"error": {"message": "no script for this model"}})),
        )
            .into_response();
    };
    match answer {
        Answer::Embeddings { tokens } => embeddings_answer(&model, tokens),
        Answer::EmbeddingsFlaky {
            refuse,
            status,
            retry_after_secs,
        } => {
            let asked = script
                .seen
                .lock()
                .unwrap()
                .iter()
                .filter(|seen| seen.body["model"].as_str() == Some(model.as_str()))
                .count() as u32;
            if asked <= refuse {
                let mut refusal = (
                    StatusCode::from_u16(status).expect("the test's own status"),
                    axum::Json(json!({"error": {"message": "scripted refusal"}})),
                )
                    .into_response();
                if let Some(secs) = retry_after_secs {
                    refusal.headers_mut().insert(
                        axum::http::header::RETRY_AFTER,
                        secs.to_string().parse().unwrap(),
                    );
                }
                refusal
            } else {
                embeddings_answer(&model, Some(7))
            }
        }
        Answer::Rerank { tokens } => {
            let mut rerank = json!({
                "id": "rerank-1",
                "model": model,
                "results": [{"index": 0, "relevance_score": 0.98, "document": {"text": "a document"}}],
            });
            if let Some(tokens) = tokens {
                rerank["usage"] = json!({"total_tokens": tokens});
            }
            axum::Json(rerank).into_response()
        }
        Answer::Refuse { status, body } => (
            StatusCode::from_u16(status).expect("the test's own status"),
            axum::Json(body),
        )
            .into_response(),
        Answer::Garbage => (
            StatusCode::OK,
            [("content-type", "text/plain")],
            "not json at all",
        )
            .into_response(),
        _ => (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error": {"message": "a foreign answer was scripted on the input-only path"}})),
        )
            .into_response(),
    }
}

/// A whole embeddings answer in OpenAI's shape, with a `prompt_tokens` usage
/// report when `tokens` names one (issue #170).
fn embeddings_answer(model: &str, tokens: Option<i64>) -> Response {
    let mut answer = json!({
        "object": "list",
        "data": [{"object": "embedding", "index": 0, "embedding": [0.1, -0.2, 0.3]}],
        "model": model,
    });
    if let Some(tokens) = tokens {
        answer["usage"] = json!({"prompt_tokens": tokens, "total_tokens": tokens});
    }
    axum::Json(answer).into_response()
}

/// The `/v1/messages` side of the scripted upstream, in Anthropic's shapes.
async fn messages_upstream(
    State(script): State<Script>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    note(&script, &headers, &body);
    let model = body["model"].as_str().unwrap_or_default().to_owned();
    let answer = script.answers.lock().unwrap().get(&model).cloned();
    let Some(answer) = answer else {
        return (
            StatusCode::NOT_FOUND,
            axum::Json(json!({"type": "error", "error": {"type": "not_found_error", "message": "no script for this model"}})),
        )
            .into_response();
    };
    match answer {
        Answer::Messages { usage } => {
            let mut message = json!({
                "id": "msg_1",
                "type": "message",
                "role": "assistant",
                "model": model,
                "content": [{"type": "text", "text": "Hello there"}],
                "stop_reason": "end_turn",
            });
            if let Some(usage) = usage {
                message["usage"] = usage;
            }
            axum::Json(message).into_response()
        }
        Answer::MessagesStream { terminated } => {
            let mut frames = String::from(
                "event: message_start\n\
                 data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"usage\":{\"input_tokens\":40,\"output_tokens\":1,\"cache_read_input_tokens\":8,\"cache_creation_input_tokens\":2}}}\n\n\
                 event: content_block_start\n\
                 data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
                 event: content_block_delta\n\
                 data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello\"}}\n\n\
                 event: content_block_delta\n\
                 data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\" there\"}}\n\n\
                 event: message_delta\n\
                 data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}\n\n",
            );
            if terminated {
                frames.push_str(
                    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
                );
            }
            sse(Body::from(frames))
        }
        Answer::MessagesRefuse { status, body } => (
            StatusCode::from_u16(status).expect("the test's own status"),
            axum::Json(body),
        )
            .into_response(),
        Answer::Flaky {
            refuse,
            status,
            retry_after_secs,
        } => {
            let asked = script
                .seen
                .lock()
                .unwrap()
                .iter()
                .filter(|seen| seen.body["model"].as_str() == Some(model.as_str()))
                .count() as u32;
            if asked <= refuse {
                let mut refusal = (
                    StatusCode::from_u16(status).expect("the test's own status"),
                    axum::Json(
                        json!({"type": "error", "error": {"type": "api_error", "message": "scripted refusal"}}),
                    ),
                )
                    .into_response();
                if let Some(secs) = retry_after_secs {
                    refusal.headers_mut().insert(
                        axum::http::header::RETRY_AFTER,
                        secs.to_string().parse().unwrap(),
                    );
                }
                refusal
            } else {
                axum::Json(json!({
                    "id": "msg_1",
                    "type": "message",
                    "role": "assistant",
                    "model": model,
                    "content": [{"type": "text", "text": "Hello there"}],
                    "stop_reason": "end_turn",
                    "usage": {"input_tokens": 10, "output_tokens": 2},
                }))
                .into_response()
            }
        }
        _ => (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"type": "error", "error": {"type": "invalid_request_error", "message": "an openai answer was scripted on the anthropic path"}})),
        )
            .into_response(),
    }
}

/// The `/v1beta` side of the scripted upstream, in Gemini's shapes (issue
/// #494): the wildcard carries `"{model}:{action}"`, exactly as the real
/// `models/{model}:generateContent` URL spells it.
async fn gemini_upstream(
    State(script): State<Script>,
    headers: HeaderMap,
    axum::extract::Path(target): axum::extract::Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    note(&script, &headers, &body);
    let (model, action) = target.split_once(':').unwrap_or((target.as_str(), ""));
    let answer = script.answers.lock().unwrap().get(model).cloned();
    let Some(answer) = answer else {
        return (
            StatusCode::NOT_FOUND,
            axum::Json(json!({"error": {"code": 404, "message": "no script for this model", "status": "NOT_FOUND"}})),
        )
            .into_response();
    };
    match answer {
        Answer::Gemini { usage } => {
            let mut generated = json!({
                "candidates": [{
                    "index": 0,
                    "content": {"role": "model", "parts": [{"text": "Hello there"}]},
                    "finishReason": "STOP",
                }],
                "modelVersion": model,
            });
            if let Some(usage) = usage {
                generated["usageMetadata"] = usage;
            }
            axum::Json(generated).into_response()
        }
        Answer::GeminiStream { terminated } => {
            let mut frames = String::from(
                "data: {\"candidates\":[{\"index\":0,\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"Hello\"}]}}]}\n\n\
                 data: {\"candidates\":[{\"index\":0,\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\" there\"}]}}],\"usageMetadata\":{\"promptTokenCount\":10,\"candidatesTokenCount\":2,\"totalTokenCount\":12}}\n\n",
            );
            if terminated {
                frames.push_str(
                    "data: {\"candidates\":[{\"index\":0,\"content\":{\"role\":\"model\",\"parts\":[]},\"finishReason\":\"STOP\"}]}\n\n",
                );
            }
            let _ = action;
            sse(Body::from(frames))
        }
        Answer::Refuse { status, body } => (
            StatusCode::from_u16(status).expect("the test's own status"),
            axum::Json(body),
        )
            .into_response(),
        _ => (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error": {"code": 400, "message": "a foreign answer was scripted on the gemini path", "status": "INVALID_ARGUMENT"}})),
        )
            .into_response(),
    }
}

/// A whole chat completion in OpenAI's shape, with whatever usage upstream reports.
fn completion(model: &str, usage: Option<Value>) -> Response {
    let mut completion = json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "model": model,
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "Hello there"},
            "finish_reason": "stop",
        }],
    });
    if let Some(usage) = usage {
        completion["usage"] = usage;
    }
    axum::Json(completion).into_response()
}

/// An SSE response carrying frames upstream prepared.
fn sse(body: Body) -> Response {
    (
        StatusCode::OK,
        [("content-type", "text/event-stream")],
        body,
    )
        .into_response()
}

// ── the world a test runs in ─────────────────────────────────────────────────

/// Every model these tests use, all at one minor unit per token.
///
/// With `inputPricePerMillion` and `outputPricePerMillion` both 1_000_000, a token costs exactly
/// one minor unit, so the arithmetic in the assertions is the token count itself.
///
/// The names carry a per-world suffix because the database is shared between tests: a model belongs
/// to exactly one channel (docs/product.md), so two worlds running at once must not want the same
/// model name — each world has its own upstream, and a model has to resolve to the right one.
fn price_list(suffix: &str) -> String {
    let price = json!({
        "inputPricePerMillion": 1_000_000,
        "outputPricePerMillion": 1_000_000,
        "maxOutputTokens": 1000,
    });
    let mut models = serde_json::Map::new();
    for model in [
        "ok",
        "no-usage",
        "stream",
        "stream-open",
        "stall",
        "slow",
        "refuse",
        "garbage",
        "over",
    ] {
        models.insert(format!("{model}-{suffix}"), price.clone());
    }
    Value::Object(models).to_string()
}

/// An app wired to a scripted upstream, one funded organization, and the handles to check it.
struct World {
    app: Router,
    tenants: Tenants,
    tenant_id: String,
    /// The registered organization's id — what the admin surface addresses it by.
    organization_id: String,
    key: String,
    session: String,
    /// The first key's id, for the key-management endpoints.
    key_id: String,
    script: Script,
    /// The channel row this world put its upstream behind.
    channel: String,
    /// What its model names end in.
    suffix: String,
    /// The broadcast sender the gateway publishes billing events to: tests subscribe to
    /// assert what a turn publishes, without opening a dashboard socket.
    billing: broadcast::Sender<BillingEvent>,
    /// The world's own pool — helpers poll the schema the API writes.
    pool: PgPool,
}

impl World {
    /// One of this world's models, as the gateway and its upstream see it.
    fn model(&self, name: &str) -> String {
        format!("{name}-{}", self.suffix)
    }

    /// Teaches this world's upstream how to answer for one of its models.
    fn answers(&self, model: &str, answer: Answer) {
        self.script.answers(&self.model(model), answer);
    }

    /// The ledger of the organization this world registered.
    async fn wallet(&self) -> Arc<oxsum_core::Wallet> {
        self.tenants
            .get(&self.tenant_id)
            .await
            .expect("the organization's ledger opens")
    }

    /// The settlement entry's description for a request, verbatim, once it is
    /// there — the bytes `verify_charge` recomputes.
    async fn settlement_description(&self, request_id: &str) -> Option<String> {
        // The settlement names the hold, and its idempotency key — and so its entry id — is
        // derived from the hold's key.
        let hold_key = format!("req-{request_id}:hold");
        let entry_id = oxsum_core::entry_id_for(&oxsum_core::settlement_key_for(&hold_key));
        let bundle = self
            .wallet()
            .await
            .receipt_proof(entry_id, None)
            .await
            .expect("the proof is built")
            .map(|bundle| {
                crate::support::export_baseline_proof(&bundle);
                bundle.entry
            });
        bundle.map(|entry| entry.description().as_str().to_owned())
    }

    /// What the settlement entry for a request says, once it is there.
    async fn settlement(&self, request_id: &str) -> Option<Value> {
        self.settlement_description(request_id)
            .await
            .map(|text| serde_json::from_str(&text).expect("the description is JSON"))
    }

    /// Waits for a settlement that happens off the request path, like a cancelled turn's.
    async fn settlement_within(&self, request_id: &str) -> Value {
        let deadline = oxsum_testkit::settle_deadline();
        while std::time::Instant::now() < deadline {
            if let Some(record) = self.settlement(request_id).await {
                return record;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the turn never settled");
    }

    /// Waits for the request's idempotency record to leave `in_flight` — the
    /// gate a retry actually tests. The ledger entry landing does not order
    /// against the record update, so `settlement_within` alone can race a
    /// retry into `IDEMPOTENCY_IN_FLIGHT` (the flake CI kept surfacing).
    async fn idempotency_within(&self, request_id: &str) {
        let deadline = oxsum_testkit::settle_deadline();
        while std::time::Instant::now() < deadline {
            let status: Option<String> = sqlx::query_scalar(
                "SELECT status FROM oxsum.idempotency_records WHERE request_id = $1",
            )
            .bind(request_id)
            .fetch_optional(&self.pool)
            .await
            .expect("the record reads")
            .flatten();
            if status.as_deref() != Some("in_flight") && status.is_some() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the idempotency record never completed");
    }

    /// The hold entry for a request, used to check what was frozen.
    async fn hold(&self, request_id: &str) -> Option<Value> {
        let entry_id = oxsum_core::entry_id_for(&format!("req-{request_id}:hold"));
        let bundle = self
            .wallet()
            .await
            .receipt_proof(entry_id, None)
            .await
            .expect("the proof is built")
            .map(|bundle| {
                crate::support::export_baseline_proof(&bundle);
                bundle.entry
            });
        bundle.map(|entry| {
            serde_json::from_str(entry.description().as_str()).expect("the description is JSON")
        })
    }
}

/// A world with `top_up` minor units of credit, or an early return when there is no database.
/// The second spelling picks the channel's protocol — `world!(n, "anthropic")` for the
/// `/v1/messages` tests.
macro_rules! world {
    ($top_up:expr) => {
        world!($top_up, "openai")
    };
    ($top_up:expr, $protocol:expr) => {
        match oxsum_testkit::suite_url!() {
            Some(url) => world_for(&url, $top_up, $protocol).await,
            None => {
                eprintln!("DATABASE_URL not set, skipping");
                return;
            }
        }
    };
}

async fn world_for(url: &str, top_up: i64, protocol: &str) -> World {
    world_on_pool(url, top_up, protocol, 5).await
}

/// The same world on a deliberately small pool — how the saturation check gets
/// a busy pool without load-generating infrastructure (issue #235).
async fn world_on_pool(url: &str, top_up: i64, protocol: &str, connections: u32) -> World {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(connections)
        .connect(url)
        .await
        .expect("connects to PostgreSQL");
    let db = Db::from_pool(pool.clone());
    db.migrate().await.expect("migrates");
    oxsum_testkit::set_registration_fixture(db.pool(), true).await;

    let suffix = uuid::Uuid::new_v4().simple().to_string()[..8].to_owned();
    let channel = format!("mock-{suffix}");
    let secret = oxsum_core::SecretKey::from_bytes([7; 32]);
    let script = Script::default();
    let base_url = start_upstream(script.clone()).await;
    let book = oxsum_core::PriceBook::from_json(&channel, &price_list(&suffix))
        .expect("the test's own prices parse");
    // The channel and its prices are rows, the way an operator's would be: the gateway reads the
    // database, and the environment is only what a brand-new deployment seeds its first channel with.
    db.set_channel_pool_policy(
        &channel,
        &base_url,
        Some(&["upstream-secret".to_owned()]),
        protocol,
        &secret,
        Some(&oxsum_core::ProviderDestinationPolicy {
            network: oxsum_core::ProviderNetwork::Internal,
            allowed_ips: vec![std::net::Ipv4Addr::LOCALHOST.into()],
        }),
    )
    .await
    .expect("the channel is written");
    for (model, price) in book.models() {
        db.append_price(&channel, model, price.clone(), 100)
            .await
            .expect("the price is written");
    }
    // The world app carries the operator token too, so `/metrics` can be scraped on the same
    // registry the turns recorded into (each app has its own; admin_app's would be empty).
    let config = Config::new(Signup::Open, None)
        .with_secret(secret)
        .with_admin_token(OPERATOR_TOKEN);
    oxsum_server::prepare(&db, &config)
        .await
        .expect("the deployment is prepared");
    let (app, billing, _metrics) = crate::support::app_with_billing(db, config);
    let tenants = Tenants::new(pool.clone());

    let (registration, key) = register(&app).await;
    let session = crate::support::login(
        &app,
        registration["user"]["email"].as_str().unwrap(),
        "correct horse battery",
    )
    .await;
    let tenant_id = registration["organization"]["tenantId"]
        .as_str()
        .expect("registration names a tenant")
        .to_owned();
    let organization_id = registration["organization"]["id"]
        .as_str()
        .expect("registration names the organization")
        .to_owned();
    let key_id = registration["apiKey"]["id"]
        .as_str()
        .expect("registration names the key")
        .to_owned();
    if top_up > 0 {
        call(
            &app,
            "POST",
            "/__test/funding",
            Some(json!({"idempotencyKey": "top-1", "amountMinor": top_up})),
            Some(&key),
        )
        .await;
    }
    World {
        app,
        tenants,
        tenant_id,
        organization_id,
        key,
        session,
        key_id,
        script,
        channel,
        suffix,
        billing,
        pool,
    }
}

/// An app over the same database with the operator token configured: the platform admin, changing a
/// price.
fn admin_app(world: &World) -> Router {
    let config = Config::new(Signup::Open, None)
        .with_secret(oxsum_core::SecretKey::from_bytes([7; 32]))
        .with_admin_token(OPERATOR_TOKEN);
    crate::support::app(Db::from_pool(world.pool.clone()), config)
}

/// Registers an organization and returns its document and its first API key.
async fn register(app: &Router) -> (Value, String) {
    let email = format!(
        "gateway_{}@example.com",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let (status, body) = call(
        app,
        "POST",
        "/api/v1/auth/register",
        Some(json!({"email": email, "password": "correct horse battery"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "registration failed: {body}");
    let key = body["data"]["apiKey"]["secret"]
        .as_str()
        .expect("registration returns a key")
        .to_owned();
    (body["data"].clone(), key)
}

/// One JSON call against the wallet API.
async fn call(
    app: &Router,
    method: &str,
    path: &str,
    body: Option<Value>,
    key: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    if let Some(key) = key {
        request = crate::support::credential(request, key);
    }
    let request = request
        .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
        .expect("the test's own request");
    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("the router answers");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("collects the body")
        .to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

/// A chat request, answered but not read, so a test can stream it or drop it.
async fn chat(app: &Router, key: &str, body: Value) -> Response {
    let request = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {key}"))
        .body(Body::from(body.to_string()))
        .expect("the test's own request");
    app.clone()
        .oneshot(request)
        .await
        .expect("the router answers")
}

/// A chat request with a message that costs a known little: two bytes of input.
fn simple(model: &str) -> Value {
    json!({"model": model, "messages": [{"role": "user", "content": "hi"}]})
}

/// A messages request against the Anthropic surface, credentialed the way an
/// Anthropic SDK sends it: `x-api-key`, plus the version header.
async fn messages(app: &Router, key: &str, body: Value) -> Response {
    let request = Request::builder()
        .method("POST")
        .uri("/v1/messages")
        .header("content-type", "application/json")
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .body(Body::from(body.to_string()))
        .expect("the test's own request");
    app.clone()
        .oneshot(request)
        .await
        .expect("the router answers")
}

/// A Responses request against the `/v1/responses` surface (issue #495),
/// credentialed as `Authorization: Bearer` — the spelling the OpenAI SDK sends.
async fn responses(app: &Router, key: &str, body: Value) -> Response {
    let request = Request::builder()
        .method("POST")
        .uri("/v1/responses")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {key}"))
        .body(Body::from(body.to_string()))
        .expect("the test's own request");
    app.clone()
        .oneshot(request)
        .await
        .expect("the router answers")
}

/// The same little message in the Responses shape: `input` carries the prompt.
fn simple_response(model: &str) -> Value {
    json!({
        "model": model,
        "input": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]}],
        "max_output_tokens": 100,
    })
}

/// The same little message in Anthropic's shape.
fn simple_message(model: &str) -> Value {
    json!({
        "model": model,
        "max_tokens": 100,
        "messages": [{"role": "user", "content": "hi"}],
    })
}

/// A `generateContent` request against the Gemini surface, credentialed the way
/// a Gemini SDK sends it: `x-goog-api-key` (issue #494). `streamed` picks the
/// action — the URL, not a body field.
async fn gemini(app: &Router, key: &str, model: &str, body: Value, streamed: bool) -> Response {
    let action = if streamed {
        "streamGenerateContent"
    } else {
        "generateContent"
    };
    let request = Request::builder()
        .method("POST")
        .uri(format!("/v1beta/models/{model}:{action}"))
        .header("content-type", "application/json")
        .header("x-goog-api-key", key)
        .body(Body::from(body.to_string()))
        .expect("the test's own request");
    app.clone()
        .oneshot(request)
        .await
        .expect("the router answers")
}

/// The same little message in Gemini's shape: `contents` of text parts.
fn simple_gemini() -> Value {
    json!({
        "contents": [{"role": "user", "parts": [{"text": "hi"}]}],
        "generationConfig": {"maxOutputTokens": 100},
    })
}

/// An embeddings request against the input-only OpenAI surface (issue #170).
async fn embeddings(app: &Router, key: &str, body: Value) -> Response {
    let request = Request::builder()
        .method("POST")
        .uri("/v1/embeddings")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {key}"))
        .body(Body::from(body.to_string()))
        .expect("the test's own request");
    app.clone()
        .oneshot(request)
        .await
        .expect("the router answers")
}

/// A rerank request against the Jina/Cohere-shaped surface (issue #170).
async fn rerank(app: &Router, key: &str, body: Value) -> Response {
    let request = Request::builder()
        .method("POST")
        .uri("/v1/rerank")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {key}"))
        .body(Body::from(body.to_string()))
        .expect("the test's own request");
    app.clone()
        .oneshot(request)
        .await
        .expect("the router answers")
}

/// Prices `name` on the world's own channel under a non-chat billing mode — one
/// minor unit per input token, no output side — and returns the model name the
/// gateway and upstream see (issue #170).
async fn aux_model(world: &World, name: &str, mode: oxsum_core::BillingMode) -> String {
    let db = Db::from_pool(world.pool.clone());
    let price: oxsum_core::Price = serde_json::from_value(json!({
        "inputPricePerMillion": 1_000_000,
        "mode": mode,
    }))
    .expect("the test's own price parses");
    let model = world.model(name);
    db.append_price(&world.channel, &model, price, 100)
        .await
        .expect("the price is written");
    model
}

/// A second channel serving `model` under an input-only billing mode, behind
/// its own scripted upstream — [`second_route`] for the surfaces this feature
/// adds (issue #170).
async fn aux_route(
    world: &World,
    model: &str,
    mode: oxsum_core::BillingMode,
    weight: i64,
) -> (String, Script) {
    let db = Db::from_pool(world.pool.clone());
    let secret = oxsum_core::SecretKey::from_bytes([7; 32]);
    let channel = format!("aux-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let script = Script::default();
    let base_url = start_upstream(script.clone()).await;
    db.set_channel_pool_policy(
        &channel,
        &base_url,
        Some(&["aux-secret".to_owned()]),
        "openai",
        &secret,
        Some(&oxsum_core::ProviderDestinationPolicy {
            network: oxsum_core::ProviderNetwork::Internal,
            allowed_ips: vec![std::net::Ipv4Addr::LOCALHOST.into()],
        }),
    )
    .await
    .expect("the auxiliary channel is written");
    let price: oxsum_core::Price = serde_json::from_value(json!({
        "inputPricePerMillion": 1_000_000,
        "mode": mode,
    }))
    .expect("the test's own price parses");
    // Two versions, like second_route's: a settlement naming this route is
    // provably its lineage.
    db.append_price(&channel, model, price.clone(), weight)
        .await
        .expect("the first version is written");
    db.append_price(&channel, model, price, weight)
        .await
        .expect("the second version is written");
    (channel, script)
}

/// The freeze `simple()` should produce, computed the way the request path computes it.
fn expected_freeze(max_tokens: Option<i64>) -> i64 {
    input_upper_bound(&["hi"]) + max_tokens.unwrap_or(1000)
}

/// The request id of a response, which is how its bill is found.
fn request_id(response: &Response) -> String {
    response
        .headers()
        .get("x-oxsum-request-id")
        .expect("every gateway response carries a request id")
        .to_str()
        .expect("the request id is ASCII")
        .to_owned()
}

/// Serialises the test sweepers across test binaries: production runs one sweeper, so the tests
/// take an advisory lock around aging and sweeping, and no two test sweepers run at once. Shared
/// with `sweep.rs`, which takes the same lock.
///
/// The lock orders sweepers; it says nothing about the rows they find. `oxsum.open_holds` is
/// shared with every other world and every other run against this database, and
/// [`sweep_stale_holds`] counts every world's rows — a row another world left stale is resolved
/// here too, which is the sweeper working rather than a failure. A test therefore asserts on the
/// row it owns, never on the count (issue #34).
const SWEEP_LOCK: i64 = i64::from_be_bytes(*b"oxsumswp");

/// Takes the sweep lock, returning the connection that holds it. A previous test that failed
/// while holding the lock fails this one loudly instead of hanging the suite.
async fn lock_sweeper(pool: &PgPool) -> sqlx::pool::PoolConnection<sqlx::Postgres> {
    let mut conn = pool
        .acquire()
        .await
        .expect("a connection for the sweep lock");
    for _ in 0..600 {
        let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
            .bind(SWEEP_LOCK)
            .fetch_one(&mut *conn)
            .await
            .expect("tries the sweep lock");
        if locked {
            return conn;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("could not take the sweep lock within a minute");
}

/// Releases the sweep lock.
async fn unlock_sweeper(mut conn: sqlx::pool::PoolConnection<sqlx::Postgres>) {
    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(SWEEP_LOCK)
        .execute(&mut *conn)
        .await
        .expect("releases the sweep lock");
}

async fn json_of(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("collects the body")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A scrape of `/metrics` with the operator token: the exposition document as text.
async fn scrape(app: &Router) -> String {
    let response = app
        .clone()
        .oneshot(
            Request::get("/metrics")
                .header("authorization", format!("Bearer {OPERATOR_TOKEN}"))
                .body(Body::empty())
                .expect("the test's own request"),
        )
        .await
        .expect("the router answers");
    assert_eq!(response.status(), StatusCode::OK);
    text_of(response).await
}

async fn text_of(response: Response) -> String {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("collects the body")
        .to_bytes();
    String::from_utf8_lossy(&bytes).into_owned()
}

// ── the tests ────────────────────────────────────────────────────────────────

#[tokio::test]
async fn baseline_invalid_and_revoked_keys_never_reach_the_provider() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let body = simple(&world.model("ok"));
    let response = chat(&world.app, "oxs-invalid-baseline", body.clone()).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let (status, _) = call(
        &world.app,
        "DELETE",
        &format!("/api/v1/org/keys/{}", world.key_id),
        None,
        Some(&world.session),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let response = chat(&world.app, &world.key, body).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(world.script.seen().is_empty());
    let wallet = world.wallet().await;
    assert_eq!(wallet.reserved().await.unwrap(), 0);
    assert_eq!(wallet.available().await.unwrap(), 1_000_000);
}

#[tokio::test]
async fn baseline_concurrent_replay_and_discarded_reply_charge_once() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let body = simple(&world.model("ok"));
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..16 {
        let app = world.app.clone();
        let key = world.key.clone();
        let body = body.clone();
        tasks.spawn(async move { chat_idem(&app, &key, "baseline-racing-replay", body).await });
    }
    let mut committed_id = None;
    while let Some(response) = tasks.join_next().await {
        let response = response.unwrap();
        assert!(matches!(
            response.status(),
            StatusCode::OK | StatusCode::CONFLICT
        ));
        if response.status() == StatusCode::OK {
            let id = request_id(&response);
            if let Some(first) = &committed_id {
                assert_eq!(&id, first);
            }
            committed_id = Some(id);
        }
        // Lose the reply after execution; no response body is used as authority.
        drop(response);
    }
    let id = committed_id.expect("one admitted request succeeds");
    world.idempotency_within(&id).await;
    let replay = chat_idem(&world.app, &world.key, "baseline-racing-replay", body).await;
    assert!(replayed(&replay));
    assert_eq!(request_id(&replay), id);
    assert_eq!(replay.status(), StatusCode::OK);
    assert_eq!(world.script.seen().len(), 1);
    assert_eq!(world.settlement(&id).await.unwrap()["charged"], 12);
    let wallet = world.wallet().await;
    assert_eq!(wallet.reserved().await.unwrap(), 0);
    assert_eq!(wallet.available().await.unwrap(), 1_000_000 - 12);
    let operations: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM oxsum.request_operations WHERE organization_id=$1",
    )
    .bind(uuid::Uuid::parse_str(&world.organization_id).unwrap())
    .fetch_one(&world.pool)
    .await
    .unwrap();
    assert_eq!(operations, 1);
}

#[tokio::test]
async fn a_whole_answer_is_charged_from_upstreams_usage() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    // The completion is passed through untouched: the caller's SDK parses what it always parsed.
    assert_eq!(body["choices"][0]["message"]["content"], "Hello there");

    // Upstream saw the output ceiling written in, and the caller's own key.
    let seen = world.script.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].authorization.as_deref(),
        Some("Bearer upstream-secret")
    );
    assert_eq!(seen[0].body["max_tokens"], 1000);

    // Ten input tokens and two output tokens, at one minor unit each.
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    assert_eq!(record["usage"]["inputTokens"], 10);
    assert_eq!(record["usage"]["outputTokens"], 2);
    assert_eq!(record["charged"], 12);
    assert_eq!(record["model"], world.model("ok"));
    assert_eq!(record["request"], id);

    // The description is a self-contained billing credential (issue #106): the
    // verifier recomputes the charge from the usage and rates inside the entry,
    // with nothing from the server but the bytes themselves.
    let description = world
        .settlement_description(&id)
        .await
        .expect("the turn settled");
    assert_eq!(
        oxsum_core::verify_charge(&description),
        oxsum_core::ChargeCheck::Recomputed
    );

    // The freeze went back whole, less the charge.
    let wallet = world.wallet().await;
    assert_eq!(wallet.reserved().await.unwrap(), 0);
    assert_eq!(wallet.settled().await.unwrap(), 1_000_000 - 12);
    let hold = world.hold(&id).await.expect("the hold is recorded");
    assert_eq!(hold["freeze"], expected_freeze(None));
}

/// A conditional price bills each dimension on its own line: the request's
/// service tier picks the rule, cache and reasoning price at their own rates,
/// the flat fee joins once, and the record names the rule and still recomputes
/// (issue #108).
#[tokio::test]
async fn a_conditional_price_bills_each_dimension_on_its_own_line() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    // Version 2: a service-tier rule whose set prices every dimension it
    // carries — cached input cheap, reasoning dear, and a flat fee per request.
    let db = Db::from_pool(world.pool.clone());
    let price: oxsum_core::Price = serde_json::from_value(json!({
        "inputPricePerMillion": 1_000_000,
        "outputPricePerMillion": 1_000_000,
        "maxOutputTokens": 1000,
        "rules": [{
            "match": {"serviceTier": "priority"},
            "price": {
                "inputPricePerMillion": 2_000_000,
                "outputPricePerMillion": 4_000_000,
                "maxOutputTokens": 1000,
                "cacheReadPricePerMillion": 100_000,
                "reasoningPricePerMillion": 8_000_000,
                "costPerRequest": 100,
            },
        }],
    }))
    .expect("the test's own price parses");
    let version = db
        .append_price(&world.channel, &world.model("ok"), price, 100)
        .await
        .expect("the price is written");
    assert_eq!(version, 2);

    let response = chat(
        &world.app,
        &world.key,
        json!({
            "model": world.model("ok"),
            "messages": [{"role": "user", "content": "hi"}],
            "service_tier": "priority",
        }),
    )
    .await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);

    // The rule's set priced the turn: 5 fresh input at 2e6, 5 cached at 1e5,
    // 2 reasoning at 8e6, and the 100-minor flat fee spelled per-million — one
    // ceiling over the sum.
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["v"], 15);
    assert_eq!(record["priceVersion"], 2);
    assert_eq!(record["matchedRule"]["serviceTier"], "priority");
    let lines = record["lines"].as_array().expect("itemized lines");
    let line = |item: &str| {
        lines
            .iter()
            .find(|line| line[0] == item)
            .unwrap_or_else(|| panic!("a {item} line: {lines:?}"))
    };
    assert_eq!(line("input")[1], 5);
    assert_eq!(line("input")[2], 2_000_000);
    assert_eq!(line("cache_read")[1], 5);
    assert_eq!(line("cache_read")[2], 100_000);
    assert_eq!(line("reasoning")[1], 2);
    assert_eq!(line("reasoning")[2], 8_000_000);
    assert_eq!(line("request")[1], 1);
    assert_eq!(line("request")[2], 100_000_000);
    assert_eq!(record["charged"], 127);
    let description = world
        .settlement_description(&id)
        .await
        .expect("the turn settled");
    assert_eq!(
        oxsum_core::verify_charge(&description),
        oxsum_core::ChargeCheck::Recomputed
    );

    // The same model without the tier pays the base set, which has no
    // conditional lines: the cached part folds into the input line.
    let response = chat(
        &world.app,
        &world.key,
        json!({
            "model": world.model("ok"),
            "messages": [{"role": "user", "content": "hi"}],
        }),
    )
    .await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["matchedRule"], Value::Null);
    assert_eq!(record["charged"], 12);
    let description = world
        .settlement_description(&id)
        .await
        .expect("the turn settled");
    assert_eq!(
        oxsum_core::verify_charge(&description),
        oxsum_core::ChargeCheck::Recomputed
    );
}

/// The usage row carries what upstream charged the platform for the turn,
/// computed from the price's `upstream` block — separate from what the
/// organization was charged, and `NULL` when the price tracks no upstream
/// side at all (issue #112).
#[tokio::test]
async fn a_tracked_turns_upstream_cost_sits_beside_its_charge() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    // The world's base price is version 1 and tracks no upstream: the turn's
    // row is written, its cost column NULL — untracked, not zero.
    let response = chat(
        &world.app,
        &world.key,
        json!({
            "model": world.model("ok"),
            "messages": [{"role": "user", "content": "hi"}],
        }),
    )
    .await;
    let untracked = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    world
        .settlement(&untracked)
        .await
        .expect("the turn settled");

    // Version 2 prices the customer exactly as before but adds upstream's side
    // at half the customer rate on input and output.
    let db = Db::from_pool(world.pool.clone());
    let price: oxsum_core::Price = serde_json::from_value(json!({
        "inputPricePerMillion": 1_000_000,
        "outputPricePerMillion": 1_000_000,
        "maxOutputTokens": 1000,
        "upstream": {
            "inputPricePerMillion": 500_000,
            "outputPricePerMillion": 250_000,
        },
    }))
    .expect("the test's own price parses");
    let version = db
        .append_price(&world.channel, &world.model("ok"), price, 100)
        .await
        .expect("the price is written");
    assert_eq!(version, 2);

    let response = chat(
        &world.app,
        &world.key,
        json!({
            "model": world.model("ok"),
            "messages": [{"role": "user", "content": "hi"}],
        }),
    )
    .await;
    let tracked = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    let record = world.settlement(&tracked).await.expect("the turn settled");
    // The charge is exactly what the price without upstream would have made:
    // 10 input + 2 output at one minor each.
    assert_eq!(record["charged"], 12);

    // The charged column still says what the customer paid — the upstream cost
    // is a second number beside it, never an input to it.
    let charged: i64 =
        sqlx::query_scalar("SELECT charged_minor FROM oxsum.usage_records WHERE request_id = $1")
            .bind(&tracked)
            .fetch_one(&world.pool)
            .await
            .expect("the row is there");
    assert_eq!(charged, 12);
    // ceil((10·5e5 + 2·2.5e5)/1e6) = 5 + 0.5 → 6: the platform paid upstream 6
    // minor for a turn it billed 12.
    let upstream_cost: Option<i64> = sqlx::query_scalar(
        "SELECT upstream_cost_minor FROM oxsum.usage_records WHERE request_id = $1",
    )
    .bind(&tracked)
    .fetch_one(&world.pool)
    .await
    .expect("the row is there");
    assert_eq!(upstream_cost, Some(6));
    let upstream_cost: Option<i64> = sqlx::query_scalar(
        "SELECT upstream_cost_minor FROM oxsum.usage_records WHERE request_id = $1",
    )
    .bind(&untracked)
    .fetch_one(&world.pool)
    .await
    .expect("the row is there");
    assert_eq!(upstream_cost, None);
}

/// A settled turn leaves its normalized usage record: one row in `oxsum.usage_records`
/// holding upstream's full report and the caller's attribution — the data a ledger
/// description deliberately does not carry (issue #102).
#[tokio::test]
async fn a_settled_turn_leaves_its_normalized_usage_record() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    let response = chat(
        &world.app,
        &world.key,
        json!({
            "model": world.model("ok"),
            "messages": [{"role": "user", "content": "hi"}],
            "user": "u_42",
            "metadata": {"team": "search"},
            "service_tier": "priority",
        }),
    )
    .await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    let record = world.settlement(&id).await.expect("the turn settled");

    let row = sqlx::query(
        "SELECT tenant_id, key_id, model, channel, kind, entry_id, input_tokens, \
         output_tokens, cached_tokens, reasoning_tokens, service_tier, end_user, tags, \
         usage_details, charged_minor, freeze_minor \
         FROM oxsum.usage_records WHERE request_id = $1",
    )
    .bind(&id)
    .fetch_one(&world.pool)
    .await
    .expect("the settled turn left its usage row");

    assert_eq!(row.get::<String, _>("tenant_id"), world.tenant_id);
    assert_eq!(row.get::<uuid::Uuid, _>("key_id").to_string(), world.key_id);
    assert_eq!(row.get::<String, _>("model"), world.model("ok"));
    assert_eq!(row.get::<String, _>("channel"), world.channel);
    assert_eq!(row.get::<String, _>("kind"), "usage");
    // The row names the settlement entry it describes: the entry id is derived from the
    // hold's key, so it is known without asking the ledger.
    let entry_id =
        oxsum_core::entry_id_for(&oxsum_core::settlement_key_for(&format!("req-{id}:hold")));
    assert_eq!(row.get::<uuid::Uuid, _>("entry_id"), *entry_id.as_uuid());
    // Upstream's report, normalized: the subsets stay inside their totals.
    assert_eq!(row.get::<i64, _>("input_tokens"), 10);
    assert_eq!(row.get::<i64, _>("output_tokens"), 2);
    assert_eq!(row.get::<i64, _>("cached_tokens"), 5);
    assert_eq!(row.get::<i64, _>("reasoning_tokens"), 2);
    // Upstream's usage object is kept verbatim for the reconciliation window.
    assert_eq!(
        row.get::<Value, _>("usage_details")["provider_raw"]["prompt_tokens"],
        10
    );
    // The caller's attribution landed on the row...
    assert_eq!(row.get::<String, _>("end_user"), "u_42");
    assert_eq!(row.get::<String, _>("service_tier"), "priority");
    assert_eq!(row.get::<Value, _>("tags"), json!({"team": "search"}));
    assert_eq!(row.get::<i64, _>("charged_minor"), 12);
    assert_eq!(row.get::<i64, _>("freeze_minor"), expected_freeze(None));
    // ...and on nothing else: the hashed ledger description still carries none of it.
    assert!(record.get("endUser").is_none(), "{record}");
    assert!(record.get("tags").is_none(), "{record}");
}

/// A turn publishes its life to the billing broadcast: started when the hold is taken,
/// settled when the charge is written. The dashboard's socket forwards these.
#[tokio::test]
async fn a_turn_publishes_its_billing_events() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let mut events = world.billing.subscribe();

    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let id = request_id(&response);
    assert_eq!(response.status(), StatusCode::OK);

    let started = events.recv().await.expect("a started event arrives");
    let BillingEvent::TurnStarted {
        tenant_id,
        request_id,
        model,
        freeze_minor,
        ..
    } = started
    else {
        panic!("the first event is the turn starting, got {started:?}");
    };
    assert_eq!(tenant_id, world.tenant_id);
    assert_eq!(request_id, id);
    assert_eq!(model, world.model("ok"));
    assert_eq!(freeze_minor, expected_freeze(None));

    let settled = events.recv().await.expect("a settled event arrives");
    let BillingEvent::TurnSettled {
        tenant_id,
        request_id,
        charged_minor,
        input_tokens,
        output_tokens,
        ..
    } = settled
    else {
        panic!("the second event is the turn settling, got {settled:?}");
    };
    assert_eq!(tenant_id, world.tenant_id);
    assert_eq!(request_id, id);
    // Ten input tokens and two output tokens, at one minor unit each.
    assert_eq!(input_tokens, 10);
    assert_eq!(output_tokens, 2);
    assert_eq!(charged_minor, 12);
}

#[tokio::test]
async fn a_streamed_turn_charges_the_usage_of_its_last_chunk() {
    let world = world!(1_000_000);
    world.answers(
        "stream",
        Answer::Stream {
            usage: true,
            terminated: true,
        },
    );

    let response = chat(
        &world.app,
        &world.key,
        json!({
            "model": world.model("stream"),
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true,
        }),
    )
    .await;
    let id = request_id(&response);
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("text/event-stream")
    );
    let body = text_of(response).await;
    // The frames are passed through, terminator included, exactly once.
    assert!(body.contains("\"content\":\"Hello\""), "{body}");
    assert!(body.contains("data: [DONE]"), "{body}");
    assert_eq!(body.matches("[DONE]").count(), 1, "{body}");
    // Upstream was asked to report usage: without it the last chunk carries no numbers.
    assert_eq!(
        world.script.seen()[0].body["stream_options"]["include_usage"],
        true
    );

    // The stream only ends after the settlement is written, so the balance is already right here.
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    assert_eq!(record["charged"], 12);
    let wallet = world.wallet().await;
    assert_eq!(wallet.reserved().await.unwrap(), 0);
    assert_eq!(wallet.settled().await.unwrap(), 1_000_000 - 12);
}

#[tokio::test]
async fn a_stream_that_ends_without_its_terminator_is_closed_for_the_client() {
    let world = world!(1_000_000);
    world.answers(
        "stream-open",
        Answer::Stream {
            usage: true,
            terminated: false,
        },
    );

    let response = chat(
        &world.app,
        &world.key,
        json!({
            "model": world.model("stream-open"),
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true,
        }),
    )
    .await;
    let id = request_id(&response);
    let body = text_of(response).await;
    // An SSE reader waits for an event that is not coming unless the stream is closed for it.
    assert_eq!(body.matches("[DONE]").count(), 1, "{body}");
    assert_eq!(world.settlement(&id).await.unwrap()["kind"], "usage");
}

/// The degraded policy (issue #230): upstream answered but never reported
/// usage — the turn settles `estimated`, billed on the locally-estimated input
/// only, its usage row marked local-and-uncounted, and the anomaly signal
/// enqueued for asynchronous reconciliation.
#[tokio::test]
async fn a_missing_usage_report_settles_under_the_degraded_policy() {
    let world = world!(1_000_000);
    world.answers("no-usage", Answer::Completion { usage: None });

    // An endpoint subscribed to anomalies sees the degraded settle land as
    // `anomaly.detected` — the reconciliation signal.
    let (hook_status, hook) = call(
        &world.app,
        "POST",
        "/api/v1/webhooks",
        Some(json!({"url": "https://receiver.example/hook", "events": ["anomaly.detected"]})),
        Some(&world.session),
    )
    .await;
    assert_eq!(hook_status, StatusCode::OK, "{hook}");

    let response = chat(&world.app, &world.key, simple(&world.model("no-usage"))).await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "estimated");
    let charged = record["charged"].as_i64().expect("a charge");
    // Only the countable side bills: the locally-estimated input. Output is
    // never charged when nobody counted it — an undercount is the platform's
    // cost, never silently-zero or a guessed overcharge (issue #230).
    assert!(charged > 0, "{record}");
    assert!(charged <= record["freeze"].as_i64().unwrap(), "{record}");
    assert_eq!(
        record["usage"]["outputTokens"].as_i64().unwrap_or(0),
        0,
        "{record}"
    );
    let wallet = world.wallet().await;
    assert_eq!(wallet.reserved().await.unwrap(), 0);
    assert_eq!(wallet.settled().await.unwrap(), 1_000_000 - charged);

    // The row keeps the provenance apart: local input, output never counted —
    // NULL, not zero — and the estimate's own paper trail in usage_details.
    let row = sqlx::query(
        "SELECT provider_input_tokens, provider_output_tokens, \
                local_input_tokens, local_output_tokens, usage_details \
         FROM oxsum.usage_records WHERE request_id = $1",
    )
    .bind(&id)
    .fetch_one(&world.pool)
    .await
    .expect("the usage row is written");
    assert!(row.get::<Option<i64>, _>("provider_input_tokens").is_none());
    assert!(
        row.get::<Option<i64>, _>("provider_output_tokens")
            .is_none()
    );
    assert!(row.get::<Option<i64>, _>("local_input_tokens").is_some());
    assert!(
        row.get::<Option<i64>, _>("local_output_tokens").is_none(),
        "the degraded settle never claims an output count"
    );
    let details: Value = row.get("usage_details");
    assert_eq!(details["estimation"]["scope"], "input-only", "{details}");
    assert_eq!(details["estimation"]["reason"], "missing-usage-report");

    // The anomaly signal landed: one anomaly.detected delivery queued.
    let deliveries: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM oxsum.webhook_deliveries \
         WHERE event_type = 'anomaly.detected'",
    )
    .fetch_one(&world.pool)
    .await
    .unwrap();
    assert_eq!(deliveries, 1, "the anomaly event is enqueued");
}

/// The truncated-SSE case of the same policy (issue #230): the upstream body
/// ends without a usage report and without `[DONE]` — the turn still settles
/// degraded: `estimated`, billed on the locally-estimated input only, and the
/// usage row records local provenance with the output never counted.
#[tokio::test]
async fn a_truncated_stream_settles_under_the_degraded_policy() {
    let world = world!(1_000_000);
    world.answers(
        "stream-open",
        Answer::Stream {
            usage: false,
            terminated: false,
        },
    );

    let response = chat(
        &world.app,
        &world.key,
        json!({
            "model": world.model("stream-open"),
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true,
        }),
    )
    .await;
    let id = request_id(&response);
    let body = text_of(response).await;
    // The client still gets its terminator; the settlement side is what degraded.
    assert_eq!(body.matches("[DONE]").count(), 1, "{body}");

    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "estimated", "{record}");
    assert!(record["charged"].as_i64().unwrap() > 0, "{record}");
    assert_eq!(
        record["usage"]["outputTokens"].as_i64().unwrap_or(0),
        0,
        "{record}"
    );
    let row = sqlx::query(
        "SELECT local_input_tokens, local_output_tokens, usage_details \
         FROM oxsum.usage_records WHERE request_id = $1",
    )
    .bind(&id)
    .fetch_one(&world.pool)
    .await
    .expect("the usage row is written");
    assert!(row.get::<Option<i64>, _>("local_input_tokens").is_some());
    assert!(
        row.get::<Option<i64>, _>("local_output_tokens").is_none(),
        "output is never counted under the degraded policy"
    );
    let details: Value = row.get("usage_details");
    assert_eq!(details["estimation"]["scope"], "input-only", "{details}");
}

#[tokio::test]
async fn usage_above_the_freeze_is_capped_at_it() {
    let world = world!(1_000_000);
    // Upstream reports 10 input and 500 output tokens, which at one minor unit each is far more than
    // a caller who asked for a single output token was frozen for.
    world.answers(
        "over",
        Answer::Completion {
            usage: Some((10, 500)),
        },
    );

    let mut body = simple(&world.model("over"));
    body["max_tokens"] = json!(1);
    let response = chat(&world.app, &world.key, body).await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);

    let record = world.settlement(&id).await.expect("the turn settled");
    let freeze = expected_freeze(Some(1));
    assert_eq!(record["freeze"], freeze);
    // The promise holds: the caller pays the freeze, not the usage that ran past it, and the
    // anomaly is visible as its own kind rather than as a silent loss.
    assert_eq!(record["kind"], "capped");
    assert_eq!(record["charged"], freeze);
    assert_eq!(record["usage"]["inputTokens"], 10);
    assert_eq!(record["usage"]["outputTokens"], 500);
    assert_eq!(world.wallet().await.reserved().await.unwrap(), 0);
}

/// A report that names a dimension the price book cannot bill settles the
/// computable part under `unpriced` — the anomaly the admin page reviews —
/// rather than silently charging it at zero or folding it into a rate it does
/// not belong to (issue #110).
#[tokio::test]
async fn a_dimension_the_book_cannot_bill_settles_unpriced() {
    let world = world!(1_000_000);
    // Upstream reports audio inside the prompt: a count the book has no rate for.
    world.answers(
        "ok",
        Answer::RawUsage {
            usage: json!({
                "prompt_tokens": 100,
                "completion_tokens": 20,
                "total_tokens": 120,
                "prompt_tokens_details": {"audio_tokens": 60},
            }),
        },
    );

    // Version 2 carries a flat fee, which still bills the turn that ran.
    let db = Db::from_pool(world.pool.clone());
    let price: oxsum_core::Price = serde_json::from_value(json!({
        "inputPricePerMillion": 1_000_000,
        "outputPricePerMillion": 2_000_000,
        "maxOutputTokens": 1000,
        "costPerRequest": 50,
    }))
    .expect("the test's own price parses");
    db.append_price(&world.channel, &world.model("ok"), price, 100)
        .await
        .expect("the price is written");

    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);

    // The record is flagged, the usage keeps the dimension it could not bill,
    // and the charge is exactly what the book covers: 100 + 40 + the 50 flat.
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "unpriced", "{record}");
    assert_eq!(record["usage"]["audioInputTokens"], 60);
    assert_eq!(record["charged"], 190);
    let description = world
        .settlement_description(&id)
        .await
        .expect("the turn settled");
    assert_eq!(
        oxsum_core::verify_charge(&description),
        oxsum_core::ChargeCheck::Recomputed
    );

    // The normalized record keeps both the kind and the column that caused it.
    let row = sqlx::query(
        "SELECT kind, audio_input_tokens FROM oxsum.usage_records WHERE request_id = $1",
    )
    .bind(&id)
    .fetch_one(&world.pool)
    .await
    .expect("the usage row is there");
    assert_eq!(row.get::<String, _>("kind"), "unpriced");
    assert_eq!(row.get::<i64, _>("audio_input_tokens"), 60);
}

#[tokio::test]
async fn an_upstream_refusal_charges_nothing_and_passes_the_reason_through() {
    let world = world!(1_000_000);
    world.answers(
        "refuse",
        Answer::Refuse {
            status: 500,
            body: json!({"error": {"message": "model overloaded", "type": "api_error"}}),
        },
    );

    let response = chat(&world.app, &world.key, simple(&world.model("refuse"))).await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    // Upstream's own words, in the shape the caller's SDK knows.
    assert_eq!(body["error"]["message"], "model overloaded");
    assert_eq!(body["error"]["type"], "api_error");

    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "upstream_error");
    assert_eq!(record["charged"], 0);
    // Zero usage writes no dimensions at all: the sparse usage object is empty.
    assert_eq!(record["usage"], json!({}));
    // The whole freeze went back.
    let wallet = world.wallet().await;
    assert_eq!(wallet.reserved().await.unwrap(), 0);
    assert_eq!(wallet.settled().await.unwrap(), 1_000_000);
}

#[tokio::test]
async fn an_unreachable_upstream_charges_nothing() {
    let world = world!(1_000_000);
    // A port that was bound and released: nothing is listening on it.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds a free port");
    let dead = format!("http://{}/v1", listener.local_addr().unwrap());
    drop(listener);
    // Point this world's channel at the dead address and build the app again from the same rows:
    // that is what changing a channel's connection does, and the prices are untouched by it.
    let secret = oxsum_core::SecretKey::from_bytes([7; 32]);
    let db = Db::from_pool(world.pool.clone());
    db.set_channel_pool_policy(
        &world.channel,
        &dead,
        Some(&["upstream-secret".to_owned()]),
        "openai",
        &secret,
        Some(&oxsum_core::ProviderDestinationPolicy {
            network: oxsum_core::ProviderNetwork::Internal,
            allowed_ips: vec![std::net::Ipv4Addr::LOCALHOST.into()],
        }),
    )
    .await
    .expect("the channel is repointed");
    let config = Config::new(Signup::Open, None).with_secret(secret);
    let app = crate::support::app(db, config);

    let response = chat(&app, &world.key, simple(&world.model("ok"))).await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(body["error"]["code"], "UPSTREAM_ERROR");

    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "upstream_unreachable");
    assert_eq!(record["charged"], 0);
    assert_eq!(world.wallet().await.reserved().await.unwrap(), 0);
}

#[tokio::test]
async fn a_200_that_is_not_json_is_upstream_breaking_its_contract() {
    let world = world!(1_000_000);
    world.answers("garbage", Answer::Garbage);

    let response = chat(&world.app, &world.key, simple(&world.model("garbage"))).await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(body["error"]["code"], "UPSTREAM_ERROR");

    // What came back is still priced, rather than handed over for nothing.
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "estimated");
    assert!(record["charged"].as_i64().unwrap() > 0, "{record}");
    assert_eq!(world.wallet().await.reserved().await.unwrap(), 0);
}

#[tokio::test]
async fn a_freeze_beyond_the_balance_is_refused_before_upstream_is_contacted() {
    let world = world!(500);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
    assert_eq!(body["error"]["type"], "insufficient_quota");
    assert_eq!(body["error"]["code"], "INSUFFICIENT_FUNDS");
    // The message states the requested bound and remedy without the account balance.
    let message = body["error"]["message"].as_str().unwrap();
    assert!(
        message.contains(&expected_freeze(None).to_string()),
        "{message}"
    );
    assert!(!message.contains("500"), "{message}");
    assert!(message.contains("max_tokens"), "{message}");
    // Nothing was frozen, and upstream never heard about it.
    assert!(world.script.seen().is_empty());
    let wallet = world.wallet().await;
    assert_eq!(wallet.reserved().await.unwrap(), 0);
    assert_eq!(wallet.available().await.unwrap(), 500);
}

/// A refused request is a billing record too (issue #233): admission refused
/// the freeze, and the marker the refusal wrote lands on billing-records with a
/// terminal status and the reason — not just a server log line.
#[tokio::test]
async fn a_refused_request_is_a_billing_record_with_its_reason() {
    let world = world!(500);

    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED);

    let (status, page) = call(
        &world.app,
        "GET",
        "/api/v1/billing-records",
        None,
        Some(&world.key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let rows = page["data"]["rows"].as_array().expect("rows is an array");
    let record = rows
        .iter()
        .find(|row| row["requestId"] == id)
        .expect("the refused turn is on the billing page");
    assert_eq!(record["kind"], "refused", "{record}");
    assert_eq!(record["status"], "refused", "{record}");
    assert_eq!(record["chargedMinor"], 0, "{record}");
    let reason = record["failureReason"].as_str().expect("a reason");
    assert!(reason.contains("freezes"), "{reason}");

    // The marker's usage row says the same, with the entry it joins for the proof.
    let row = sqlx::query(
        "SELECT kind, status, failure_reason, charged_minor \
         FROM oxsum.usage_records WHERE request_id = $1",
    )
    .bind(&id)
    .fetch_one(&world.pool)
    .await
    .expect("the refusal's usage row is written");
    assert_eq!(row.get::<&str, _>("kind"), "refused");
    assert_eq!(row.get::<&str, _>("status"), "refused");
    assert_eq!(row.get::<i64, _>("charged_minor"), 0);
    assert!(row.get::<Option<String>, _>("failure_reason").is_some());
}

/// An upstream error's billing record says why (issue #233): the turn took its
/// hold, settled at zero under `upstream_error`, and carries the refusal
/// upstream gave — `status: errored` with the failure's own words.
#[tokio::test]
async fn an_upstream_error_is_a_billing_record_with_its_reason() {
    let world = world!(1_000_000);
    world.answers(
        "refuse",
        Answer::Refuse {
            status: 400,
            body: json!({"error": {"message": "upstream says the prompt is malformed"}}),
        },
    );

    let response = chat(&world.app, &world.key, simple(&world.model("refuse"))).await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    // Upstream refusals normalize to 502 — the gateway never lets upstream's
    // status blame the client — while the error body passes through.
    assert_eq!(status, StatusCode::BAD_GATEWAY);

    let (status, page) = call(
        &world.app,
        "GET",
        "/api/v1/billing-records",
        None,
        Some(&world.key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let rows = page["data"]["rows"].as_array().expect("rows is an array");
    let record = rows
        .iter()
        .find(|row| row["requestId"] == id)
        .expect("the errored turn is on the billing page");
    assert_eq!(record["kind"], "upstream_error", "{record}");
    assert_eq!(record["status"], "errored", "{record}");
    assert_eq!(record["chargedMinor"], 0, "{record}");
    assert!(
        record["failureReason"]
            .as_str()
            .expect("a reason")
            .contains("malformed"),
        "{record}"
    );
}

#[tokio::test]
async fn the_output_ceiling_scales_the_freeze() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    let mut body = simple(&world.model("ok"));
    body["max_tokens"] = json!(7);
    let response = chat(&world.app, &world.key, body).await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);

    // A caller who asks for less output freezes less: two bytes of input, seven tokens, plus the
    // per-message overhead the input bound adds.
    let hold = world.hold(&id).await.expect("the hold is recorded");
    assert_eq!(hold["freeze"], expected_freeze(Some(7)));
    assert_eq!(world.script.seen()[0].body["max_tokens"], 7);
}

#[tokio::test]
async fn content_that_is_not_text_is_refused_without_freezing_anything() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    let response = chat(
        &world.app,
        &world.key,
        json!({
            "model": world.model("ok"),
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "text", "text": "what is this"},
                    {"type": "image_url", "image_url": {"url": "https://example.test/x.png"}},
                ],
            }],
        }),
    )
    .await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["type"], "invalid_request_error");
    assert_eq!(body["error"]["param"], "messages");
    assert!(world.script.seen().is_empty());
    assert!(world.hold(&id).await.is_none(), "nothing was frozen");
    assert_eq!(world.wallet().await.reserved().await.unwrap(), 0);
}

#[tokio::test]
async fn a_model_without_a_price_is_refused() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    let (status, body) = json_of(chat(&world.app, &world.key, simple("not-served")).await).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
    assert_eq!(body["error"]["param"], "model");
    assert!(world.script.seen().is_empty());
}

#[tokio::test]
async fn a_client_that_goes_away_settles_what_it_received() {
    let world = world!(1_000_000);
    world.answers("stall", Answer::Stall);

    let response = chat(
        &world.app,
        &world.key,
        json!({
            "model": world.model("stall"),
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true,
        }),
    )
    .await;
    let id = request_id(&response);
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body();
    // Read the first frame, so part of the answer has been forwarded to this client.
    let frame = body
        .frame()
        .await
        .expect("upstream sent a frame")
        .expect("the frame is readable");
    let frame = frame.into_data().expect("the frame is data");
    assert!(String::from_utf8_lossy(&frame).contains("partial"));

    // The client goes away: hyper drops the body, which cancels the upstream call.
    drop(body);

    let record = world.settlement_within(&id).await;
    assert_eq!(record["kind"], "client_cancelled");
    let charged = record["charged"].as_i64().expect("a charge");
    assert!(charged > 0, "the forwarded part was priced: {record}");
    assert!(charged <= record["freeze"].as_i64().unwrap(), "{record}");
    let wallet = world.wallet().await;
    assert_eq!(wallet.reserved().await.unwrap(), 0);
    assert_eq!(wallet.settled().await.unwrap(), 1_000_000 - charged);
}

/// An OpenAI SDK client hangs up the moment it reads the terminator, and over a real socket that
/// lands while the gateway is appending the settlement. That used to cancel the write with the plan
/// already spent: no entry was written, and the freeze stayed reserved until the sweeper. The bill is
/// upstream's own usage, because the turn upstream finished is the turn the user received.
#[tokio::test]
async fn a_client_that_hangs_up_at_the_terminator_still_gets_its_usage_bill() {
    let world = world!(1_000_000);
    world.answers(
        "stream",
        Answer::Stream {
            usage: true,
            terminated: true,
        },
    );

    // The gateway on a real socket, so the client can hang up the way an SDK does.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds a free port");
    let address = listener.local_addr().expect("the listener has an address");
    let app = world.app.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let mut response = reqwest::Client::new()
        .post(format!("http://{address}/v1/chat/completions"))
        .bearer_auth(&world.key)
        .json(&json!({
            "model": world.model("stream"),
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true,
        }))
        .send()
        .await
        .expect("the gateway answers");
    assert_eq!(response.status(), StatusCode::OK);
    let id = response
        .headers()
        .get("x-oxsum-request-id")
        .expect("every response carries a request id")
        .to_str()
        .expect("the request id is ASCII")
        .to_owned();

    // Read exactly as far as the terminator, then hang up.
    let mut frames = String::new();
    while let Some(chunk) = response.chunk().await.expect("the stream is readable") {
        frames.push_str(&String::from_utf8_lossy(&chunk));
        if frames.contains("[DONE]") {
            break;
        }
    }
    assert!(frames.contains("[DONE]"), "{frames}");
    drop(response);

    // The turn upstream had finished is billed as finished, from its own counts.
    let record = world.settlement_within(&id).await;
    assert_eq!(record["kind"], "usage", "{record}");
    assert_eq!(record["usage"]["inputTokens"], 10);
    assert_eq!(record["usage"]["outputTokens"], 2);
    assert_eq!(record["charged"], 12);
    let wallet = world.wallet().await;
    assert_eq!(wallet.reserved().await.unwrap(), 0);
    assert_eq!(wallet.settled().await.unwrap(), 1_000_000 - 12);
}

/// The same hang-up as the test above, but over an upstream whose body stays open after the
/// terminator — what a real socket looks like. The relay is suspended on the frame *after*
/// `[DONE]` when hyper drops it, so the turn used to settle `client_cancelled` even though
/// upstream had already said everything it would (issue #178).
#[tokio::test]
async fn a_client_that_hangs_up_at_a_lingering_terminator_still_gets_its_usage_bill() {
    let world = world!(1_000_000);
    world.answers("stream", Answer::StreamThenStall);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds a free port");
    let address = listener.local_addr().expect("the listener has an address");
    let app = world.app.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let mut response = reqwest::Client::new()
        .post(format!("http://{address}/v1/chat/completions"))
        .bearer_auth(&world.key)
        .json(&json!({
            "model": world.model("stream"),
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true,
        }))
        .send()
        .await
        .expect("the gateway answers");
    assert_eq!(response.status(), StatusCode::OK);
    let id = response
        .headers()
        .get("x-oxsum-request-id")
        .expect("every response carries a request id")
        .to_str()
        .expect("the request id is ASCII")
        .to_owned();

    // Read exactly as far as the terminator, then hang up — the relay never reaches the
    // end of upstream's body, because there is none.
    let mut frames = String::new();
    while let Some(chunk) = response.chunk().await.expect("the stream is readable") {
        frames.push_str(&String::from_utf8_lossy(&chunk));
        if frames.contains("[DONE]") {
            break;
        }
    }
    assert!(frames.contains("[DONE]"), "{frames}");
    drop(response);

    let record = world.settlement_within(&id).await;
    assert_eq!(record["kind"], "usage", "{record}");
    assert_eq!(record["usage"]["inputTokens"], 10);
    assert_eq!(record["usage"]["outputTokens"], 2);
    assert_eq!(record["charged"], 12);
    let wallet = world.wallet().await;
    assert_eq!(wallet.reserved().await.unwrap(), 0);
    assert_eq!(wallet.settled().await.unwrap(), 1_000_000 - 12);
}

/// A turn that settles normally leaves no watch row behind: the sweeper only ever sees holds
/// whose request never settled.
#[tokio::test]
async fn a_settled_turn_leaves_no_watch_row() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let id = request_id(&response);
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");

    // The settled turn left no watch row: other tests may have in-flight rows of their own, so
    // this checks the request's row rather than the whole table.
    let db = Db::from_pool(world.pool.clone());
    let rows = db
        .stale_open_holds(OffsetDateTime::now_utc() + Duration::from_secs(3600))
        .await
        .expect("lists the watch rows");
    assert!(
        !rows.iter().any(|row| row.request_id == id),
        "the settled turn left a watch row"
    );
}

/// A stalled turn's hold is swept once it passes the timeout: the whole freeze is released and
/// the settlement is recorded as the `swept` anomaly. This is the crash the sweeper exists for —
/// upstream never answered, so without it the freeze would sit reserved forever.
#[tokio::test]
async fn a_stalled_turn_is_swept_when_its_hold_times_out() {
    let world = world!(1_000_000);
    // One sweeper at a time across test binaries: the sweep below must not resolve another
    // binary's aged rows, nor have its own stolen.
    let sweeper = lock_sweeper(&world.pool).await;
    world.answers("stall", Answer::Stall);

    let response = chat(
        &world.app,
        &world.key,
        json!({
            "model": world.model("stall"),
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true,
        }),
    )
    .await;
    let id = request_id(&response);
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body();
    let _ = body.frame().await.expect("a frame").expect("readable");

    // The turn is in flight and watched: the freeze is reserved and the row names the request.
    // Other tests may have in-flight rows of their own, so this checks the request's row.
    let db = Db::from_pool(world.pool.clone());
    let wallet = world.wallet().await;
    assert!(wallet.reserved().await.expect("reserved") > 0);
    let rows = db
        .stale_open_holds(OffsetDateTime::now_utc() + Duration::from_secs(3600))
        .await
        .expect("lists the watch rows");
    assert_eq!(
        rows.iter().filter(|row| row.request_id == id).count(),
        1,
        "the in-flight turn has no watch row"
    );

    // Past the timeout, the sweeper settles it at 0 with kind `swept`. The row is aged on
    // purpose: staleness is global, so the test scopes it with age and other tests' young rows
    // stay untouched.
    let hold_key = format!("req-{id}:hold");
    // The actual gateway stream is still live. Its customer knows the hold
    // key but must not be able to release it or choose a cheaper settlement.
    let reserved = wallet.reserved().await.unwrap();
    let head = wallet.log_size().await.unwrap();
    for actual in [0, 1] {
        let (status, denied) = call(
            &world.app,
            "POST",
            "/api/v1/settlements",
            Some(json!({"holdKey": hold_key, "actualMinor": actual})),
            Some(&world.key),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    }
    assert_eq!(wallet.reserved().await.unwrap(), reserved);
    assert_eq!(wallet.log_size().await.unwrap(), head);
    assert!(db.open_hold(&hold_key).await.unwrap().is_some());
    sqlx::query("UPDATE oxsum.open_holds SET opened_at = $1 WHERE hold_key = $2")
        .bind(OffsetDateTime::now_utc() - Duration::from_secs(3600))
        .bind(&hold_key)
        .execute(db.pool())
        .await
        .expect("ages the watch row");
    let report = sweep_stale_holds(
        &db,
        &world.tenants,
        OffsetDateTime::now_utc() - Duration::from_secs(30 * 60),
        OffsetDateTime::now_utc().date(),
    )
    .await
    .expect("sweeps");
    // Not `== 1`: the count is every world's rows, and one another world left behind is this
    // pass's to resolve as well. What this test owns is checked below.
    assert!(report.resolved >= 1, "the sweep resolved nothing at all");

    let record = world.settlement_within(&id).await;
    assert_eq!(record["kind"], "swept");
    assert_eq!(record["charged"], 0);
    // The row this turn was watched under is gone: the sweep took it with the hold it released.
    let rows = db
        .stale_open_holds(OffsetDateTime::now_utc() + Duration::from_secs(3600))
        .await
        .expect("lists the watch rows");
    assert!(
        !rows.iter().any(|row| row.request_id == id),
        "the swept hold is still watched"
    );
    assert_eq!(wallet.reserved().await.expect("reserved"), 0);
    assert_eq!(wallet.available().await.expect("available"), 1_000_000);
    unlock_sweeper(sweeper).await;
    drop(body);
}

#[tokio::test]
async fn concurrent_turns_cannot_overdraw_the_wallet() {
    let world = world!(1500);
    world.answers("stall", Answer::Stall);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    // The first turn is in flight and holding: its freeze alone is most of the balance.
    let first = chat(
        &world.app,
        &world.key,
        json!({
            "model": world.model("stall"),
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true,
        }),
    )
    .await;
    let first_id = request_id(&first);
    assert_eq!(first.status(), StatusCode::OK);
    let mut body = first.into_body();
    let _ = body.frame().await.expect("a frame").expect("readable");

    // A second turn of the same size cannot be frozen on top of it.
    let second = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (status, refused) = json_of(second).await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{refused}");
    assert_eq!(refused["error"]["code"], "INSUFFICIENT_FUNDS");
    // And it never reached upstream.
    assert_eq!(world.script.seen().len(), 1);

    drop(body);
    let record = world.settlement_within(&first_id).await;
    assert_eq!(record["kind"], "client_cancelled");
    // The refused turn left nothing behind.
    let wallet = world.wallet().await;
    assert_eq!(wallet.reserved().await.unwrap(), 0);
}

/// The load check (issue #235): fifty turns on a three-connection pool, a slow
/// upstream keeping them in flight. Saturation must never answer 500 — a turn
/// that cannot get a connection is refused 429 `POOL_BUSY` with `Retry-After`,
/// so a burst looks like backpressure rather than an outage. `#[ignore]`d by
/// default like `real_upstream`: run it against a local stack with
/// `cargo test -p oxsum-server --test gateway -- --ignored` (needs DATABASE_URL).
#[tokio::test]
#[ignore = "the load check runs on demand against a local stack, see docs/development.md"]
async fn a_saturated_pool_refuses_backpressure_never_a_500() {
    let Some(url) = oxsum_testkit::suite_url!() else {
        eprintln!("DATABASE_URL not set, skipping");
        return;
    };
    // Three connections against fifty concurrent turns: admission and settle
    // each draw several checkouts, so the pool is genuinely saturated.
    let world = world_on_pool(&url, 1_000_000_000, "openai", 3).await;
    world.answers("slow", Answer::Slow { delay_ms: 250 });

    let mut turns = Vec::new();
    for _ in 0..50 {
        let app = world.app.clone();
        let key = world.key.clone();
        let model = world.model("slow");
        turns.push(tokio::spawn(async move {
            chat(
                &app,
                &key,
                json!({
                    "model": model,
                    "messages": [{"role": "user", "content": "hi"}],
                }),
            )
            .await
        }));
    }
    let mut ok = 0;
    let mut busy = 0;
    for turn in turns {
        let response = turn.await.expect("the request task ran");
        let status = response.status();
        assert_ne!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "pool exhaustion must not answer 500"
        );
        assert!(
            status == StatusCode::OK || status == StatusCode::TOO_MANY_REQUESTS,
            "an answer that is neither served nor backpressured: {status}"
        );
        if status == StatusCode::TOO_MANY_REQUESTS {
            // Backpressure carries the way out: a refusal without Retry-After
            // invites the storm the 429 exists to prevent.
            assert!(
                response.headers().get("retry-after").is_some(),
                "a POOL_BUSY refusal names its Retry-After"
            );
            busy += 1;
        } else {
            ok += 1;
        }
    }
    eprintln!("50 concurrent turns: {ok} settled, {busy} refused POOL_BUSY");
}

#[tokio::test]
async fn a_price_change_lands_on_later_requests_and_not_on_the_one_in_flight() {
    let world = world!(1_000_000);
    world.answers("stall", Answer::Stall);

    // A streamed turn on the stalling answer: frozen, in flight, and priced by version 1.
    let first = chat(
        &world.app,
        &world.key,
        json!({
            "model": world.model("stall"),
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true,
        }),
    )
    .await;
    let first_id = request_id(&first);
    assert_eq!(first.status(), StatusCode::OK);
    let mut body = first.into_body();
    let _ = body.frame().await.expect("a frame").expect("readable");

    // The platform admin changes that model's price while the turn is in flight.
    let admin = admin_app(&world);
    let (status, changed) = call(
        &admin,
        "POST",
        &format!("/api/v1/admin/channels/{}/prices", world.channel),
        Some(json!({
            "model": world.model("stall"),
            "inputPricePerMillion": 10_000_000,
            "outputPricePerMillion": 10_000_000,
            "maxOutputTokens": 1000,
        })),
        Some(OPERATOR_TOKEN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["data"]["version"], 2);

    // The turn that was already in flight settles at the version it started on, and says which.
    drop(body);
    let record = world.settlement_within(&first_id).await;
    assert_eq!(record["channel"], world.channel.as_str());
    assert_eq!(record["priceVersion"], 1);
    assert_eq!(record["lines"][0][2], 1_000_000);
    assert_eq!(record["lines"][1][2], 1_000_000);

    // A turn that starts after the change is priced by version 2: the same call, ten times the price.
    world.answers(
        "stall",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let second = chat(&world.app, &world.key, simple(&world.model("stall"))).await;
    let second_id = request_id(&second);
    let (status, forwarded) = json_of(second).await;
    assert_eq!(status, StatusCode::OK, "{forwarded}");
    let record = world
        .settlement(&second_id)
        .await
        .expect("the turn settled");
    assert_eq!(record["priceVersion"], 2);
    assert_eq!(record["lines"][0][2], 10_000_000);
    assert_eq!(record["charged"], 120);
}

#[tokio::test]
async fn the_model_list_is_what_this_deployment_serves() {
    let world = world!(0);
    let request = Request::builder()
        .uri("/v1/models")
        .header("authorization", format!("Bearer {}", world.key))
        .body(Body::empty())
        .expect("the test's own request");
    let (status, body) = json_of(
        world
            .app
            .clone()
            .oneshot(request)
            .await
            .expect("the router answers"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["object"], "list");
    // The list is every priced model in the database, so this test looks for its own rather than
    // assuming it is the only world in there. Its channel is reported as the owner, and the creation
    // time is the version's, not a placeholder.
    let listed = body["data"].as_array().expect("a list of models");
    for name in ["ok", "stream"] {
        let mine = listed
            .iter()
            .find(|model| model["id"] == world.model(name).as_str())
            .unwrap_or_else(|| panic!("{} is listed in {listed:?}", world.model(name)));
        assert_eq!(mine["object"], "model");
        assert_eq!(mine["owned_by"], world.channel.as_str());
        assert!(mine["created"].as_i64().expect("a creation time") > 0);
    }
}

/// An `event`-mode price is a billable code for the metering API, not a model a `/v1`
/// surface can relay — listing it would invite a chat request that can only be refused
/// (issue #180).
#[tokio::test]
async fn the_model_list_leaves_out_event_mode_prices() {
    let world = world!(0);
    let code = world.model("evt");
    let db = Db::from_pool(world.pool.clone());
    db.append_price(
        &world.channel,
        &code,
        oxsum_core::Price {
            input_price_per_million: 1_000_000,
            output_price_per_million: 0,
            max_output_tokens: 0,
            cache_read_price_per_million: None,
            cache_write_5m_price_per_million: None,
            cache_write_1h_price_per_million: None,
            reasoning_price_per_million: None,
            cost_per_request: None,
            upstream: None,
            mode: oxsum_core::BillingMode::Event,
            rules: vec![],
        },
        100,
    )
    .await
    .expect("the event price appends");

    let request = Request::builder()
        .uri("/v1/models")
        .header("authorization", format!("Bearer {}", world.key))
        .body(Body::empty())
        .expect("the test's own request");
    let (status, body) = json_of(
        world
            .app
            .clone()
            .oneshot(request)
            .await
            .expect("the router answers"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let listed = body["data"].as_array().expect("a list of models");
    assert!(
        listed.iter().all(|model| model["id"] != code.as_str()),
        "an event-mode price is not a servable model: {listed:?}"
    );
    // Chat prices on the same channel still list.
    assert!(
        listed
            .iter()
            .any(|model| model["id"] == world.model("ok").as_str())
    );
}

#[tokio::test]
async fn a_deployment_whose_key_is_missing_refuses_to_start() {
    let world = world!(1_000_000);
    // The database holds channels, and a deployment built without the key that seals their
    // credentials cannot open any of them. It says so at startup instead of answering every relayed
    // request with a 500 for a mistake of the operator's.
    let error = oxsum_server::prepare(
        &Db::from_pool(world.pool.clone()),
        &Config::new(Signup::Open, None),
    )
    .await
    .expect_err("a deployment that cannot open its channels must not start");
    let error = error.to_string();
    assert!(error.contains("OXSUM_SECRET_KEY"), "{error}");
}

#[tokio::test]
async fn a_key_spend_limit_is_refused_before_upstream_is_contacted() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    // Cap the key below what a turn freezes: the wallet could cover it, the key may not.
    let (status, body) = call(
        &world.app,
        "PATCH",
        &format!("/api/v1/org/keys/{}", world.key_id),
        Some(json!({"spendLimitMinor": 100})),
        Some(&world.session),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["error"]["type"], "insufficient_quota");
    assert_eq!(body["error"]["code"], "KEY_LIMIT_EXCEEDED");
    // The message names the numbers, so the caller can act on it.
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("100"), "{message}");
    // Nothing was frozen, and upstream never heard about it.
    assert!(world.script.seen().is_empty());
    let wallet = world.wallet().await;
    assert_eq!(wallet.reserved().await.unwrap(), 0);
}

/// A key's `modelAllowlist` gates the gateway: a model it does not name answers 403 in the
/// OpenAI shape, upstream never hears about it and nothing is frozen — while the listed
/// model passes, and the generic `/holds` endpoint is not a model call at all.
#[tokio::test]
async fn a_model_allowlist_gates_the_gateway() {
    let world = world!(10_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    world.answers(
        "stream",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    // Allow only the world's "ok" model.
    let (status, body) = call(
        &world.app,
        "PATCH",
        &format!("/api/v1/org/keys/{}", world.key_id),
        Some(json!({"modelAllowlist": [world.model("ok")]})),
        Some(&world.session),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The listed model still flows end to end.
    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(world.script.seen().len(), 1);

    // Another priced model — real, served by this deployment — is forbidden.
    let response = chat(&world.app, &world.key, simple(&world.model("stream"))).await;
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["type"], "permission_error");
    assert_eq!(body["error"]["code"], "FORBIDDEN");
    // Upstream was never asked and no money moved.
    assert_eq!(world.script.seen().len(), 1);
    assert_eq!(world.wallet().await.reserved().await.unwrap(), 0);

    // Raw holds are forbidden even when a key has a model allowlist.
    let (status, body) = call(
        &world.app,
        "POST",
        "/api/v1/holds",
        Some(json!({"idempotencyKey": "modelless", "amountMinor": 100})),
        Some(&world.key),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // Clearing the list lets every model through again.
    let (status, body) = call(
        &world.app,
        "PATCH",
        &format!("/api/v1/org/keys/{}", world.key_id),
        Some(json!({"modelAllowlist": null})),
        Some(&world.session),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let response = chat(&world.app, &world.key, simple(&world.model("stream"))).await;
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// A key's `requestsPerMinute` is spent at admission: the second request inside
/// the minute answers 429 in OpenAI's `rate_limit_exceeded` shape, carries the
/// backoff headers, and never reaches upstream — a new turn is a new request,
/// so a client retry rightly spends another slot.
#[tokio::test]
async fn a_requests_per_minute_cap_refuses_the_next_request() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    let (status, body) = call(
        &world.app,
        "PATCH",
        &format!("/api/v1/org/keys/{}", world.key_id),
        Some(json!({"requestsPerMinute": 1})),
        Some(&world.session),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The first fits inside the window and flows end to end.
    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(world.script.seen().len(), 1);

    // The second is refused at admission, before a price or a hold exists.
    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(response.headers().get("retry-after").is_some());
    assert_eq!(response.headers().get("x-ratelimit-limit").unwrap(), "1");
    let (_, body) = json_of(response).await;
    assert_eq!(body["error"]["type"], "rate_limit_exceeded");
    assert_eq!(body["error"]["code"], "RATE_LIMITED");
    // Upstream never heard about it and no money moved.
    assert_eq!(world.script.seen().len(), 1);
    assert_eq!(world.wallet().await.reserved().await.unwrap(), 0);
}

/// A key's `maxConcurrentHolds` caps reservations outstanding at once: a second
/// turn while one holds answers 429 `TOO_MANY_HOLDS`, the slot frees when the
/// first settles, and upstream is never asked.
#[tokio::test]
async fn a_max_concurrent_holds_cap_refuses_the_extra_turn() {
    let world = world!(10_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    world.answers("stall", Answer::Stall);

    let (status, body) = call(
        &world.app,
        "PATCH",
        &format!("/api/v1/org/keys/{}", world.key_id),
        Some(json!({"maxConcurrentHolds": 1})),
        Some(&world.session),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // One stalled stream keeps its hold open for the whole turn. It must be a
    // streaming request: a buffered call would wait on the body forever.
    let stalled = chat(
        &world.app,
        &world.key,
        json!({
            "model": world.model("stall"),
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true,
        }),
    )
    .await;
    let stall_id = request_id(&stalled);
    assert_eq!(stalled.status(), StatusCode::OK);

    // A second request cannot fit beside it.
    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let (_, body) = json_of(response).await;
    assert_eq!(body["error"]["type"], "rate_limit_exceeded");
    assert_eq!(body["error"]["code"], "TOO_MANY_HOLDS");
    assert_eq!(world.script.seen().len(), 1);

    // Dropping the stream is the client going away: the turn settles what it
    // received, the pending debit frees, and the cap lets the next turn in.
    drop(stalled);
    world.settlement_within(&stall_id).await;
    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
}

// ── the token window (issue #203) ────────────────────────────────────────────

/// The settled tokens a turn burned roll into the key's trailing-minute window:
/// `input + output` of the settle lands in `oxsum.tpm_windows` inside the same
/// transaction, so the durable sum is what admission reads back.
#[tokio::test]
async fn settled_usage_accrues_the_token_window() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let key_id: uuid::Uuid = world.key_id.parse().unwrap();
    async fn settled_of(pool: &sqlx::PgPool, key_id: uuid::Uuid) -> i64 {
        sqlx::query_scalar::<_, Option<i64>>(
            "SELECT sum(tokens)::bigint FROM oxsum.tpm_windows WHERE key_id = $1",
        )
        .bind(key_id)
        .fetch_one(pool)
        .await
        .expect("the window reads")
        .unwrap_or(0)
    }

    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        settled_of(&world.pool, key_id).await,
        12,
        "the settle wrote its 10+2 tokens into the window"
    );

    // A second turn settles beside the first: the window accumulates.
    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(settled_of(&world.pool, key_id).await, 24);
}

/// A key's `tokensPerMinute` is judged at admission: the window-actual plus this
/// request's estimate over the cap is refused 429 `TOKENS_PER_MINUTE` in
/// OpenAI's `rate_limit_exceeded` shape — upstream never asked, nothing frozen.
#[tokio::test]
async fn a_tokens_per_minute_cap_refuses_the_request_over_estimate() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let key_id: uuid::Uuid = world.key_id.parse().unwrap();

    let (status, body) = call(
        &world.app,
        "PATCH",
        &format!("/api/v1/org/keys/{}", world.key_id),
        Some(json!({"tokensPerMinute": 1_000_000})),
        Some(&world.session),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Seed the window near the cap — what settled turns would have left.
    sqlx::query(
        "INSERT INTO oxsum.tpm_windows (key_id, window_start, tokens) \
         VALUES ($1, date_trunc('second', now()), 999_999)",
    )
    .bind(key_id)
    .execute(&world.pool)
    .await
    .expect("the window row lands");

    // The request's own estimate (input bound + output bound) pushes over the
    // cap: refused at admission, before upstream or a hold.
    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(response.headers().get("retry-after").is_some());
    assert_eq!(
        response.headers().get("x-ratelimit-limit").unwrap(),
        "1000000"
    );
    let (_, body) = json_of(response).await;
    assert_eq!(body["error"]["type"], "rate_limit_exceeded");
    assert_eq!(body["error"]["code"], "TOKENS_PER_MINUTE");
    assert!(world.script.seen().is_empty(), "upstream never heard");
    assert_eq!(world.wallet().await.reserved().await.unwrap(), 0);
}

/// The window is a trailing minute: rows aged past it stop counting, so a key
/// that was over cap admits again once its settled tokens age out — the test
/// writes the rows back past the minute rather than waiting a wall-clock one.
#[tokio::test]
async fn the_token_window_ages_out_and_admits_again() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let key_id: uuid::Uuid = world.key_id.parse().unwrap();

    // The cap clears one turn's estimate (~1000 output bound) but not the seeded
    // 1000 settled tokens plus it: 0 + ~1000 admits, 1000 + ~1000 refuses.
    let (status, _) = call(
        &world.app,
        "PATCH",
        &format!("/api/v1/org/keys/{}", world.key_id),
        Some(json!({"tokensPerMinute": 1500})),
        Some(&world.session),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Over the cap but inside the window: refused.
    sqlx::query(
        "INSERT INTO oxsum.tpm_windows (key_id, window_start, tokens) \
         VALUES ($1, date_trunc('second', now()), 1000)",
    )
    .bind(key_id)
    .execute(&world.pool)
    .await
    .expect("the window row lands");
    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);

    // Age the row past the trailing minute: deleting it stands in for the
    // wall-clock minute no test waits through, and the same request now admits.
    sqlx::query("DELETE FROM oxsum.tpm_windows WHERE key_id = $1")
        .bind(key_id)
        .execute(&world.pool)
        .await
        .expect("the row ages out");
    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
}

/// RPM and TPM compose on one key without leaking into each other: an RPM
/// refusal spends no token window (the turn never ran), and a turn under both
/// caps is refused by whichever admits first — here the request allowance.
#[tokio::test]
async fn rpm_and_tpm_compose_without_leaking() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let key_id: uuid::Uuid = world.key_id.parse().unwrap();

    let (status, _) = call(
        &world.app,
        "PATCH",
        &format!("/api/v1/org/keys/{}", world.key_id),
        Some(json!({"requestsPerMinute": 1, "tokensPerMinute": 1_000_000})),
        Some(&world.session),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // The first turn fits both windows and settles its tokens.
    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);

    // The second hits the request allowance first — RPM consumes at admission
    // and TPM never sees a turn that never ran.
    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (_, body) = json_of(response).await;
    assert_eq!(body["error"]["code"], "RATE_LIMITED");
    let window: i64 = sqlx::query_scalar::<_, Option<i64>>(
        "SELECT sum(tokens)::bigint FROM oxsum.tpm_windows WHERE key_id = $1",
    )
    .bind(key_id)
    .fetch_one(&world.pool)
    .await
    .unwrap()
    .unwrap_or(0);
    assert_eq!(
        window, 12,
        "the refused turn wrote nothing into the token window"
    );
}

// ── tag-scoped token buckets (issue #209) ────────────────────────────────────

/// A tagged chat request: `simple` plus the `metadata` the scope reads.
fn tagged(model: &str, tag: &str, value: &str) -> Value {
    json!({
        "model": model,
        "messages": [{"role": "user", "content": "hi"}],
        "metadata": {tag: value},
    })
}

/// The settled tokens one named bucket holds, straight from `oxsum.tpm_windows`.
async fn scoped_settled(pool: &sqlx::PgPool, key_id: uuid::Uuid, scope: &str) -> i64 {
    sqlx::query_scalar::<_, Option<i64>>(
        "SELECT sum(tokens)::bigint FROM oxsum.tpm_windows WHERE key_id = $1 AND scope = $2",
    )
    .bind(key_id)
    .bind(scope)
    .fetch_one(pool)
    .await
    .expect("the scoped window reads")
    .unwrap_or(0)
}

/// `each` fans the allowance out per tag value: a tagged settle lands in its own
/// value's bucket, and when that bucket caps only the turns carrying *that*
/// value are refused — the other values' buckets stay open.
#[tokio::test]
async fn an_each_scope_refuses_only_the_capped_value() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let key_id: uuid::Uuid = world.key_id.parse().unwrap();

    // `team` fans out per value at 1500 a minute; `region` aggregates at 1M.
    let (status, body) = call(
        &world.app,
        "PATCH",
        &format!("/api/v1/org/keys/{}", world.key_id),
        Some(json!({
            "tokensPerMinuteScopes": {"team": {"each": 1500}}
        })),
        Some(&world.session),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["tokensPerMinuteScopes"]["team"]["each"], 1500,
        "the scope round-trips on the key"
    );

    // A `team=red` turn settles: its 12 tokens land in the `tag:team=red` bucket
    // beside the plain window.
    let response = chat(
        &world.app,
        &world.key,
        tagged(&world.model("ok"), "team", "red"),
    )
    .await;
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        scoped_settled(&world.pool, key_id, "tag:team=red").await,
        12
    );
    assert_eq!(
        scoped_settled(&world.pool, key_id, "tag:team=blue").await,
        0,
        "the settle fanned out only into its own value's bucket"
    );

    // Seed `red` over the cap — what its settled turns would have left: the
    // bucket tops up to 1500 of 1500 (the turn's own 12 may share the truncated
    // second, so the seed upserts rather than collide on the primary key).
    sqlx::query(
        "INSERT INTO oxsum.tpm_windows (key_id, scope, window_start, tokens) \
         VALUES ($1, 'tag:team=red', date_trunc('second', now()), 1490) \
         ON CONFLICT (key_id, scope, window_start) DO UPDATE SET \
             tokens = tpm_windows.tokens + EXCLUDED.tokens",
    )
    .bind(key_id)
    .execute(&world.pool)
    .await
    .expect("the scoped row lands");

    // `red` is refused — its bucket plus this estimate is over 1500.
    let response = chat(
        &world.app,
        &world.key,
        tagged(&world.model("ok"), "team", "red"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let (_, body) = json_of(response).await;
    assert_eq!(body["error"]["code"], "TOKENS_PER_MINUTE");

    // `blue` is still open: its own bucket has room.
    let response = chat(
        &world.app,
        &world.key,
        tagged(&world.model("ok"), "team", "blue"),
    )
    .await;
    let (status, _) = json_of(response).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the other value's bucket stayed open"
    );
}

/// `concrete` pins one named value: only a turn carrying exactly that value
/// accrues into the pinned bucket, and only it is refused when the bucket caps.
#[tokio::test]
async fn a_concrete_scope_counts_only_the_pinned_value() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let key_id: uuid::Uuid = world.key_id.parse().unwrap();

    let (status, _) = call(
        &world.app,
        "PATCH",
        &format!("/api/v1/org/keys/{}", world.key_id),
        Some(json!({
            "tokensPerMinuteScopes": {"tier": {"concrete": "free", "tokensPerMinute": 1500}}
        })),
        Some(&world.session),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // `tier=free` accrues into the pinned bucket; `tier=pro` lands nowhere but
    // the plain window.
    let response = chat(
        &world.app,
        &world.key,
        tagged(&world.model("ok"), "tier", "free"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let response = chat(
        &world.app,
        &world.key,
        tagged(&world.model("ok"), "tier", "pro"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        scoped_settled(&world.pool, key_id, "tag:tier=free").await,
        12,
        "only the pinned value accrued"
    );
    assert_eq!(scoped_settled(&world.pool, key_id, "tag:tier=pro").await, 0);
}

/// `total` aggregates the whole tag: whatever value the turn carries, the bucket
/// is `tag:region`, so two values fill one cap between them.
#[tokio::test]
async fn a_total_scope_aggregates_every_value() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let key_id: uuid::Uuid = world.key_id.parse().unwrap();

    let (status, _) = call(
        &world.app,
        "PATCH",
        &format!("/api/v1/org/keys/{}", world.key_id),
        Some(json!({
            "tokensPerMinuteScopes": {"region": {"total": 1500}}
        })),
        Some(&world.session),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // `us` and `eu` both land in `tag:region` — the value never names a bucket.
    for region in ["us", "eu"] {
        let response = chat(
            &world.app,
            &world.key,
            tagged(&world.model("ok"), "region", region),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
    }
    assert_eq!(
        scoped_settled(&world.pool, key_id, "tag:region").await,
        24,
        "both values aggregated into the one bucket"
    );

    // Fill the aggregate over the cap: any region is now refused, because they
    // share the one bucket (upserted — a settle may share the truncated second).
    sqlx::query(
        "INSERT INTO oxsum.tpm_windows (key_id, scope, window_start, tokens) \
         VALUES ($1, 'tag:region', date_trunc('second', now()), 1490) \
         ON CONFLICT (key_id, scope, window_start) DO UPDATE SET \
             tokens = tpm_windows.tokens + EXCLUDED.tokens",
    )
    .bind(key_id)
    .execute(&world.pool)
    .await
    .expect("the scoped row lands");
    let response = chat(
        &world.app,
        &world.key,
        tagged(&world.model("ok"), "region", "us"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
}

/// A scope a turn never selects leaves the plain window alone: an untagged turn
/// accrues into `scope=''` only, and is bounded by `tokensPerMinute` alone —
/// tag scopes read the tag, they do not invent one.
#[tokio::test]
async fn an_untagged_turn_ignores_the_scopes() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let key_id: uuid::Uuid = world.key_id.parse().unwrap();

    let (status, _) = call(
        &world.app,
        "PATCH",
        &format!("/api/v1/org/keys/{}", world.key_id),
        Some(json!({
            "tokensPerMinuteScopes": {"team": {"each": 1500}}
        })),
        Some(&world.session),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(scoped_settled(&world.pool, key_id, "").await, 12);
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM oxsum.tpm_windows WHERE key_id = $1 AND scope <> ''",
    )
    .bind(key_id)
    .fetch_one(&world.pool)
    .await
    .unwrap();
    assert_eq!(total, 0, "an untagged turn wrote no scoped row");
}

// ── request-level idempotency (issue #132) ───────────────────────────────────

/// A chat request carrying an `Idempotency-Key` header.
async fn chat_idem(app: &Router, key: &str, idem: &str, body: Value) -> Response {
    let request = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {key}"))
        .header("idempotency-key", idem)
        .body(Body::from(body.to_string()))
        .expect("the test's own request");
    app.clone()
        .oneshot(request)
        .await
        .expect("the router answers")
}

/// Whether the response was answered from the idempotency record.
fn replayed(response: &Response) -> bool {
    response.headers().get("idempotent-replayed").is_some()
}

#[tokio::test]
async fn a_retried_turn_replays_its_answer_without_running_again() {
    let world = world!(1_000_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let body = simple(&world.model("ok"));

    let first = chat_idem(&world.app, &world.key, "turn-1", body.clone()).await;
    let first_id = request_id(&first);
    let (status, answer) = json_of(first).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["object"], "chat.completion");

    // The retry is the same turn: the stored body, the original request id, and
    // upstream was never asked twice.
    let second = chat_idem(&world.app, &world.key, "turn-1", body).await;
    assert!(replayed(&second));
    assert_eq!(request_id(&second), first_id);
    let (status, replay) = json_of(second).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replay, answer);
    assert_eq!(world.script.seen().len(), 1);

    // And it billed once: the settlement under the original request id stands alone.
    assert_eq!(world.settlement(&first_id).await.unwrap()["charged"], 12);
}

#[tokio::test]
async fn a_streamed_turn_replays_its_settled_receipt() {
    let world = world!(1_000_000_000);
    world.answers(
        "stream",
        Answer::Stream {
            usage: true,
            terminated: true,
        },
    );
    let body = json!({
        "model": world.model("stream"),
        "messages": [{"role": "user", "content": "hi"}],
        "stream": true,
    });

    let first = chat_idem(&world.app, &world.key, "stream-1", body.clone()).await;
    let first_id = request_id(&first);
    assert_eq!(first.status(), StatusCode::OK);
    // Consuming the body to its end is what finishes the turn's settlement.
    let bytes = first
        .into_body()
        .collect()
        .await
        .expect("the stream is read")
        .to_bytes();
    assert!(String::from_utf8_lossy(&bytes).contains("data: [DONE]"));

    // A stream cannot be replayed byte for byte, so the retry answers the
    // settled receipt: what the turn charged, under the original request id.
    let second = chat_idem(&world.app, &world.key, "stream-1", body).await;
    assert!(replayed(&second));
    assert_eq!(request_id(&second), first_id);
    let (status, receipt) = json_of(second).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(receipt["object"], "oxsum.receipt");
    assert_eq!(receipt["requestId"], first_id);
    assert_eq!(receipt["chargedMinor"], 12);
    assert_eq!(receipt["usage"]["inputTokens"], 10);
    assert_eq!(world.script.seen().len(), 1);
}

#[tokio::test]
async fn a_retry_landing_mid_turn_is_in_flight() {
    let world = world!(1_000_000_000);
    world.answers("stall", Answer::Stall);
    let body = json!({
        "model": world.model("stall"),
        "messages": [{"role": "user", "content": "hi"}],
        "stream": true,
    });

    // The first turn is still streaming when the retry arrives.
    let first = chat_idem(&world.app, &world.key, "flight-1", body.clone()).await;
    assert_eq!(first.status(), StatusCode::OK);
    let first_id = request_id(&first);

    let second = chat_idem(&world.app, &world.key, "flight-1", body).await;
    assert_eq!(second.status(), StatusCode::CONFLICT);
    let (_, error) = json_of(second).await;
    assert_eq!(error["error"]["code"], "IDEMPOTENCY_IN_FLIGHT");
    assert_eq!(world.script.seen().len(), 1);

    // The client going away settles the turn; a later retry finds the receipt.
    drop(first);
    world.settlement_within(&first_id).await;
    world.idempotency_within(&first_id).await;
    let third = chat_idem(
        &world.app,
        &world.key,
        "flight-1",
        json!({
            "model": world.model("stall"),
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true,
        }),
    )
    .await;
    assert!(replayed(&third));
    let (status, receipt) = json_of(third).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(receipt["requestId"], first_id);
}

#[tokio::test]
async fn a_claimed_key_with_a_different_body_is_a_mismatch() {
    let world = world!(1_000_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    let first = chat_idem(
        &world.app,
        &world.key,
        "same-key",
        simple(&world.model("ok")),
    )
    .await;
    let (status, _) = json_of(first).await;
    assert_eq!(status, StatusCode::OK);

    let second = chat_idem(
        &world.app,
        &world.key,
        "same-key",
        json!({"model": world.model("ok"), "messages": [{"role": "user", "content": "different"}]}),
    )
    .await;
    assert_eq!(second.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let (_, error) = json_of(second).await;
    assert_eq!(error["error"]["code"], "IDEMPOTENCY_MISMATCH");
    assert_eq!(world.script.seen().len(), 1);
}

#[tokio::test]
async fn a_refusal_before_the_wallet_releases_its_key() {
    let world = world!(0);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let body = simple(&world.model("ok"));

    // The empty wallet cannot cover the freeze: 402, and the claim is released
    // rather than stored — nothing was billed, so a corrected retry runs.
    let first = chat_idem(&world.app, &world.key, "retry-1", body.clone()).await;
    assert_eq!(first.status(), StatusCode::PAYMENT_REQUIRED);

    call(
        &world.app,
        "POST",
        "/__test/funding",
        Some(json!({"idempotencyKey": "fix-1", "amountMinor": 1_000_000_000})),
        Some(&world.key),
    )
    .await;

    let second = chat_idem(&world.app, &world.key, "retry-1", body).await;
    assert!(!replayed(&second));
    let (status, _) = json_of(second).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(world.script.seen().len(), 1);
}

/// The `/metrics` scrape sees the turn end to end: the hold, the settlement, the charge and
/// the tokens, plus the upstream latency histogram — all on the registry this app owns.
#[tokio::test]
async fn a_scrape_counts_the_settled_turn() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);

    let document = scrape(&world.app).await;
    let sample = |name: &str, label: &str| -> f64 {
        document
            .lines()
            .find(|line| line.starts_with(name) && line.contains(label))
            .and_then(|line| line.rsplit(' ').next()?.parse().ok())
            .unwrap_or_else(|| panic!("{name} with {label} is reported:\n{document}"))
    };
    // One hold on this world's channel and model, one settlement of kind `usage` at 12
    // minor units, and the settled tokens the usage report carried.
    assert_eq!(
        sample(
            "oxsum_gateway_holds_total",
            &format!("model=\"{}\"", world.model("ok")),
        ),
        1.0
    );
    assert_eq!(
        sample("oxsum_gateway_settlements_total", "kind=\"usage\""),
        1.0
    );
    assert_eq!(sample("oxsum_gateway_charged_minor_total", ""), 12.0);
    assert_eq!(
        sample("oxsum_gateway_tokens_total", "direction=\"input\""),
        10.0
    );
    assert_eq!(
        sample("oxsum_gateway_tokens_total", "direction=\"output\""),
        2.0
    );
    assert_eq!(
        sample("oxsum_upstream_response_seconds_count", "result=\"ok\""),
        1.0
    );
    // The gauge reads the shared table — other worlds' in-flight holds are not this test's
    // to assert on, only that the gauge is reported at all.
    document
        .lines()
        .find(|line| line.starts_with("oxsum_open_holds"))
        .expect("the open-holds gauge is reported");
}

/// The response head carries the freeze and the runway (P4-3): a non-streamed
/// answer also stamps the settled charge, because the settlement lands before
/// the answer goes out.
#[tokio::test]
async fn the_answer_says_what_it_cost_without_customer_balance() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let header = |name: &str| -> i64 {
        response
            .headers()
            .get(name)
            .unwrap_or_else(|| panic!("the {name} header is set"))
            .to_str()
            .expect("the header is ASCII")
            .parse()
            .expect("the header is a number")
    };
    let freeze = expected_freeze(None);
    assert_eq!(header("x-oxsum-freeze-minor"), freeze);
    assert!(response.headers().get("x-oxsum-balance-minor").is_none());
    assert_eq!(header("x-oxsum-charged-minor"), 12);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
}

/// A streamed answer's head went out before the turn settled, so the charge
/// arrives as an HTTP trailer — the one channel that does not touch the
/// OpenAI stream's own bytes (P4-3).
#[tokio::test]
async fn a_streamed_answer_reports_its_charge_in_a_trailer() {
    let world = world!(1_000_000);
    world.answers(
        "stream",
        Answer::Stream {
            usage: true,
            terminated: true,
        },
    );

    let response = chat(
        &world.app,
        &world.key,
        json!({
            "model": world.model("stream"),
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true,
        }),
    )
    .await;
    let freeze = expected_freeze(None);
    assert_eq!(
        response
            .headers()
            .get("x-oxsum-freeze-minor")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<i64>().ok()),
        Some(freeze)
    );
    assert_eq!(
        response
            .headers()
            .get("x-oxsum-balance-minor")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<i64>().ok()),
        None
    );
    // The settled charge is announced as a trailer, not stamped on the head.
    assert_eq!(
        response
            .headers()
            .get("trailer")
            .and_then(|value| value.to_str().ok()),
        Some("x-oxsum-charged-minor")
    );
    assert!(
        response.headers().get("x-oxsum-charged-minor").is_none(),
        "the head cannot know the charge yet"
    );
    let collected = response
        .into_body()
        .collect()
        .await
        .expect("collects the body");
    let trailers = collected.trailers().expect("the trailer block is sent");
    assert_eq!(
        trailers
            .get("x-oxsum-charged-minor")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<i64>().ok()),
        Some(12),
        "the trailer carries the settled charge: {trailers:?}"
    );
}

/// A refusal that happened after the hold still says the cost: the whole
/// freeze went back, so the settled charge is zero (P4-3).
#[tokio::test]
async fn a_post_hold_refusal_reports_a_zero_charge() {
    let world = world!(1_000_000);
    world.answers(
        "refuse",
        Answer::Refuse {
            status: 500,
            body: json!({"error": {"message": "model overloaded", "type": "api_error"}}),
        },
    );

    let response = chat(&world.app, &world.key, simple(&world.model("refuse"))).await;
    let freeze = expected_freeze(None);
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(
        response
            .headers()
            .get("x-oxsum-charged-minor")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<i64>().ok()),
        Some(0)
    );
    assert_eq!(
        response
            .headers()
            .get("x-oxsum-freeze-minor")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<i64>().ok()),
        Some(freeze)
    );
}

// ── the Anthropic surface ────────────────────────────────────────────────────

/// A messages turn on an `anthropic` channel freezes, forwards in Anthropic's
/// spelling (`/messages`, `x-api-key`, `anthropic-version`), and settles against
/// the normalized usage — cache counts folded into the input total (P5-1).
#[tokio::test]
async fn an_anthropic_turn_freezes_then_settles_against_its_usage() {
    let world = world!(1_000_000, "anthropic");
    world.answers(
        "ok",
        Answer::Messages {
            usage: Some(json!({
                "input_tokens": 10,
                "output_tokens": 2,
                "cache_read_input_tokens": 4,
                "cache_creation_input_tokens": 6,
                "cache_creation": {
                    "ephemeral_5m_input_tokens": 4,
                    "ephemeral_1h_input_tokens": 2,
                },
            })),
        },
    );

    let response = messages(&world.app, &world.key, simple_message(&world.model("ok"))).await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    // The message is passed through untouched, in Anthropic's shape.
    assert_eq!(body["type"], "message");
    assert_eq!(body["content"][0]["text"], "Hello there");

    // Upstream saw the protocol's own path and credential spelling, the
    // caller's version header, and the freeze's output ceiling.
    let seen = world.script.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].api_key.as_deref(), Some("upstream-secret"));
    assert_eq!(seen[0].anthropic_version.as_deref(), Some("2023-06-01"));
    assert!(seen[0].authorization.is_none());
    assert_eq!(seen[0].body["max_tokens"], 100);

    // Anthropic's input excludes the cache counts; the billed input folds them
    // in: 10 + 4 + 6 = 20 input tokens, 2 output, at one minor unit each.
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    assert_eq!(record["usage"]["inputTokens"], 20);
    assert_eq!(record["usage"]["cachedTokens"], 4);
    assert_eq!(record["usage"]["cacheWrite5mTokens"], 4);
    assert_eq!(record["usage"]["cacheWrite1hTokens"], 2);
    assert_eq!(record["usage"]["outputTokens"], 2);
    assert_eq!(record["charged"], 22);
}

/// A streamed Anthropic turn merges `message_start`'s input side with
/// `message_delta`'s cumulative output, relays the events unchanged, ends on
/// `message_stop`, and reports the charge as a trailer.
#[tokio::test]
async fn an_anthropic_stream_merges_the_usage_reports() {
    let world = world!(1_000_000, "anthropic");
    world.answers("stream", Answer::MessagesStream { terminated: true });

    let mut request = simple_message(&world.model("stream"));
    request["stream"] = json!(true);
    let response = messages(&world.app, &world.key, request).await;
    let id = request_id(&response);
    assert_eq!(response.status(), StatusCode::OK);
    let collected = response
        .into_body()
        .collect()
        .await
        .expect("collects the stream");
    let text = String::from_utf8(collected.to_bytes().to_vec()).expect("utf-8 frames");
    assert!(text.contains("event: message_start"), "{text}");
    assert!(text.contains("text_delta"), "{text}");
    assert!(text.contains("message_stop"), "{text}");
    assert!(!text.contains("[DONE]"), "{text}");

    // 40 + 8 + 2 = 50 input tokens, 4 output — merged across the two events.
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    assert_eq!(record["usage"]["inputTokens"], 50);
    assert_eq!(record["usage"]["cachedTokens"], 8);
    assert_eq!(record["usage"]["outputTokens"], 4);
    assert_eq!(record["charged"], 54);
}

/// A media block has no computable input bound: the refusal is 400 in
/// Anthropic's error envelope — `type: "error"`, with oxsum's code kept.
#[tokio::test]
async fn an_anthropic_refusal_answers_in_anthropics_shape() {
    let world = world!(1_000_000, "anthropic");
    let response = messages(
        &world.app,
        &world.key,
        json!({
            "model": world.model("ok"),
            "max_tokens": 10,
            "messages": [{"role": "user", "content": [
                {"type": "image", "source": {"type": "base64", "data": "…"}},
            ]}],
        }),
    )
    .await;
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["type"], "error");
    assert_eq!(body["error"]["type"], "invalid_request_error");
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
    // Nothing was asked of upstream.
    assert!(world.script.seen().is_empty());
}

/// A model an `openai` channel serves is not served on the Anthropic surface:
/// surfaces are protocol-native, never translated.
#[tokio::test]
async fn a_model_is_not_served_across_protocols() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    let response = messages(&world.app, &world.key, simple_message(&world.model("ok"))).await;
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["type"], "error");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not served")
    );
    assert!(world.script.seen().is_empty());
}

/// Upstream's own anthropic refusal passes through unchanged — the gateway
/// answers 502, the body is upstream's `type: "error"` object, and the settled
/// charge is zero.
#[tokio::test]
async fn an_anthropic_upstream_error_is_passed_through() {
    let world = world!(1_000_000, "anthropic");
    world.answers(
        "refuse",
        Answer::MessagesRefuse {
            status: 529,
            body: json!({"type": "error", "error": {"type": "overloaded_error", "message": "overloaded"}}),
        },
    );

    let response = messages(
        &world.app,
        &world.key,
        simple_message(&world.model("refuse")),
    )
    .await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(body["type"], "error");
    assert_eq!(body["error"]["type"], "overloaded_error");
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "upstream_error");
    assert_eq!(record["charged"], 0);
}

// ── the Gemini surface (issue #494) ──────────────────────────────────────────

/// A `generateContent` turn on a `gemini` channel freezes, forwards in Gemini's
/// spelling (`models/{model}:generateContent`, `x-goog-api-key`), and settles
/// against the normalized `usageMetadata` — the thinking share folded into the
/// output side, the tool-use share into the input.
#[tokio::test]
async fn a_gemini_turn_freezes_then_settles_against_its_usage() {
    let world = world!(1_000_000, "gemini");
    world.answers(
        "ok",
        Answer::Gemini {
            usage: Some(json!({
                "promptTokenCount": 10,
                "toolUsePromptTokenCount": 4,
                "candidatesTokenCount": 2,
                "thoughtsTokenCount": 3,
                "cachedContentTokenCount": 5,
                "totalTokenCount": 19,
            })),
        },
    );

    let response = gemini(
        &world.app,
        &world.key,
        &world.model("ok"),
        simple_gemini(),
        false,
    )
    .await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["candidates"][0]["content"]["parts"][0]["text"],
        "Hello there"
    );

    // Upstream saw the model's name in the path, the credential in Gemini's
    // spelling, and the freeze's ceiling under generationConfig.
    let seen = world.script.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].goog_api_key.as_deref(), Some("upstream-secret"));
    assert!(seen[0].api_key.is_none());
    assert!(seen[0].authorization.is_none());
    assert_eq!(seen[0].body["generationConfig"]["maxOutputTokens"], 100);

    // (10 + 4) input and (2 + 3) output tokens at one minor unit each.
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    assert_eq!(record["usage"]["inputTokens"], 14);
    assert_eq!(record["usage"]["outputTokens"], 5);
    assert_eq!(record["usage"]["cachedTokens"], 5);
    assert_eq!(record["usage"]["reasoningTokens"], 3);
    assert_eq!(record["charged"], 19);
}

/// A `streamGenerateContent` turn relays Gemini's events unchanged, ends on the
/// candidate's `finishReason` — there is no `[DONE]` — and reports the charge
/// as a trailer.
#[tokio::test]
async fn a_gemini_stream_ends_on_the_finish_reason() {
    let world = world!(1_000_000, "gemini");
    world.answers("stream", Answer::GeminiStream { terminated: true });

    let response = gemini(
        &world.app,
        &world.key,
        &world.model("stream"),
        simple_gemini(),
        true,
    )
    .await;
    let id = request_id(&response);
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("text/event-stream")
    );
    let body = text_of(response).await;
    assert!(body.contains("\"text\":\"Hello\""), "{body}");
    assert!(body.contains("finishReason"), "{body}");
    // Gemini has no `[DONE]` sentinel, and the gateway does not synthesize one.
    assert!(!body.contains("[DONE]"), "{body}");
    // Upstream was asked at the streaming action's URL.
    let seen = world.script.seen();
    assert_eq!(seen.len(), 1);

    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    assert_eq!(record["charged"], 12);
}

/// A Gemini answer without `usageMetadata` settles `estimated`, priced from
/// the request's own input bound — the same degraded policy the OpenAI
/// surface already runs (issue #230).
#[tokio::test]
async fn a_gemini_answer_without_usage_settles_estimated() {
    let world = world!(1_000_000, "gemini");
    world.answers("no-usage", Answer::Gemini { usage: None });

    let response = gemini(
        &world.app,
        &world.key,
        &world.model("no-usage"),
        simple_gemini(),
        false,
    )
    .await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "estimated");
    let charged = record["charged"].as_i64().expect("a charge");
    assert!(charged > 0, "{record}");
    assert!(charged <= record["freeze"].as_i64().unwrap(), "{record}");
}

/// A malformed `usageMetadata` — a negative count — is no usable report, so
/// the turn falls back to the estimate path every protocol shares.
#[tokio::test]
async fn a_malformed_gemini_usage_falls_back_to_estimated() {
    let world = world!(1_000_000, "gemini");
    world.answers(
        "no-usage",
        Answer::Gemini {
            usage: Some(json!({"promptTokenCount": -3, "candidatesTokenCount": 2})),
        },
    );

    let response = gemini(
        &world.app,
        &world.key,
        &world.model("no-usage"),
        simple_gemini(),
        false,
    )
    .await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "estimated");
}

/// A `stream: true` field is a refusal on this wire — the action chooses
/// streaming, and the answer is 400 in the `{"error": …}` object a Gemini
/// SDK reads.
#[tokio::test]
async fn a_gemini_stream_field_is_refused() {
    let world = world!(1_000_000, "gemini");
    let mut body = simple_gemini();
    body["stream"] = json!(true);
    let response = gemini(&world.app, &world.key, &world.model("ok"), body, false).await;
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
    assert!(world.script.seen().is_empty());
}

// ── the Responses surface (issue #495) ───────────────────────────────────────

/// A `/v1/responses` turn on an `openai` channel freezes, forwards in the
/// Responses spelling (`{baseUrl}/responses`, `max_output_tokens`, Bearer),
/// and settles against the Responses usage report — `input_tokens` /
/// `output_tokens` with the reasoning subset already inside the output side.
#[tokio::test]
async fn a_responses_turn_freezes_then_settles_against_its_usage() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Responses {
            usage: Some(json!({
                "input_tokens": 10,
                "output_tokens": 4,
                "total_tokens": 14,
                "input_tokens_details": {"cached_tokens": 6},
                "output_tokens_details": {"reasoning_tokens": 2},
            })),
        },
    );

    let response = responses(&world.app, &world.key, simple_response(&world.model("ok"))).await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "response");
    assert_eq!(body["output"][0]["content"][0]["text"], "Hello there");

    // Upstream saw the Responses path, the Bearer credential, and the freeze's
    // ceiling under `max_output_tokens` — never `max_tokens`.
    let seen = world.script.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].authorization.as_deref(),
        Some("Bearer upstream-secret")
    );
    assert_eq!(seen[0].body["max_output_tokens"], 100);
    assert!(seen[0].body.get("max_tokens").is_none());

    // 10 input and 4 output tokens at one minor unit each.
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    assert_eq!(record["usage"]["inputTokens"], 10);
    assert_eq!(record["usage"]["outputTokens"], 4);
    assert_eq!(record["usage"]["cachedTokens"], 6);
    assert_eq!(record["usage"]["reasoningTokens"], 2);
    assert_eq!(record["charged"], 14);
}

/// A streamed Responses turn relays the event stream unchanged, ends on
/// `response.completed` — the wire's terminal event, not `[DONE]` — and
/// settles against the usage the terminal event carries.
#[tokio::test]
async fn a_responses_stream_settles_on_the_completed_event() {
    let world = world!(1_000_000);
    world.answers("stream", Answer::ResponsesStream { terminated: true });

    let mut body = simple_response(&world.model("stream"));
    body["stream"] = json!(true);
    let response = responses(&world.app, &world.key, body).await;
    let id = request_id(&response);
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("text/event-stream")
    );
    let text = text_of(response).await;
    assert!(text.contains("response.output_text.delta"), "{text}");
    assert!(text.contains("response.completed"), "{text}");
    // The Responses wire has no `[DONE]`, and the gateway does not synthesize one.
    assert!(!text.contains("[DONE]"), "{text}");

    // `stream: true` asked upstream for usage explicitly.
    let seen = world.script.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].body["stream_options"]["include_usage"], true);

    // The terminal event's usage: 10 input and 4 output.
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    assert_eq!(record["usage"]["inputTokens"], 10);
    assert_eq!(record["usage"]["outputTokens"], 4);
    assert_eq!(record["usage"]["reasoningTokens"], 2);
    assert_eq!(record["charged"], 14);
}

/// A Responses answer without a usage block settles `estimated`, priced from
/// the request's own input bound — the degraded policy every surface shares.
#[tokio::test]
async fn a_responses_answer_without_usage_settles_estimated() {
    let world = world!(1_000_000);
    world.answers("no-usage", Answer::Responses { usage: None });

    let response = responses(
        &world.app,
        &world.key,
        simple_response(&world.model("no-usage")),
    )
    .await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);

    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "estimated");
    let charged = record["charged"].as_i64().expect("a charge");
    assert!(charged > 0, "{record}");
    assert!(charged <= record["freeze"].as_i64().unwrap(), "{record}");
}

/// A media part in `input` is refused before upstream is contacted — the
/// freeze needs a computable input bound, the same rule every surface keeps.
#[tokio::test]
async fn a_responses_media_part_is_refused_before_upstream() {
    let world = world!(1_000_000);
    let body = json!({
        "model": world.model("ok"),
        "input": [{"type": "message", "role": "user", "content": [
            {"type": "input_image", "image_url": "https://example.test/x.png"},
        ]}],
    });
    let response = responses(&world.app, &world.key, body).await;
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
    assert!(world.script.seen().is_empty());
}

/// A malformed body — `input` of the wrong shape — is a 400 in the OpenAI
/// envelope this surface answers.
#[tokio::test]
async fn a_malformed_responses_body_is_refused() {
    let world = world!(1_000_000);
    for body in [
        json!({"model": world.model("ok")}),
        json!({"model": world.model("ok"), "input": []}),
        json!({"model": world.model("ok"), "input": 7}),
        json!({"model": world.model("ok"), "input": "hi", "max_output_tokens": "a lot"}),
    ] {
        let response = responses(&world.app, &world.key, body).await;
        let (status, _) = json_of(response).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    assert!(world.script.seen().is_empty());
}

/// An organization discount lowers what its turns settle at: the gross lines
/// still name the priced sum, `discountPercent` snapshots the percent that
/// applied, and the verifier recomputes the discounted charge from the
/// description alone (issue #158).
#[tokio::test]
async fn a_discounted_turn_charges_the_discounted_price() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    // Twenty percent off this organization's turns, written through the admin
    // surface the way an operator writes it.
    let admin = admin_app(&world);
    let (status, body) = call(
        &admin,
        "POST",
        "/api/v1/admin/discounts",
        Some(json!({
            "idempotencyKey": format!("disc-{}", world.suffix),
            "organizationId": world.organization_id,
            "percent": 20,
        })),
        Some(OPERATOR_TOKEN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);

    // Ten input tokens and two output tokens at one minor unit each is a gross
    // of 12; the snapshot percent takes it to ceil(12 * 80 / 100) = 10.
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    assert_eq!(record["discountPercent"], 20);
    assert_eq!(record["charged"], 10);

    let description = world
        .settlement_description(&id)
        .await
        .expect("the turn settled");
    assert!(description.contains("\"v\":15"), "{description}");
    assert_eq!(
        oxsum_core::verify_charge(&description),
        oxsum_core::ChargeCheck::Recomputed
    );

    let wallet = world.wallet().await;
    assert_eq!(wallet.reserved().await.unwrap(), 0);
    assert_eq!(wallet.settled().await.unwrap(), 1_000_000 - 10);
}

/// A discount resolved when the turn starts is the percent the settlement
/// snapshots: ending the row mid-turn does not change a turn already priced,
/// and a turn starting after the end settles gross (issue #158).
#[tokio::test]
async fn a_discount_applies_at_the_turns_start() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let admin = admin_app(&world);
    let key = format!("disc-{}", world.suffix);
    let (status, body) = call(
        &admin,
        "POST",
        "/api/v1/admin/discounts",
        Some(json!({
            "idempotencyKey": key,
            "organizationId": world.organization_id,
            "percent": 50,
        })),
        Some(OPERATOR_TOKEN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let discount_id = body["data"]["discountId"].as_str().unwrap().to_owned();

    // End it, then turn: no percent applies to a turn starting after the end.
    let (status, _) = call(
        &admin,
        "DELETE",
        &format!("/api/v1/admin/discounts/{discount_id}"),
        None,
        Some(OPERATOR_TOKEN),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["discountPercent"], Value::Null);
    assert_eq!(record["charged"], 12);
}

/// A tier's model allowlist is enforced at admission: a model the package does
/// not name is refused before the wallet is asked, and upstream never sees it
/// (issue #158).
#[tokio::test]
async fn a_tier_allowlist_refuses_other_models() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    let admin = admin_app(&world);
    let tier = format!("allow-{}", world.suffix);
    let (status, body) = call(
        &admin,
        "PUT",
        &format!("/api/v1/admin/tiers/{tier}"),
        Some(json!({"modelAllowlist": ["some-other-model"]})),
        Some(OPERATOR_TOKEN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(
        &admin,
        "PATCH",
        &format!("/api/v1/admin/organizations/{}", world.organization_id),
        Some(json!({"idempotencyKey": format!("patch-{}", world.suffix), "tier": tier})),
        Some(OPERATOR_TOKEN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(world.script.seen().is_empty());
    // A refused request never reaches the wallet: nothing reserved, nothing
    // settled.
    let wallet = world.wallet().await;
    assert_eq!(wallet.reserved().await.unwrap(), 0);
}

/// A tier's requests-per-minute is one window shared by the organization, spent
/// at admission beside the key's own allowance (issue #158).
#[tokio::test]
async fn a_tier_rate_limit_is_one_window_per_organization() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    let admin = admin_app(&world);
    let tier = format!("rpm-{}", world.suffix);
    let (status, body) = call(
        &admin,
        "PUT",
        &format!("/api/v1/admin/tiers/{tier}"),
        Some(json!({"requestsPerMinute": 1})),
        Some(OPERATOR_TOKEN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(
        &admin,
        "PATCH",
        &format!("/api/v1/admin/organizations/{}", world.organization_id),
        Some(json!({"idempotencyKey": format!("patch-{}", world.suffix), "tier": tier})),
        Some(OPERATOR_TOKEN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The first request spends the window's only slot.
    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);

    // The second, immediately after, does not fit the one-per-minute window.
    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
}

// ── failover (issue #168) ────────────────────────────────────────────────────

/// A second channel serving `model`, behind its own scripted upstream, so a
/// test can watch which route a turn took. Returns the channel's name and its
/// script — the credential it seals is distinct from the world's own, so a
/// recorded request's auth header also says which channel carried it.
async fn second_route(world: &World, model: &str, protocol: &str, weight: i64) -> (String, Script) {
    let db = Db::from_pool(world.pool.clone());
    let secret = oxsum_core::SecretKey::from_bytes([7; 32]);
    let channel = format!("backup-{}", world.suffix);
    let script = Script::default();
    let base_url = start_upstream(script.clone()).await;
    db.set_channel_pool_policy(
        &channel,
        &base_url,
        Some(&["upstream-secret-backup".to_owned()]),
        protocol,
        &secret,
        Some(&oxsum_core::ProviderDestinationPolicy {
            network: oxsum_core::ProviderNetwork::Internal,
            allowed_ips: vec![std::net::Ipv4Addr::LOCALHOST.into()],
        }),
    )
    .await
    .expect("the second channel is written");
    let price: oxsum_core::Price = serde_json::from_value(json!({
        "inputPricePerMillion": 1_000_000,
        "outputPricePerMillion": 1_000_000,
        "maxOutputTokens": 1000,
    }))
    .expect("the test's own price parses");
    // Two versions on this route, so a settlement that names it is provably
    // its lineage and not the primary's.
    db.append_price(&channel, model, price.clone(), weight)
        .await
        .expect("the first version is written");
    db.append_price(&channel, model, price, weight)
        .await
        .expect("the second version is written");
    (channel, script)
}

/// A turn where both routes refuse their first request under a short
/// `Retry-After` runs failover *and* the one honored wait in any attempt
/// order: the leader's refusal rotates to the other channel, its refusal is
/// the last route's — so the wait it names is honored once — and its retry
/// answers. What the bill then says is deterministic whichever led: the
/// channel that answered, its own version, all three attempts (issue #168).
#[tokio::test]
async fn failover_and_a_bounded_retry_after_recover_the_turn() {
    let world = world!(1_000_000);
    let model = world.model("ok");
    let (backup, backup_script) = second_route(&world, &model, "openai", 900).await;
    world.answers(
        "ok",
        Answer::Flaky {
            refuse: 1,
            status: 429,
            retry_after_secs: Some(1),
        },
    );
    backup_script.answers(
        &model,
        Answer::Flaky {
            refuse: 1,
            status: 429,
            retry_after_secs: Some(1),
        },
    );

    let response = chat(&world.app, &world.key, simple(&model)).await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["choices"][0]["message"]["content"], "Hello there");

    // Three calls under the one hold: the leader's refusal, the other's
    // refusal, and the retry that answered. Whichever channel led, the one
    // that answered saw two of them.
    let primary_seen = world.script.seen().len();
    let backup_seen = backup_script.seen().len();
    assert_eq!(primary_seen + backup_seen, 3, "every attempt was recorded");
    assert!(
        primary_seen >= 1 && backup_seen >= 1,
        "both routes were tried"
    );
    let (answered, answered_seen) = if backup_seen > primary_seen {
        (backup.clone(), backup_seen)
    } else {
        (world.channel.clone(), primary_seen)
    };
    assert_eq!(
        answered_seen, 2,
        "the answering channel is the one retried under its own Retry-After"
    );

    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    assert_eq!(record["channel"], answered);
    assert_eq!(
        record["priceVersion"],
        if answered == backup { 2 } else { 1 },
        "the answering route's own version priced the turn"
    );
    assert_eq!(record["upstreamAttempts"], 3);
    assert_eq!(record["charged"], 12);
    // The usage row beside it carries the same count.
    let row =
        sqlx::query("SELECT upstream_attempts FROM oxsum.usage_records WHERE request_id = $1")
            .bind(&id)
            .fetch_one(&world.pool)
            .await
            .expect("the usage row exists");
    assert_eq!(row.get::<i32, _>("upstream_attempts"), 3);
}

/// When every route 429s without a usable `Retry-After`, the turn fails after
/// the last of them — the whole freeze goes back, and the settlement records
/// all the attempts it made (issue #168).
#[tokio::test]
async fn when_every_route_refuses_the_turn_fails_after_them_all() {
    let world = world!(1_000_000);
    let model = world.model("ok");
    let (_backup, backup_script) = second_route(&world, &model, "openai", 900).await;
    world.answers(
        "ok",
        Answer::Flaky {
            refuse: 100,
            status: 429,
            retry_after_secs: None,
        },
    );
    backup_script.answers(
        &model,
        Answer::Flaky {
            refuse: 100,
            status: 429,
            retry_after_secs: None,
        },
    );

    let response = chat(&world.app, &world.key, simple(&model)).await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(body["error"]["message"], "scripted refusal");

    // Two routes, one refusal each — nothing answered, so nothing is charged.
    assert_eq!(world.script.seen().len(), 1);
    assert_eq!(backup_script.seen().len(), 1);
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "upstream_error");
    assert_eq!(record["upstreamAttempts"], 2);
    assert_eq!(record["charged"], 0);
    assert_eq!(world.wallet().await.reserved().await.unwrap(), 0);
}

/// A refusal that is not retriable — a 400 — fails the turn on the spot:
/// rotating channels would only replay the same refusal (issue #168).
#[tokio::test]
async fn a_refusal_that_is_not_retriable_fails_without_failover() {
    let world = world!(1_000_000);
    let model = world.model("ok");
    let (_backup, backup_script) = second_route(&world, &model, "openai", 900).await;
    world.answers(
        "ok",
        Answer::Flaky {
            refuse: 100,
            status: 400,
            retry_after_secs: None,
        },
    );
    backup_script.answers(
        &model,
        Answer::Flaky {
            refuse: 100,
            status: 400,
            retry_after_secs: None,
        },
    );

    let response = chat(&world.app, &world.key, simple(&model)).await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);

    // Exactly one upstream was asked: the 400 ended the turn where it landed.
    assert_eq!(world.script.seen().len() + backup_script.seen().len(), 1);
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "upstream_error");
    assert_eq!(record["upstreamAttempts"], 1);
}

/// A lone channel's 429 that names a short `Retry-After` is waited out once,
/// and the retry is a second attempt under the same hold (issue #168).
#[tokio::test]
async fn a_lone_channels_429_waits_out_a_bounded_retry_after() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Flaky {
            refuse: 1,
            status: 429,
            retry_after_secs: Some(1),
        },
    );

    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(world.script.seen().len(), 2);

    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    assert_eq!(record["channel"], world.channel.as_str());
    assert_eq!(record["upstreamAttempts"], 2);
    assert_eq!(record["charged"], 12);
}

/// A `Retry-After` beyond the bound is not waited: the refusal is answered as
/// it came, after one attempt (issue #168).
#[tokio::test]
async fn a_retry_after_beyond_the_bound_is_not_waited() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Flaky {
            refuse: 1,
            status: 429,
            retry_after_secs: Some(60),
        },
    );

    let started = Instant::now();
    let response = chat(&world.app, &world.key, simple(&world.model("ok"))).await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "a 60s Retry-After must not be honored"
    );

    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "upstream_error");
    assert_eq!(record["upstreamAttempts"], 1);
}

/// The Anthropic surface fails over the same way: the second route's
/// credential goes upstream in Anthropic's own spelling (issue #168).
#[tokio::test]
async fn the_messages_surface_fails_over_too() {
    let world = world!(1_000_000, "anthropic");
    let model = world.model("ok");
    let (backup, backup_script) = second_route(&world, &model, "anthropic", 900).await;
    world.answers(
        "ok",
        Answer::Flaky {
            refuse: 100,
            status: 429,
            retry_after_secs: None,
        },
    );
    backup_script.answers(
        &model,
        Answer::Messages {
            usage: Some(json!({"input_tokens": 10, "output_tokens": 2})),
        },
    );

    let response = messages(&world.app, &world.key, simple_message(&model)).await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    // Whether the world's channel or the backup led, the turn can only have
    // been answered by the backup — the primary refuses forever.
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["type"], "message");

    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["channel"], backup);
    assert_eq!(record["priceVersion"], 2);
    assert_eq!(
        record["upstreamAttempts"].as_i64().unwrap(),
        (world.script.seen().len() + backup_script.seen().len()) as i64,
    );
    // The answering route carried its own credential, in Anthropic's spelling.
    let seen = backup_script.seen();
    assert!(!seen.is_empty());
    assert_eq!(seen[0].api_key.as_deref(), Some("upstream-secret-backup"));
    assert_eq!(seen[0].anthropic_version.as_deref(), Some("2023-06-01"));
}

/// A model served by several channels lists once in `/v1/models`, owned by the
/// route most likely to lead — the greatest weight (issue #168).
#[tokio::test]
async fn a_shared_model_lists_once_under_its_heaviest_route() {
    let world = world!(0);
    let model = world.model("ok");
    let (backup, _) = second_route(&world, &model, "openai", 900).await;

    let request = Request::builder()
        .uri("/v1/models")
        .header("authorization", format!("Bearer {}", world.key))
        .body(Body::empty())
        .expect("the test's own request");
    let (status, body) = json_of(
        world
            .app
            .clone()
            .oneshot(request)
            .await
            .expect("the router answers"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let listed = body["data"].as_array().expect("a list of models");
    let mine: Vec<&Value> = listed
        .iter()
        .filter(|entry| entry["id"] == model.as_str())
        .collect();
    assert_eq!(mine.len(), 1, "a shared model is listed once: {listed:?}");
    assert_eq!(mine[0]["owned_by"], backup);
}

/// A channel that speaks another protocol is not a candidate on this surface:
/// an `anthropic` route cannot answer an OpenAI-shaped request, and the openai
/// channel is never asked by `/v1/messages` either (issue #168).
#[tokio::test]
async fn a_route_on_the_other_protocol_is_not_a_candidate() {
    let world = world!(1_000_000);
    let model = world.model("ok");
    let (backup, script) = second_route(&world, &model, "anthropic", 900).await;
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    script.answers(
        &model,
        Answer::Messages {
            usage: Some(json!({"input_tokens": 10, "output_tokens": 2})),
        },
    );

    // On the OpenAI surface only the openai channel is a candidate.
    let response = chat(&world.app, &world.key, simple(&model)).await;
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        script.seen().is_empty(),
        "the anthropic route was not asked"
    );

    // On the messages surface only the anthropic channel is: the openai
    // upstream never sees the request at all.
    let response = messages(&world.app, &world.key, simple_message(&model)).await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(script.seen().len(), 1);
    assert_eq!(world.script.seen().len(), 1, "only the first turn asked it");
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["channel"], backup);
}

// ── the input-only surfaces (issue #170) ─────────────────────────────────────

/// An embeddings turn runs the same freeze → relay → settle pipeline as chat,
/// metered on the input side alone: the freeze is the input bound, the
/// settlement bills `prompt_tokens`, and no output bound is forwarded because
/// the surface has none (issue #170).
#[tokio::test]
async fn an_embeddings_turn_bills_the_reported_input() {
    let world = world!(1_000_000);
    let model = aux_model(&world, "emb", oxsum_core::BillingMode::Embeddings).await;
    world
        .script
        .answers(&model, Answer::Embeddings { tokens: Some(20) });

    let response = embeddings(
        &world.app,
        &world.key,
        json!({"model": model, "input": "embed me"}),
    )
    .await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The answer is passed through untouched, in OpenAI's own shape.
    assert_eq!(body["data"][0]["embedding"], json!([0.1, -0.2, 0.3]));
    assert_eq!(body["usage"]["prompt_tokens"], 20);

    // Upstream saw the caller's own key — and no output bound: the surface has
    // no output side, so `max_tokens` is never injected.
    let seen = world.script.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].authorization.as_deref(),
        Some("Bearer upstream-secret")
    );
    assert!(
        seen[0].body.get("max_tokens").is_none(),
        "the forwarded body carries no output ceiling: {:?}",
        seen[0].body
    );

    // The freeze was the input bound alone — "embed me" is 8 bytes plus the
    // 16-byte message overhead, at one minor unit per token.
    let hold = world.hold(&id).await.expect("the hold is recorded");
    assert_eq!(hold["freeze"], input_upper_bound(&["embed me"]));

    // Twenty reported input tokens at one minor unit each.
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    assert_eq!(record["usage"]["inputTokens"], 20);
    assert!(
        record["usage"]["outputTokens"].is_null(),
        "no output side is recorded on an input-only turn"
    );
    assert_eq!(record["charged"], 20);
    assert_eq!(record["upstreamAttempts"], 1);
    let description = world
        .settlement_description(&id)
        .await
        .expect("the turn settled");
    assert_eq!(
        oxsum_core::verify_charge(&description),
        oxsum_core::ChargeCheck::Recomputed
    );

    let wallet = world.wallet().await;
    assert_eq!(wallet.reserved().await.unwrap(), 0);
    assert_eq!(wallet.settled().await.unwrap(), 1_000_000 - 20);
}

/// A token-array `input` freezes at its exact count — the ids are already
/// tokens, so the bound is their length rather than a text estimate — and a
/// matching report settles inside it (issue #170).
#[tokio::test]
async fn a_token_array_input_freezes_at_its_exact_count() {
    let world = world!(1_000_000);
    let model = aux_model(&world, "emb", oxsum_core::BillingMode::Embeddings).await;
    world
        .script
        .answers(&model, Answer::Embeddings { tokens: Some(5) });

    // A flat token array: five ids, frozen and billed at five.
    let response = embeddings(
        &world.app,
        &world.key,
        json!({"model": model, "input": [10, 20, 30, 40, 50]}),
    )
    .await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hold = world.hold(&id).await.expect("the hold is recorded");
    assert_eq!(hold["freeze"], 5, "the token count is the exact bound");
    assert_eq!(
        world.settlement(&id).await.expect("the turn settled")["charged"],
        5
    );

    // An array of token arrays counts every entry: two plus three is five.
    let response = embeddings(
        &world.app,
        &world.key,
        json!({"model": model, "input": [[10, 20], [30, 40, 50]]}),
    )
    .await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hold = world.hold(&id).await.expect("the hold is recorded");
    assert_eq!(hold["freeze"], 5);
}

/// An embeddings answer that reports no usage settles on the local estimate of
/// the input text — the count a token-free request still lets the gateway
/// compute (issue #170).
#[tokio::test]
async fn a_reportless_embeddings_turn_settles_estimated() {
    let world = world!(1_000_000);
    let model = aux_model(&world, "emb", oxsum_core::BillingMode::Embeddings).await;
    world
        .script
        .answers(&model, Answer::Embeddings { tokens: None });

    let response = embeddings(
        &world.app,
        &world.key,
        json!({"model": model, "input": "embed me"}),
    )
    .await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "estimated");
    // The estimate prices the input text, never the freeze's upper bound.
    let charged = record["charged"].as_i64().expect("a minor-unit charge");
    assert!(charged > 0 && charged <= input_upper_bound(&["embed me"]));
}

/// A rerank turn bills query and documents together: the surface's bound is
/// every text the request carries, and `usage.total_tokens` is the input count
/// (issue #170).
#[tokio::test]
async fn a_rerank_turn_bills_query_and_documents_together() {
    let world = world!(1_000_000);
    let model = aux_model(&world, "rank", oxsum_core::BillingMode::Rerank).await;
    world
        .script
        .answers(&model, Answer::Rerank { tokens: Some(42) });

    let response = rerank(
        &world.app,
        &world.key,
        json!({
            "model": model,
            "query": "what is oxsum",
            "documents": ["a billing gateway", {"text": "a credit wallet"}],
        }),
    )
    .await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["results"][0]["relevance_score"], 0.98);

    // The freeze covered query plus both document texts; the report settled
    // under it, billed at the input rate alone.
    let hold = world.hold(&id).await.expect("the hold is recorded");
    assert_eq!(
        hold["freeze"],
        input_upper_bound(&["what is oxsum", "a billing gateway", "a credit wallet"])
    );
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    assert_eq!(record["charged"], 42);
    assert_eq!(record["upstreamAttempts"], 1);
    let description = world
        .settlement_description(&id)
        .await
        .expect("the turn settled");
    assert_eq!(
        oxsum_core::verify_charge(&description),
        oxsum_core::ChargeCheck::Recomputed
    );
}

/// A price's mode is what makes its rates mean the surface's counts: a model
/// priced for chat is not an embeddings route, and an embeddings-priced model
/// is not a chat route — each surface fails closed with `model_not_served`
/// (issue #170).
#[tokio::test]
async fn a_mode_mismatch_is_not_a_candidate() {
    let world = world!(1_000_000);
    let emb = aux_model(&world, "emb", oxsum_core::BillingMode::Embeddings).await;

    // The world's chat-priced model does not answer the embeddings surface.
    let response = embeddings(
        &world.app,
        &world.key,
        json!({"model": world.model("ok"), "input": "hi"}),
    )
    .await;
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
    assert_eq!(body["error"]["param"], "model");

    // And the embeddings-priced model does not answer the chat surface.
    let response = chat(&world.app, &world.key, simple(&emb)).await;
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
    assert!(world.script.seen().is_empty(), "upstream was never asked");
}

/// The input-only surfaces have no output side and no stream: a `stream` flag
/// is a refusal, and a body without a computable input bound is refused rather
/// than priced blind (issue #170).
#[tokio::test]
async fn malformed_input_only_requests_are_refused() {
    let world = world!(1_000_000);
    let emb = aux_model(&world, "emb", oxsum_core::BillingMode::Embeddings).await;
    let rank = aux_model(&world, "rank", oxsum_core::BillingMode::Rerank).await;

    for body in [
        // No input, an empty input, a mixed array, a negative token id.
        json!({"model": emb}),
        json!({"model": emb, "input": []}),
        json!({"model": emb, "input": ["text", 42]}),
        json!({"model": emb, "input": [1, -2]}),
        json!({"model": emb, "input": {"not": "an input"}}),
        // The surface never streams.
        json!({"model": emb, "input": "hi", "stream": true}),
    ] {
        let response = embeddings(&world.app, &world.key, body.clone()).await;
        let (status, answer) = json_of(response).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
    }

    for body in [
        json!({"model": rank, "documents": ["a"]}),
        json!({"model": rank, "query": "q"}),
        json!({"model": rank, "query": "q", "documents": []}),
        json!({"model": rank, "query": "q", "documents": [{"url": "x"}]}),
        json!({"model": rank, "query": "q", "documents": ["a"], "stream": true}),
    ] {
        let response = rerank(&world.app, &world.key, body.clone()).await;
        let (status, answer) = json_of(response).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
    }
    assert!(world.script.seen().is_empty(), "upstream was never asked");
}

/// Failover is not chat's alone: an embeddings route that refuses yields to
/// the next channel serving the model, under the one hold, and the settlement
/// names the route that answered (issues #168, #170). Both routes are scripted
/// to refuse once — the leader is a weighted pick, so the test is
/// deterministic only when either order works: whoever leads refuses, the
/// other route refuses as the last one, its `Retry-After` is honored once, and
/// its retry answers.
#[tokio::test]
async fn the_input_only_surfaces_fail_over_between_routes() {
    let world = world!(1_000_000);
    let emb = aux_model(&world, "emb", oxsum_core::BillingMode::Embeddings).await;
    let (backup, backup_script) =
        aux_route(&world, &emb, oxsum_core::BillingMode::Embeddings, 900).await;
    let flaky = Answer::EmbeddingsFlaky {
        refuse: 1,
        status: 429,
        retry_after_secs: Some(1),
    };
    world.script.answers(&emb, flaky.clone());
    backup_script.answers(&emb, flaky);

    let response = embeddings(&world.app, &world.key, json!({"model": emb, "input": "hi"})).await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Three calls under the one hold: the leader's refusal, the other's
    // refusal, and the retry that answered — whichever channel led.
    let primary_seen = world.script.seen().len();
    let backup_seen = backup_script.seen().len();
    assert_eq!(primary_seen + backup_seen, 3, "every attempt was recorded");
    assert!(
        primary_seen >= 1 && backup_seen >= 1,
        "both routes were tried"
    );
    let (answered, answered_seen) = if backup_seen > primary_seen {
        (backup.clone(), backup_seen)
    } else {
        (world.channel.clone(), primary_seen)
    };
    assert_eq!(answered_seen, 2, "the answering route is the one retried");

    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    assert_eq!(record["channel"], answered);
    assert_eq!(
        record["priceVersion"],
        if answered == backup { 2 } else { 1 },
        "the answering route's own version priced the turn"
    );
    assert_eq!(record["upstreamAttempts"], 3);
    assert_eq!(record["charged"], 7);
}

/// A rerank turn fails over the same way: the route that always refuses is
/// never the one the settlement names, whichever order the weights picked
/// (issues #168, #170).
#[tokio::test]
async fn a_rerank_turn_fails_over_to_the_answering_route() {
    let world = world!(1_000_000);
    let rank = aux_model(&world, "rank", oxsum_core::BillingMode::Rerank).await;
    let (backup, backup_script) =
        aux_route(&world, &rank, oxsum_core::BillingMode::Rerank, 900).await;
    world.script.answers(
        &rank,
        Answer::Refuse {
            status: 503,
            body: json!({"error": {"message": "overloaded"}}),
        },
    );
    backup_script.answers(&rank, Answer::Rerank { tokens: Some(42) });

    let response = rerank(
        &world.app,
        &world.key,
        json!({"model": rank, "query": "q", "documents": ["a document"]}),
    )
    .await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(backup_script.seen().len(), 1, "the backup carried the turn");

    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    // The refusing route is never the one named — whether it led and yielded,
    // or the backup simply led.
    assert_eq!(record["channel"], backup);
    assert_eq!(record["priceVersion"], 2);
    assert_eq!(
        record["upstreamAttempts"].as_i64().unwrap() as usize,
        world.script.seen().len() + 1,
        "every attempt is counted"
    );
    assert_eq!(record["charged"], 42);
}

/// The bounded `Retry-After` wait applies on the last input-only route too: a
/// lone embeddings channel that 429s once is retried after the wait it named,
/// and the turn answers (issue #170).
#[tokio::test]
async fn a_bounded_retry_after_recovers_an_embeddings_turn() {
    let world = world!(1_000_000);
    let emb = aux_model(&world, "emb", oxsum_core::BillingMode::Embeddings).await;
    world.script.answers(
        &emb,
        Answer::EmbeddingsFlaky {
            refuse: 1,
            status: 429,
            retry_after_secs: Some(1),
        },
    );

    let response = embeddings(&world.app, &world.key, json!({"model": emb, "input": "hi"})).await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(world.script.seen().len(), 2, "refused once, answered once");
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["upstreamAttempts"], 2);
    assert_eq!(record["charged"], 7);
}

/// An embeddings request under an `Idempotency-Key` replays like a chat one:
/// the stored body, the original request id, no second call upstream, no
/// second charge (issues #132, #170).
#[tokio::test]
async fn a_retried_embeddings_turn_replays_its_answer() {
    let world = world!(1_000_000);
    let emb = aux_model(&world, "emb", oxsum_core::BillingMode::Embeddings).await;
    world
        .script
        .answers(&emb, Answer::Embeddings { tokens: Some(11) });
    let request = |key: &str| {
        Request::builder()
            .method("POST")
            .uri("/v1/embeddings")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {key}"))
            .header("idempotency-key", "emb-1")
            .body(Body::from(json!({"model": emb, "input": "hi"}).to_string()))
            .expect("the test's own request")
    };

    let first = world
        .app
        .clone()
        .oneshot(request(&world.key))
        .await
        .expect("the router answers");
    let first_id = request_id(&first);
    let (status, answer) = json_of(first).await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    let second = world
        .app
        .clone()
        .oneshot(request(&world.key))
        .await
        .expect("the router answers");
    assert!(replayed(&second));
    assert_eq!(request_id(&second), first_id);
    let (status, replay) = json_of(second).await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(replay, answer);
    assert_eq!(world.script.seen().len(), 1);
    assert_eq!(
        world.settlement(&first_id).await.expect("the turn settled")["charged"],
        11
    );
}

/// A model alias is a rename, not a routing layer (issue #286): a channel
/// serving `ok` claims the public name `public`, a caller asking for it is
/// relayed under the upstream name, `/v1/models` lists the alias beside the
/// direct names, and the v8 settlement names the alias in `model` and the
/// served model in `upstreamModel` — which the verifier still recomputes.
#[tokio::test]
async fn an_alias_serves_the_channels_upstream_model() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let upstream = world.model("ok");
    let alias = format!("public-{}", world.suffix);

    // The claim goes through the admin surface, the way an operator writes it.
    let admin = admin_app(&world);
    let (status, body) = call(
        &admin,
        "POST",
        &format!("/api/v1/admin/channels/{}/aliases", world.channel),
        Some(json!({"alias": alias, "upstreamModel": upstream})),
        Some(OPERATOR_TOKEN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // `GET /v1/models` lists the public name beside the direct one, owned by
    // the channel that claims it.
    let request = Request::builder()
        .uri("/v1/models")
        .header("authorization", format!("Bearer {}", world.key))
        .body(Body::empty())
        .expect("the test's own request");
    let (status, body) = json_of(
        world
            .app
            .clone()
            .oneshot(request)
            .await
            .expect("the router answers"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let listed = body["data"].as_array().expect("a list of models");
    let mine = listed
        .iter()
        .find(|model| model["id"] == alias.as_str())
        .unwrap_or_else(|| panic!("{alias} is listed in {listed:?}"));
    assert_eq!(mine["object"], "model");
    assert_eq!(mine["owned_by"], world.channel.as_str());

    // Asking for the alias relays under the upstream name.
    let response = chat(&world.app, &world.key, simple(&alias)).await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    let seen = world.script.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].body["model"], upstream.as_str());

    // The settlement names the alias the caller asked for, plus what answered.
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["v"], 15);
    assert_eq!(record["model"], alias.as_str());
    assert_eq!(record["upstreamModel"], upstream.as_str());
    let description = world
        .settlement_description(&id)
        .await
        .expect("the turn settled");
    assert_eq!(
        oxsum_core::verify_charge(&description),
        oxsum_core::ChargeCheck::Recomputed
    );
    // And the record reads back the same pair through the typed parser.
    let parsed = oxsum_core::SettlementRecord::parse(&description).expect("the record parses");
    assert_eq!(parsed.model, alias);
    assert_eq!(parsed.upstream_model.as_deref(), Some(upstream.as_str()));

    // A malformed `upstreamModel` on an otherwise-good record does not verify.
    let bad = description.replacen(
        &format!("\"upstreamModel\":\"{upstream}\""),
        "\"upstreamModel\":\"\"",
        1,
    );
    assert_eq!(
        oxsum_core::verify_charge(&bad),
        oxsum_core::ChargeCheck::Mismatch
    );

    // Asking under the served name directly is unchanged: the same upstream
    // sees its own name, and the record writes no `upstreamModel`.
    let response = chat(&world.app, &world.key, simple(&upstream)).await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    let seen = world.script.seen();
    assert_eq!(seen[1].body["model"], upstream.as_str());
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["model"], upstream.as_str());
    assert!(record.get("upstreamModel").is_none(), "{record}");
}

/// An alias's own price row wins over the upstream model's on its channel
/// (issue #286): the public name can be priced differently, and the bill is
/// the alias's.
#[tokio::test]
async fn an_alias_prices_under_its_own_row() {
    let world = world!(1_000_000);
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );
    let upstream = world.model("ok");
    let alias = format!("dear-{}", world.suffix);
    let db = Db::from_pool(world.pool.clone());
    db.create_alias(&world.channel, &alias, &upstream)
        .await
        .expect("the alias is claimed");
    // Ten times the channel's rate, under the public name.
    let price: oxsum_core::Price = serde_json::from_value(json!({
        "inputPricePerMillion": 10_000_000,
        "outputPricePerMillion": 10_000_000,
        "maxOutputTokens": 1000,
    }))
    .expect("the test's own price parses");
    db.append_price(&world.channel, &alias, price, 100)
        .await
        .expect("the alias price is written");

    let response = chat(&world.app, &world.key, simple(&alias)).await;
    let id = request_id(&response);
    let (status, _) = json_of(response).await;
    assert_eq!(status, StatusCode::OK);
    // 10 + 2 tokens at ten minor units each: the alias priced it, not `ok`'s 1.
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["charged"], 120);
    let description = world
        .settlement_description(&id)
        .await
        .expect("the turn settled");
    assert_eq!(
        oxsum_core::verify_charge(&description),
        oxsum_core::ChargeCheck::Recomputed
    );
}

/// Credential pools (issue #444): one channel carrying two upstream keys fails
/// a single account's refusal over onto the pool's next credential — same
/// channel, same price — before the turn has to leave it. The answering
/// credential's `Authorization` is a *different* key from the refused one's,
/// while the settlement still names `(channel, version)` alone.
#[tokio::test]
async fn a_refused_credential_fails_over_inside_the_pool() {
    let world = world!(1_000_000);
    let model = world.model("ok");
    // A second key joins the world's channel at the pool's end. The pool reads
    // `credential_order`: the first-positioned credential leads until it has
    // refused, so the fresh key is the failover, not the lead.
    let db = Db::from_pool(world.pool.clone());
    let secret = oxsum_core::SecretKey::from_bytes([7; 32]);
    let second = db
        .add_credential(&world.channel, "upstream-secret-second", &secret)
        .await
        .expect("the second credential is added");
    assert_eq!(second.position, 2, "the new key lands at the pool's end");
    // One 429, then a clean answer: whichever credential leads eats the
    // refusal and the other answers — the turn never leaves the channel.
    world.answers(
        "ok",
        Answer::Flaky {
            refuse: 1,
            status: 429,
            retry_after_secs: None,
        },
    );

    let response = chat(&world.app, &world.key, simple(&model)).await;
    let id = request_id(&response);
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Two upstream calls under the one hold, both to the same channel — the
    // credentials differ, which is the whole point of the pool.
    let seen = world.script.seen();
    assert_eq!(seen.len(), 2, "the refusal and the retry both landed");
    let first_key = seen[0].authorization.clone().unwrap_or_default();
    let second_key = seen[1].authorization.clone().unwrap_or_default();
    assert_ne!(
        first_key, second_key,
        "the second attempt carried a different credential"
    );
    assert!(
        [first_key.as_str(), second_key.as_str()]
            .iter()
            .all(|key| key.contains("upstream-secret")),
        "both attempts stayed on the world's channel"
    );

    // The settlement names the channel and version alone — the credential pick
    // is routing detail, never ledger data.
    let record = world.settlement(&id).await.expect("the turn settled");
    assert_eq!(record["kind"], "usage");
    assert_eq!(record["channel"], world.channel);
    assert_eq!(record["upstreamAttempts"], 2);
    let description = world
        .settlement_description(&id)
        .await
        .expect("the turn settled");
    assert!(
        !description.contains("upstream-secret-second") && !description.contains("credential"),
        "no credential id or key enters the description: {description}"
    );

    // The refused credential cooled down: whichever of the pool's two keys
    // ate the 429 carries the window the next pick honours, so a still-cooling
    // credential is not asked again right away.
    let cooled_any: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM oxsum.channel_credentials cr \
         JOIN oxsum.channels c USING (channel_id) \
         WHERE c.name = $1 AND cr.cooldown_until IS NOT NULL",
    )
    .bind(&world.channel)
    .fetch_one(&world.pool)
    .await
    .expect("the credential rows read");
    assert_eq!(
        cooled_any, 1,
        "exactly one credential cooled: the refused one"
    );
}

/// A credential inside its cool-down is skipped rather than retried: the pick
/// honours `cooldown_until` until the window passes, and the pool's next key
/// answers instead.
#[tokio::test]
async fn a_cooling_credential_is_skipped_until_its_window_passes() {
    let world = world!(1_000_000);
    let model = world.model("ok");
    let db = Db::from_pool(world.pool.clone());
    let secret = oxsum_core::SecretKey::from_bytes([7; 32]);
    db.add_credential(&world.channel, "upstream-secret-second", &secret)
        .await
        .expect("the second credential is added");
    // Cool the first-positioned credential out of band, the way a refusal
    // would: the next request should never be offered it.
    sqlx::query(
        "UPDATE oxsum.channel_credentials SET cooldown_until = now() + interval '5 minutes' \
         WHERE channel_id = (SELECT channel_id FROM oxsum.channels WHERE name = $1) \
           AND position = 1",
    )
    .bind(&world.channel)
    .execute(&world.pool)
    .await
    .expect("the first credential cools");
    world.answers(
        "ok",
        Answer::Completion {
            usage: Some((10, 2)),
        },
    );

    let response = chat(&world.app, &world.key, simple(&model)).await;
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let seen = world.script.seen();
    assert_eq!(seen.len(), 1, "one attempt, straight to the healthy key");
    assert!(
        seen[0]
            .authorization
            .as_deref()
            .unwrap_or_default()
            .contains("second"),
        "the second credential answered while the first cooled"
    );
}

/// `check_sealed_keys` opens every credential in the pool — a deployment whose
/// sealing key cannot open one says so at startup, naming its channel.
#[tokio::test]
async fn the_seal_check_covers_every_credential_in_the_pool() {
    let world = world!(1_000_000);
    let db = Db::from_pool(world.pool.clone());
    let secret = oxsum_core::SecretKey::from_bytes([7; 32]);
    db.add_credential(&world.channel, "upstream-secret-second", &secret)
        .await
        .expect("the second credential is added");
    db.check_sealed_keys(&secret)
        .await
        .expect("every credential opens under its key");
    let wrong = oxsum_core::SecretKey::from_bytes([9; 32]);
    let error = db
        .check_sealed_keys(&wrong)
        .await
        .expect_err("a wrong key refuses at startup");
    assert!(
        matches!(error, oxsum_core::WalletError::Misconfigured(_)),
        "got {error:?}"
    );
}
