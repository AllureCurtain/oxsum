//! Real Agentgateway with direct Cala admission and terminal settlement.

use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Request, StatusCode, Uri};
use axum::response::Response;
use axum::routing::{get, post};
use http_body_util::BodyExt as _;
use oxsum_core::{Db, Tenants, Wallet};
use oxsum_server::gateway_config::GatewayConfigSync as _;
use oxsum_server::processor::Processor;
use oxsum_server::{Config, Signup};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt as _;
use uuid::Uuid;

use super::{PrivateDirectory, TOKEN, process};

#[derive(Clone)]
struct Supplier {
    db: Db,
    requests: Arc<Mutex<Vec<(String, Value)>>>,
    status: Arc<AtomicU16>,
    truncate: Arc<AtomicU16>,
    pause: Arc<AtomicU16>,
    catalog_calls: Arc<AtomicUsize>,
}
fn completion(path: &str) -> Value {
    if path.ends_with("images/generations") {
        json!({"created":1,"data":[{"b64_json":"aW1hZ2U="}],"usage":{"input_tokens":4,"output_tokens":6,"total_tokens":10}})
    } else if path.ends_with("audio/transcriptions") {
        json!({"text":"ok","usage":{"type":"tokens","input_tokens":7,"output_tokens":3,"total_tokens":10}})
    } else if path.ends_with("/messages") {
        json!({"id":"msg-v2","type":"message","role":"assistant","model":"supplier-model","content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","stop_sequence":null,"usage":{"input_tokens":7,"output_tokens":3}})
    } else if path.ends_with("/responses") {
        json!({"id":"resp-v2","object":"response","created_at":1,"status":"completed","model":"supplier-model","output":[{"id":"msg-v2","type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":"ok","annotations":[]}]}],"usage":{"input_tokens":7,"input_tokens_details":{"cached_tokens":0},"output_tokens":3,"output_tokens_details":{"reasoning_tokens":0},"total_tokens":10}})
    } else if path.contains("generateContent") || path.contains("streamGenerateContent") {
        json!({"candidates":[{"index":0,"content":{"role":"model","parts":[{"text":"ok"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":7,"candidatesTokenCount":3,"totalTokenCount":10},"modelVersion":"supplier-model","responseId":"gemini-v2"})
    } else {
        json!({"id":"chat-v2","object":"chat.completion","created":1,"model":"supplier-model","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":7,"completion_tokens":3,"total_tokens":10}})
    }
}
fn events(path: &str) -> Vec<String> {
    let event = |name: &str, value: Value| format!("event: {name}\ndata: {value}\n\n");
    if path.ends_with("/messages") {
        vec![
            event(
                "message_start",
                json!({"type":"message_start","message":{"id":"msg-v2","type":"message","role":"assistant","model":"supplier-model","content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":7,"output_tokens":0}}}),
            ),
            event(
                "content_block_start",
                json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            ),
            event(
                "content_block_delta",
                json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ok"}}),
            ),
            event(
                "content_block_stop",
                json!({"type":"content_block_stop","index":0}),
            ),
            event(
                "message_delta",
                json!({"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":3}}),
            ),
            event("message_stop", json!({"type":"message_stop"})),
        ]
    } else if path.ends_with("/responses") {
        let mut created = completion(path);
        created["status"] = json!("in_progress");
        created["output"] = json!([]);
        created["usage"] = Value::Null;
        vec![
            event(
                "response.created",
                json!({"type":"response.created","sequence_number":0,"response":created}),
            ),
            event(
                "response.output_item.added",
                json!({"type":"response.output_item.added","sequence_number":1,"output_index":0,"item":{"id":"msg-v2","type":"message","role":"assistant","status":"in_progress","content":[]}}),
            ),
            event(
                "response.content_part.added",
                json!({"type":"response.content_part.added","sequence_number":2,"item_id":"msg-v2","output_index":0,"content_index":0,"part":{"type":"output_text","text":"","annotations":[]}}),
            ),
            event(
                "response.output_text.delta",
                json!({"type":"response.output_text.delta","sequence_number":3,"item_id":"msg-v2","output_index":0,"content_index":0,"delta":"ok"}),
            ),
            event(
                "response.output_text.done",
                json!({"type":"response.output_text.done","sequence_number":4,"item_id":"msg-v2","output_index":0,"content_index":0,"text":"ok"}),
            ),
            event(
                "response.completed",
                json!({"type":"response.completed","sequence_number":5,"response":completion(path)}),
            ),
        ]
    } else if path.contains("GenerateContent") {
        vec![format!("data: {}\n\n", completion(path))]
    } else {
        let base = json!({"id":"chat-v2","object":"chat.completion.chunk","created":1,"model":"supplier-model"});
        let mut first = base.clone();
        first["choices"] =
            json!([{"index":0,"delta":{"role":"assistant","content":"ok"},"finish_reason":null}]);
        let mut finish = base.clone();
        finish["choices"] = json!([{"index":0,"delta":{},"finish_reason":"stop"}]);
        let mut usage = base;
        usage["choices"] = json!([]);
        usage["usage"] = json!({"prompt_tokens":7,"completion_tokens":3,"total_tokens":10});
        vec![
            format!("data: {first}\n\n"),
            format!("data: {finish}\n\n"),
            format!("data: {usage}\n\n"),
            "data: [DONE]\n\n".into(),
        ]
    }
}
async fn catalog(State(s): State<Supplier>) -> Response {
    s.catalog_calls.fetch_add(1, Ordering::SeqCst);
    Response::builder()
        .status(s.status.load(Ordering::SeqCst))
        .body(Body::from("{}"))
        .unwrap()
}
async fn supply(State(s): State<Supplier>, uri: Uri, headers: HeaderMap, bytes: Bytes) -> Response {
    let path = uri.path();
    let body: Value = if path.ends_with("audio/transcriptions") {
        assert!(String::from_utf8_lossy(&bytes).contains("supplier-model"));
        json!({"model":"supplier-model"})
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    assert!(
        headers.get("authorization").is_some_and(|v| v
            .to_str()
            .is_ok_and(|v| v.starts_with("Bearer synthetic-upstream-key")))
            || headers.get("x-api-key").is_some_and(|v| v
                .to_str()
                .is_ok_and(|v| v.starts_with("synthetic-upstream-key")))
            || headers.get("x-goog-api-key").is_some_and(|v| v
                .to_str()
                .is_ok_and(|v| v.starts_with("synthetic-upstream-key")))
            || uri
                .query()
                .is_some_and(|q| q.contains("synthetic-upstream-key"))
    );
    for name in [
        "x-oxsum-admitted-routes",
        "x-oxsum-processor-token",
        "x-oxsum-backend",
        "x-oxsum-route",
        "x-oxsum-mandate",
    ] {
        assert!(
            !headers.contains_key(name),
            "private header reached supplier: {name}"
        );
    }
    let streaming = body["stream"] == true || path.contains("streamGenerateContent");
    if path.ends_with("chat/completions") {
        if streaming {
            assert_eq!(body["stream_options"]["include_usage"], true);
        } else {
            assert!(body.get("stream_options").is_none());
        }
    }
    let holds: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.open_holds")
        .fetch_one(s.db.pool())
        .await
        .unwrap();
    assert_eq!(holds, 1, "upstream must see committed admission");
    let tool = body.get("tools").is_some();
    s.requests.lock().unwrap().push((path.into(), body));
    let status = s.status.load(Ordering::SeqCst);
    if status != 200 {
        return Response::builder()
            .status(status)
            .body(Body::from("synthetic refusal"))
            .unwrap();
    }
    let response = Response::builder()
        .status(200)
        .header("x-oxsum-backend", "spoofed");
    if streaming {
        let mut events = events(path);
        let truncate = s.truncate.load(Ordering::SeqCst) > 0;
        if truncate {
            events.truncate(1);
        }
        let stream = async_stream::stream! {
            for event in events { for bytes in event.as_bytes().chunks(11) { yield Ok::<_,std::io::Error>(Bytes::copy_from_slice(bytes)); } tokio::time::sleep(Duration::from_millis(u64::from(s.pause.load(Ordering::SeqCst)).max(2))).await; }
            if truncate { yield Err(std::io::Error::other("synthetic interruption")); }
        };
        response
            .header("content-type", "text/event-stream")
            .body(Body::from_stream(stream))
            .unwrap()
    } else if path.ends_with("audio/speech") {
        response
            .header("content-type", "audio/mpeg")
            .body(Body::from(b"ID3fixture".as_slice()))
            .unwrap()
    } else {
        let mut value = completion(path);
        if tool && path.ends_with("chat/completions") {
            value["choices"][0]["message"] = json!({"role":"assistant","content":null,"tool_calls":[{"id":"call-v2","type":"function","function":{"name":"weather","arguments":"{\"city\":\"Paris\"}"}}]});
            value["choices"][0]["finish_reason"] = json!("tool_calls");
        }
        response
            .header("content-type", "application/json")
            .body(Body::from(value.to_string()))
            .unwrap()
    }
}
async fn call(app: &Router, path: &str, key: Option<&str>, value: Value) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json");
    if let Some(key) = key {
        request = request.header("authorization", format!("Bearer {key}"));
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(value.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&body).unwrap())
}
#[path = "v2/governance.rs"]
mod governance;
#[path = "v2/safety.rs"]
mod safety;

struct World {
    db: Db,
    runtime: oxsum_server::FinancialRuntime,
    app: Router,
    wallet: Arc<Wallet>,
    key: String,
    base: String,
    supplier: Supplier,
    client: reqwest::Client,
    directory: PrivateDirectory,
    compiler: oxsum_server::gateway_config::GatewayConfigCompiler,
    session: String,
    _proxy: process::Proxy,
    supplier_task: JoinHandle<()>,
    processor_task: JoinHandle<Result<(), tonic::transport::Error>>,
    shutdown: CancellationToken,
}
impl Drop for World {
    fn drop(&mut self) {
        self.shutdown.cancel();
        self.processor_task.abort();
        self.supplier_task.abort();
    }
}
impl World {
    async fn new(protocol: &str) -> Self {
        Self::with_deadlines(
            protocol,
            Duration::from_secs(120),
            Duration::from_secs(1800),
        )
        .await
    }
    async fn with_deadlines(protocol: &str, idle: Duration, total: Duration) -> Self {
        let db = super::database().await;
        oxsum_testkit::set_registration_fixture(db.pool(), true).await;
        let supplier = Supplier {
            db: db.clone(),
            requests: Arc::default(),
            status: Arc::new(AtomicU16::new(200)),
            truncate: Arc::default(),
            pause: Arc::default(),
            catalog_calls: Arc::default(),
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let upstream = Router::new()
            .route("/v1/models/{model}", get(catalog))
            .fallback(post(supply))
            .with_state(supplier.clone());
        let supplier_task = tokio::spawn(async move {
            axum::serve(listener, upstream).await.unwrap();
        });
        db.set_channel_pool_policy(
            "v2-channel",
            &base,
            Some(&["synthetic-upstream-key".into()]),
            protocol,
            &super::secret(),
            Some(&oxsum_core::ProviderDestinationPolicy {
                network: oxsum_core::ProviderNetwork::Internal,
                allowed_ips: vec!["127.0.0.1".parse().unwrap()],
            }),
        )
        .await
        .unwrap();
        db.append_price("v2-channel", "supplier-model", serde_json::from_value(json!({"inputPricePerMillion":1_000_000,"outputPricePerMillion":1_000_000,"maxOutputTokens":32})).unwrap(), 100).await.unwrap();
        db.create_alias("v2-channel", "public-model", "supplier-model")
            .await
            .unwrap();
        let stats = process::spare().await;
        let config = Config::new(Signup::Open, None)
            .with_admin_token("gateway-operations-test-token")
            .with_gateway_stats(stats)
            .unwrap()
            .with_secret(super::secret())
            .with_head_signing_seed([8; 32]);
        oxsum_server::prepare(&db, &config).await.unwrap();
        let runtime = oxsum_server::FinancialRuntime::new(db.clone(), config.clone());
        let app = crate::support::app(db.clone(), config.clone());
        let (status, registration) = call(&app, "/api/v1/auth/register", None, json!({"email":format!("v2-{}@example.com", Uuid::new_v4()),"password":"correct horse battery"})).await;
        assert_eq!(status, StatusCode::OK, "{registration}");
        let session = crate::support::login(
            &app,
            registration["data"]["user"]["email"].as_str().unwrap(),
            "correct horse battery",
        )
        .await;
        let key = registration["data"]["apiKey"]["secret"]
            .as_str()
            .unwrap()
            .to_owned();
        let (organization, _) = db.authenticate(&key).await.unwrap().unwrap();
        let wallet = Tenants::new(db.pool().clone())
            .get(&organization.tenant_id)
            .await
            .unwrap();
        let ingress = process::spare().await;
        let processor_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let processor_addr = processor_listener.local_addr().unwrap();
        let shutdown = CancellationToken::new();
        let processor = Processor::try_new(processor_addr, TOKEN)
            .unwrap()
            .with_deadlines(idle, total)
            .unwrap();
        let processor_task = tokio::spawn(processor.serve(
            processor_listener,
            db.clone(),
            config,
            shutdown.clone().cancelled_owned(),
        ));
        let directory = PrivateDirectory::new();
        let sync = oxsum_server::gateway_config::FileGatewayConfigSync::try_new(
            &super::binary(),
            &directory.config(),
        )
        .await
        .unwrap();
        let compiler = super::compiler(ingress, processor_addr)
            .with_stats_listener(stats)
            .unwrap();
        sync.sync(
            &compiler
                .compile(&db.gateway_config_snapshot().await.unwrap())
                .unwrap(),
        )
        .await
        .unwrap();
        let mut proxy = process::proxy(&directory).await;
        let client = process::client();
        let base = format!("http://{ingress}");
        process::ready(&client, &base, &mut proxy, &directory).await;
        Self {
            db,
            runtime,
            app,
            wallet,
            key,
            base,
            supplier,
            client,
            directory,
            compiler,
            session,
            _proxy: proxy,
            supplier_task,
            processor_task,
            shutdown,
        }
    }
    async fn fund(&self) {
        let (status, value) = call(
            &self.app,
            "/__test/funding",
            Some(&self.key),
            json!({"idempotencyKey":"v2-funding","amountMinor":10_000}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{value}");
    }
    async fn closed(&self, charged: i64) {
        assert_eq!(self.wallet.available().await.unwrap(), 10_000 - charged);
        let holds: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.open_holds")
            .fetch_one(self.db.pool())
            .await
            .unwrap();
        assert_eq!(holds, 0);
    }
    fn request(&self, dialect: &str, stream: bool) -> reqwest::RequestBuilder {
        let (path, body) = match dialect {
            "anthropic" => (
                "/v1/messages".to_owned(),
                json!({"model":"public-model","messages":[{"role":"user","content":"hello"}],"stream":stream,"max_tokens":16}),
            ),
            "responses" => (
                "/v1/responses".to_owned(),
                json!({"model":"public-model","input":"hello","stream":stream,"max_output_tokens":16}),
            ),
            "gemini" => (
                format!(
                    "/v1beta/models/public-model:{}{}",
                    if stream {
                        "streamGenerateContent"
                    } else {
                        "generateContent"
                    },
                    if stream { "?alt=sse" } else { "" }
                ),
                json!({"contents":[{"role":"user","parts":[{"text":"hello"}]}],"generationConfig":{"maxOutputTokens":16}}),
            ),
            _ => (
                "/v1/chat/completions".to_owned(),
                json!({"model":"public-model","messages":[{"role":"user","content":"hello"}],"stream":stream,"max_tokens":16}),
            ),
        };
        self.client
            .post(format!("{}{path}", self.base))
            .bearer_auth(&self.key)
            .json(&body)
    }
    async fn success(&self, dialect: &str, stream: bool) -> String {
        let response = self.request(dialect, stream).send().await.unwrap();
        for name in ["x-oxsum-backend", "x-oxsum-route"] {
            assert!(
                !response.headers().contains_key(name),
                "{dialect}/{stream} leaked {name}: {:?}",
                response.headers()
            );
        }
        let status = response.status();
        let bytes = response.text().await.unwrap();
        assert_eq!(
            status,
            StatusCode::OK,
            "{dialect}/{stream}: {bytes}; log: {}",
            std::fs::read_to_string(self.directory.0.join("agentgateway.log")).unwrap()
        );
        assert!(bytes.contains("ok"), "{dialect}/{stream}: {bytes}");
        bytes
    }
}
#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn direct_admission_and_settlement_precede_dispatch_and_success() {
    let world = World::new("openai").await;
    let response = world
        .request("openai", false)
        .header("authorization", "Bearer invalid")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = world
        .request("openai", false)
        .header("idempotency-key", "refused")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PAYMENT_REQUIRED);
    assert!(world.supplier.requests.lock().unwrap().is_empty());
    world.fund().await;
    let response = world
        .request("openai", false)
        .header("idempotency-key", "refused")
        .send()
        .await
        .unwrap();
    let status = response.status();
    let original = response.text().await.unwrap();
    assert_eq!(status, StatusCode::OK, "{original}");
    let response = world
        .request("openai", false)
        .header("idempotency-key", "refused")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        serde_json::from_str::<Value>(&original).unwrap()
    );
    assert_eq!(world.supplier.requests.lock().unwrap().len(), 1);
    world.closed(10).await;
}
async fn protocol_matrix(protocol: &str) {
    let world = World::new(protocol).await;
    world.fund().await;
    let mut calls = 0;
    for dialect in ["openai", "anthropic", "responses", "gemini"] {
        for streaming in [false, true] {
            if protocol == "anthropic" && dialect == "responses"
                || protocol != "gemini" && dialect == "gemini"
            {
                let before = world.supplier.requests.lock().unwrap().len();
                let response = world.request(dialect, streaming).send().await.unwrap();
                assert_eq!(response.status(), StatusCode::BAD_REQUEST);
                assert!(!response.headers().contains_key("x-oxsum-backend"));
                assert_eq!(world.supplier.requests.lock().unwrap().len(), before);
                continue;
            }
            world.success(dialect, streaming).await;
            calls += 1;
            world.closed(calls * 10).await;
        }
    }
    assert_eq!(
        world.supplier.requests.lock().unwrap().len(),
        calls as usize
    );
}
#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn openai_provider_client_protocol_matrix() {
    protocol_matrix("openai").await;
}
#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn anthropic_provider_client_protocol_matrix() {
    protocol_matrix("anthropic").await;
}
#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn gemini_provider_client_protocol_matrix() {
    protocol_matrix("gemini").await;
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn explicit_media_prices_gate_images_audio_and_document_holds() {
    let world = World::new("openai").await;
    let image = json!({"model":"public-model","messages":[{"role":"user","content":[{"type":"text","text":"describe"},{"type":"image_url","image_url":{"url":"data:image/png;base64,aW1hZ2U="}}]}],"max_tokens":16});
    let send = |value: Value, path: &str| {
        world
            .client
            .post(format!("{}{path}", world.base))
            .bearer_auth(&world.key)
            .json(&value)
    };
    let response = send(image.clone(), "/v1/chat/completions")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let price=serde_json::from_value(json!({"inputPricePerMillion":1_000_000,"outputPricePerMillion":1_000_000,"maxOutputTokens":32,"media":{"inputContextTokens":4096,"imageInput":true,"audioInput":true,"documentInput":true,"imageOutput":true}})).unwrap();
    world
        .db
        .append_price("v2-channel", "supplier-model", price, 100)
        .await
        .unwrap();
    let response = send(image.clone(), "/v1/chat/completions")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PAYMENT_REQUIRED);
    assert!(world.supplier.requests.lock().unwrap().is_empty());
    world.fund().await;
    for (path, value) in [
        ("/v1/chat/completions", image),
        (
            "/v1/responses",
            json!({"model":"public-model","input":[{"role":"user","content":[{"type":"input_text","text":"read"},{"type":"input_file","filename":"sample.pdf","file_data":"data:application/pdf;base64,cGRm"}]}],"max_output_tokens":16}),
        ),
        (
            "/v1/images/generations",
            json!({"model":"public-model","prompt":"a tree","n":1}),
        ),
    ] {
        let response = send(value, path).send().await.unwrap();
        let status = response.status();
        let freeze = response
            .headers()
            .get("x-oxsum-freeze-minor")
            .unwrap()
            .to_str()
            .unwrap()
            .parse::<i64>()
            .unwrap();
        assert!(freeze >= 4112);
        let body = response.text().await.unwrap();
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
    }
    let boundary = "oxsum-test-boundary";
    let multipart = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\npublic-model\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"sample.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFfixture\r\n--{boundary}--\r\n"
    );
    let response = world
        .client
        .post(format!("{}/v1/audio/transcriptions", world.base))
        .bearer_auth(&world.key)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(multipart)
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    assert_eq!(status, StatusCode::OK, "audio: {body}");
    world.closed(40).await;
}
#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn tool_calls_keep_usage_and_uncertain_streams_do_not_replay() {
    let world = World::new("openai").await;
    world.fund().await;
    let body = json!({"model":"public-model","messages":[{"role":"user","content":"weather"}],"max_tokens":16,"tools":[{"type":"function","function":{"name":"weather","parameters":{"type":"object","properties":{"city":{"type":"string"}},"required":["city"]}}}]});
    let response = world
        .client
        .post(format!("{}/v1/chat/completions", world.base))
        .bearer_auth(&world.key)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let value: Value = response.json().await.unwrap();
    assert_eq!(
        value["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
        "weather"
    );
    world.closed(10).await;
    world.supplier.truncate.store(1, Ordering::SeqCst);
    let response = world.request("openai", true).send().await.unwrap();
    let _ = response.bytes().await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let holds: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.open_holds")
                .fetch_one(world.db.pool())
                .await
                .unwrap();
            if holds == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(world.supplier.requests.lock().unwrap().len(), 2);
    world.closed(10).await;
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn audio_speech_settles_binary_audio_under_media_price() {
    let world = World::new("openai").await;
    world.fund().await;
    let payload = json!({
        "model": "public-model",
        "input": "hello from oxsum",
        "voice": "alloy",
        "response_format": "mp3"
    });
    let refused = world
        .client
        .post(format!("{}/v1/audio/speech", world.base))
        .bearer_auth(&world.key)
        .json(&payload)
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let price = serde_json::from_value(json!({
        "inputPricePerMillion": 1_000_000,
        "outputPricePerMillion": 1_000_000,
        "maxOutputTokens": 32,
        "media": {
            "inputContextTokens": 4096,
            "audioOutput": true
        }
    }))
    .unwrap();
    world
        .db
        .append_price("v2-channel", "supplier-model", price, 100)
        .await
        .unwrap();
    let response = world
        .client
        .post(format!("{}/v1/audio/speech", world.base))
        .bearer_auth(&world.key)
        .header("idempotency-key", "speech-idem-1")
        .json(&payload)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let charged: i64 = response
        .headers()
        .get("x-oxsum-charged-minor")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(charged > 0);
    let audio = response.bytes().await.unwrap();
    assert_eq!(audio.as_ref(), b"ID3fixture");
    {
        let requests = world.supplier.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].0.ends_with("audio/speech"));
        assert_eq!(requests[0].1["input"], "hello from oxsum");
        assert_eq!(requests[0].1["voice"], "alloy");
        assert!(requests[0].1.get("max_tokens").is_none());
    }
    let replay = world
        .client
        .post(format!("{}/v1/audio/speech", world.base))
        .bearer_auth(&world.key)
        .header("idempotency-key", "speech-idem-1")
        .json(&payload)
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::OK);
    assert_eq!(
        replay
            .headers()
            .get("idempotent-replayed")
            .and_then(|v| v.to_str().ok()),
        Some("true")
    );
    let receipt: Value = replay.json().await.unwrap();
    assert_eq!(receipt["chargedMinor"], charged);
    assert_eq!(receipt["bytes"], 10);
    assert_eq!(world.supplier.requests.lock().unwrap().len(), 1);
    let holds: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.open_holds")
        .fetch_one(world.db.pool())
        .await
        .unwrap();
    assert_eq!(holds, 0);
}
