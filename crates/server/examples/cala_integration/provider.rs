//! Independent deterministic OpenAI provider, with actual emission timestamps.
use super::support::{self, Lines, Result};
use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Mock {
    receipts: Lines,
    emissions: Lines,
    origin: Instant,
}
impl Mock {
    pub fn new(output: &Path, origin: Instant) -> Result<Self> {
        Ok(Self {
            receipts: Lines::new(&output.join("mock-receipts.ndjson"))?,
            emissions: Lines::new(&output.join("resources/mock-emissions.ndjson"))?,
            origin,
        })
    }
}
fn frame(id: &str, choices: Value, usage: Value) -> Bytes {
    Bytes::from(format!(
        "data: {}\n\n",
        json!({"id":id,"object":"chat.completion.chunk","created":1795824000,
        "model":support::MODEL,"choices":choices,"usage":usage})
    ))
}
fn usage() -> Value {
    json!({"prompt_tokens":128,"completion_tokens":64,"total_tokens":192})
}
pub async fn respond(State(mock): State<Mock>, Json(body): Json<Value>) -> Response {
    let text = body["messages"][0]["content"].as_str().unwrap_or("");
    let request_id = text
        .split_ascii_whitespace()
        .next()
        .unwrap_or("")
        .to_owned();
    if uuid::Uuid::parse_str(&request_id).is_err() {
        return axum::http::StatusCode::BAD_REQUEST.into_response();
    }
    let id = format!("chatcmpl-{request_id}");
    let start = Instant::now();
    if mock.receipts.push(&json!({"request_id":request_id,"provider_id":id,"at_us":mock.origin.elapsed().as_micros(),
        "stream":body["stream"],"input_tokens":128,"output_tokens":64,"request_bytes":body.to_string().len()})).is_err(){
        return axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    if body["stream"] != true {
        return Json(json!({"id":id,"object":"chat.completion","created":1795824000,"model":support::MODEL,
            "choices":[{"index":0,"message":{"role":"assistant","content":"OK"},"finish_reason":"stop"}],"usage":usage()})).into_response();
    }
    let stream = async_stream::stream! {
        let record=|kind:&str,scheduled_ms:u64|->std::io::Result<()> {
            mock.emissions.push(&json!({"request_id":request_id,"kind":kind,"scheduled_ms":scheduled_ms,
                "actual_us":start.elapsed().as_micros(),"at_us":mock.origin.elapsed().as_micros()}))
                .map_err(|e|std::io::Error::other(e.to_string()))
        };
        record("metadata",0)?;
        yield Ok::<Bytes,std::io::Error>(frame(&id,json!([{"index":0,"delta":{"role":"assistant"},"finish_reason":null}]),Value::Null));
        for i in 0..100 {
            let scheduled_ms=200+i*40;
            tokio::time::sleep_until((start+Duration::from_millis(scheduled_ms)).into()).await;
            record("content",scheduled_ms)?;
            yield Ok(frame(&id,json!([{"index":0,"delta":{"content":"x"},"finish_reason":null}]),Value::Null));
        }
        tokio::time::sleep_until((start+Duration::from_millis(5000)).into()).await;
        record("terminal",5000)?;
        yield Ok(frame(&id,json!([{"index":0,"delta":{},"finish_reason":"stop"}]),Value::Null));
        yield Ok(frame(&id,json!([]),usage()));
        yield Ok(Bytes::from_static(b"data: [DONE]\n\n"));
    };
    (
        [("content-type", "text/event-stream")],
        Body::from_stream(stream),
    )
        .into_response()
}
