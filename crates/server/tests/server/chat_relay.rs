//! Operator-to-bill relay conformance over real HTTP and deterministic suppliers.
#[path = "../../../core/tests/support/integration.rs"]
mod setup;

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use oxsum_core::{Db, NewUser, SecretKey};
use oxsum_server::{Config, Signup};
use serde_json::{Value, json};
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;

#[derive(Clone, Default)]
struct Supplier {
    mode: Arc<AtomicU8>,
    refuse: Arc<AtomicBool>,
    seen: Arc<Mutex<Vec<(bool, Value, HeaderMap)>>>,
}

fn event(value: Value) -> String {
    format!("data: {value}\n\n")
}
fn anthropic_frames(tools: bool) -> Vec<String> {
    let mut frames = vec![event(
        json!({"type":"message_start","message":{"id":"msg_relay","type":"message","role":"assistant","content":[],"usage":{"input_tokens":7,"output_tokens":0,"cache_read_input_tokens":2,"cache_creation_input_tokens":2,"cache_creation":{"ephemeral_5m_input_tokens":2,"ephemeral_1h_input_tokens":0}}}}),
    )];
    if tools {
        frames.extend([
            event(json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"tool_1","name":"weather","input":{}}})),
            event(json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"city\":"}})),
            event(json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"Paris\"}"}})),
        ]);
    } else {
        frames.extend([
            event(json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}})),
            event(json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hello"}})),
            event(json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":" world"}})),
        ]);
    }
    frames.extend([
        event(json!({"type":"content_block_stop","index":0})),
        event(json!({"type":"message_delta","delta":{"stop_reason":if tools {"tool_use"} else {"end_turn"}},"usage":{"output_tokens":3}})),
        event(json!({"type":"message_stop"})),
    ]);
    frames
}
fn openai_frames(tools: bool) -> Vec<String> {
    let chunk = |delta: Value, finish: Value| {
        event(
            json!({"id":"chat_relay","object":"chat.completion.chunk","choices":[{"index":0,"delta":delta,"finish_reason":finish}]}),
        )
    };
    vec![
        chunk(json!({"role":"assistant"}), Value::Null),
        chunk(
            if tools {
                json!({"tool_calls":[{"index":0,"id":"tool_1","type":"function","function":{"name":"weather","arguments":"{\"city\":"}}]})
            } else {
                json!({"content":"Hello"})
            },
            Value::Null,
        ),
        chunk(
            if tools {
                json!({"tool_calls":[{"index":0,"function":{"arguments":"\"Paris\"}"}}]})
            } else {
                json!({"content":" world"})
            },
            Value::Null,
        ),
        chunk(json!({}), json!(if tools { "tool_calls" } else { "stop" })),
        event(
            json!({"id":"chat_relay","object":"chat.completion.chunk","choices":[],"usage":{"prompt_tokens":11,"completion_tokens":3,"total_tokens":14}}),
        ),
        "data: [DONE]\n\n".into(),
    ]
}
async fn answer(supplier: Supplier, anthropic: bool, headers: HeaderMap, body: Value) -> Response {
    supplier
        .seen
        .lock()
        .unwrap()
        .push((anthropic, body.clone(), headers));
    if supplier.refuse.swap(false, Ordering::SeqCst) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(json!({"error":{"message":"fixture unavailable"}})),
        )
            .into_response();
    }
    let mode = supplier.mode.load(Ordering::SeqCst);
    if body["stream"] != true {
        return axum::Json(if anthropic {json!({"id":"msg_relay","type":"message","role":"assistant","content":[{"type":"text","text":"Hello world"}],"stop_reason":"end_turn","usage":{"input_tokens":11,"output_tokens":3}})} else {json!({"id":"chat_relay","object":"chat.completion","choices":[{"index":0,"message":{"role":"assistant","content":"Hello world"},"finish_reason":"stop"}],"usage":{"prompt_tokens":11,"completion_tokens":3,"total_tokens":14}})}).into_response();
    }
    let mut frames = if anthropic {
        anthropic_frames(mode == 1)
    } else {
        openai_frames(mode == 1)
    };
    if mode == 2 || mode == 3 {
        frames.truncate(3);
    }
    let stream = async_stream::stream! {
        for frame in frames {
            tokio::time::sleep(Duration::from_millis(8)).await;
            // Fragment every JSON payload across UTF-8/SSE boundaries.
            for chunk in frame.as_bytes().chunks(13) {
                yield Ok::<Bytes, std::io::Error>(Bytes::copy_from_slice(chunk));
            }
        }
        if mode == 2 { std::future::pending::<()>().await; }
    };
    (
        [("content-type", "text/event-stream")],
        Body::from_stream(stream),
    )
        .into_response()
}
async fn supplier() -> (String, Supplier, tokio::task::JoinHandle<()>) {
    let script = Supplier::default();
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(
                |State(script): State<Supplier>,
                 headers: HeaderMap,
                 axum::Json(body): axum::Json<Value>| {
                    answer(script, false, headers, body)
                },
            ),
        )
        .route(
            "/v1/messages",
            post(
                |State(script): State<Supplier>,
                 headers: HeaderMap,
                 axum::Json(body): axum::Json<Value>| {
                    answer(script, true, headers, body)
                },
            ),
        )
        .with_state(script.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, script, task)
}
struct World {
    db: Db,
    base: String,
    client: reqwest::Client,
    owner: String,
    customer: String,
    key: String,
    organization: Uuid,
    model: String,
    channels: [String; 2],
    credentials: [Uuid; 2],
    supplier: Supplier,
    _running: crate::comparison::Running,
    supplier_task: tokio::task::JoinHandle<()>,
}
impl Drop for World {
    fn drop(&mut self) {
        self.supplier_task.abort();
    }
}
impl World {
    async fn api(&self, method: reqwest::Method, path: &str, body: Value, session: &str) -> Value {
        let res = self
            .client
            .request(method, format!("{}{path}", self._running.http_base))
            .header("cookie", format!("oxsum_session={session}"))
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = res.status();
        let value: Value = res.json().await.unwrap();
        assert_eq!(status, StatusCode::OK, "{path}: {value}");
        value["data"].clone()
    }
    async fn configure(&self, path: &str, config: Value) -> Value {
        self.api(reqwest::Method::POST, path, json!({"idempotencyKey":Uuid::new_v4().to_string(),"reason":"relay acceptance","config":config}), &self.owner).await
    }
    async fn sale(&self, change: Value) -> Value {
        self.api(reqwest::Method::POST, "/api/v1/business/sale-books/changes", json!({"idempotencyKey":Uuid::new_v4().to_string(),"reason":"relay sale","change":change}), &self.owner).await
    }
    async fn select(&self, active: &[usize]) {
        for i in 0..2 {
            self.configure(
                &format!(
                    "/api/v1/business/channels/{}/credentials/{}/status",
                    self.channels[i], self.credentials[i]
                ),
                json!({"status":if active.contains(&i) {"active"} else {"disabled"}}),
            )
            .await;
        }
    }
    fn body(&self) -> Value {
        json!({"model":self.model,"messages":[{"role":"system","content":"Be helpful"},{"role":"user","content":"Hello"}],"max_tokens":40,"stream":true})
    }
    async fn post(&self, body: &Value, idempotency: &str) -> reqwest::Response {
        self.client
            .post(format!("{}/v1/chat/completions", self.base))
            .bearer_auth(&self.key)
            .header("idempotency-key", idempotency)
            .json(body)
            .send()
            .await
            .unwrap()
    }
    async fn receipt(&self, id: &str, charge: Option<i64>) -> Value {
        let deadline = oxsum_testkit::settle_deadline();
        loop {
            let res = self
                .client
                .get(format!(
                    "{}/api/v1/charge-receipt?identifier={id}",
                    self.base
                ))
                .bearer_auth(&self.key)
                .send()
                .await
                .unwrap();
            let value: Value = res.json().await.unwrap();
            if value["data"]["financialState"] == "settled" {
                if let Some(charge) = charge {
                    assert_eq!(value["data"]["chargedMinor"], charge, "{value}");
                }
                let count: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM oxsum.usage_records WHERE request_id=$1",
                )
                .bind(id)
                .fetch_one(self.db.pool())
                .await
                .unwrap();
                assert_eq!(count, 1);
                let holds: i64 =
                    sqlx::query_scalar("SELECT count(*) FROM oxsum.open_holds WHERE request_id=$1")
                        .bind(id)
                        .fetch_one(self.db.pool())
                        .await
                        .unwrap();
                assert_eq!(holds, 0);
                return value["data"].clone();
            }
            assert!(Instant::now() < deadline, "receipt did not settle: {value}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}
async fn world(profile: &str) -> World {
    world_with_relay(profile, true).await
}
async fn world_with_relay(profile: &str, relay: bool) -> World {
    let url = oxsum_testkit::suite_db_url("chat_relay").expect("relay tests require PostgreSQL");
    let db = Db::connect(&url, 12).await.unwrap();
    db.migrate().await.unwrap();
    let owner = setup::owner(&db).await;
    let registered = db
        .register(NewUser {
            email: format!("{}@example.com", Uuid::new_v4()),
            password: "relay customer password".into(),
            organization_name: None,
        })
        .await
        .unwrap();
    let customer = db
        .login(&registered.user.email, "relay customer password")
        .await
        .unwrap()
        .into_session()
        .token;
    let (supplier_base, supplier, supplier_task) = supplier().await;
    let comparison = crate::comparison::Comparison::with_profile(
        &supplier_base,
        Some(&supplier_base),
        profile.into(),
    );
    let endpoints = [comparison.supplier(false), comparison.supplier(true)];
    let config = Config::new(Signup::Invite, None)
        .with_secret(SecretKey::from_bytes([4; 32]))
        .with_head_signing_seed([5; 32]);
    let config = comparison.config(if relay {
        config.with_chat_relay()
    } else {
        config
    });
    let app = crate::support::app(db.clone(), config);
    let (base, running) = comparison.listen(app).await;
    let suffix = Uuid::new_v4().simple().to_string()[..16].to_owned();
    let mut world = World {
        db,
        base,
        client: reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap(),
        owner,
        customer,
        key: String::new(),
        organization: registered.organization.id,
        model: format!("relay-{suffix}"),
        channels: [format!("openai-{suffix}"), format!("anthropic-{suffix}")],
        credentials: [Uuid::nil(); 2],
        supplier,
        _running: running,
        supplier_task,
    };
    for (i, protocol) in ["openai", "anthropic"].iter().enumerate() {
        world.configure("/api/v1/business/channels", json!({"name":world.channels[i],"baseUrl":endpoints[i],"protocol":protocol,"apiKeys":[format!("supplier-secret-{i}")],"destinationPolicy":{"network":"internal","allowedIps":["127.0.0.1"]}})).await;
        world.configure(&format!("/api/v1/business/channels/{}/prices", world.channels[i]), json!({"model":format!("supplier-{i}-{suffix}"),"price":{"inputPricePerMillion":1_000_000,"outputPricePerMillion":1_000_000,"maxOutputTokens":100},"weight":100})).await;
        world
            .configure(
                &format!("/api/v1/business/channels/{}/aliases", world.channels[i]),
                json!({"alias":world.model,"upstreamModel":format!("supplier-{i}-{suffix}")}),
            )
            .await;
        world.credentials[i] = sqlx::query_scalar("SELECT credential_id FROM oxsum.channel_credentials JOIN oxsum.channels USING(channel_id) WHERE name=$1").bind(&world.channels[i]).fetch_one(world.db.pool()).await.unwrap();
    }
    let book = world
        .sale(json!({"operation":"createBook","name":format!("Relay {suffix}")}))
        .await;
    let book = &book["resourceId"];
    world.sale(json!({"operation":"saveDraft","bookId":book,"expectedRevision":0,"models":{world.model.clone():{"price":{"inputPricePerMillion":1_000_000,"outputPricePerMillion":1_000_000,"maxOutputTokens":100},"discountPercent":0}}})).await;
    world
        .sale(json!({"operation":"publishDraft","bookId":book,"draftRevision":1}))
        .await;
    world.sale(json!({"operation":"assignBook","organizationId":world.organization,"bookId":book,"version":1,"effectiveFrom":time::OffsetDateTime::now_utc().format(&Rfc3339).unwrap()})).await;
    let key = world.api(reqwest::Method::POST,"/api/v1/org/keys",json!({"name":"Relay client","modelAllowlist":[world.model,format!("supplier-0-{suffix}"),format!("supplier-1-{suffix}")],"spendLimitMinor":100000}),&world.customer).await;
    world.key = key["secret"].as_str().unwrap().into();
    world
        .api(
            reqwest::Method::POST,
            "/__test/funding",
            json!({"idempotencyKey":Uuid::new_v4().to_string(),"amountMinor":100000}),
            &world.customer,
        )
        .await;
    world
}
fn request_id(response: &reqwest::Response) -> String {
    response.headers()["x-oxsum-request-id"]
        .to_str()
        .unwrap()
        .into()
}

#[tokio::test]
async fn sale_excluded_messages_fallback_does_not_restrict_native_chat() {
    let world = world("native").await;
    let fallback = world
        .db
        .list_aliases(&world.channels[1])
        .await
        .unwrap()
        .unwrap()[0]
        .upstream_model
        .clone();
    assert!(
        world
            .db
            .delete_alias(&world.channels[1], &world.model)
            .await
            .unwrap()
    );
    world
        .db
        .set_fallbacks(&world.model, &[fallback])
        .await
        .unwrap();

    // The sale covers only the public model. Its native route can accept
    // options outside the Chat-to-Messages subset because the other model
    // cannot be selected under these terms.
    let mut body = world.body();
    body["logprobs"] = json!(false);
    let response = world.post(&body, "sale-excludes-translated-fallback").await;
    let status = response.status();
    let id = request_id(&response);
    let text = response.text().await.unwrap();
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_chat_stream(&text, false);
    world.receipt(&id, Some(14)).await;
    let seen = world.supplier.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(!seen[0].0);
    assert_eq!(seen[0].1["logprobs"], false);
}

fn assert_chat_stream(text: &str, tools: bool) {
    let chunks: Vec<Value> = text
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter(|data| *data != "[DONE]")
        .map(|data| serde_json::from_str(data).unwrap())
        .collect();
    let mut content = String::new();
    let mut arguments = String::new();
    let mut finish = None;
    for chunk in &chunks {
        assert!(chunk.get("error").is_none(), "{text}");
        let choice = &chunk["choices"][0];
        if let Some(value) = choice["delta"]["content"].as_str() {
            content.push_str(value);
        }
        if let Some(value) = choice["delta"]["tool_calls"][0]["function"]["arguments"].as_str() {
            arguments.push_str(value);
        }
        if let Some(value) = choice["finish_reason"].as_str() {
            finish = Some(value);
        }
    }
    assert_eq!(finish, Some(if tools { "tool_calls" } else { "stop" }));
    if tools {
        assert_eq!(
            serde_json::from_str::<Value>(&arguments).unwrap(),
            json!({"city":"Paris"})
        );
    } else {
        assert_eq!(content, "Hello world");
    }
    assert_eq!(chunks.last().unwrap()["usage"]["total_tokens"], 14);
    assert_eq!(text.matches("[DONE]").count(), 1);
}

async fn conformance(profile: &str) {
    let world = world(profile).await;
    let mut ids = Vec::new();
    for channel in 0..2 {
        world.select(&[channel]).await;
        for tools in [false, true] {
            world.supplier.mode.store(u8::from(tools), Ordering::SeqCst);
            let mut body = world.body();
            if tools {
                body["tools"] = json!([{"type":"function","function":{"name":"weather","parameters":{"type":"object","properties":{"city":{"type":"string"}}}}}]);
            }
            let key = Uuid::new_v4().to_string();
            let response = world.post(&body, &key).await;
            assert_eq!(response.status(), StatusCode::OK);
            let id = request_id(&response);
            let text = response.text().await.unwrap();
            assert_eq!(text.matches("[DONE]").count(), 1, "{text}");
            assert!(
                text.contains(if tools { "tool_calls" } else { "Hello" }),
                "{text}"
            );
            assert!(!text.contains("message_stop"));
            assert_chat_stream(&text, tools);
            let receipt = world.receipt(&id, Some(14)).await;
            assert!(receipt["saleDigest"].is_string());
            let actual_channel: String =
                sqlx::query_scalar("SELECT channel FROM oxsum.usage_records WHERE request_id=$1")
                    .bind(&id)
                    .fetch_one(world.db.pool())
                    .await
                    .unwrap();
            assert_eq!(actual_channel, world.channels[channel]);
            let operation = world
                .api(
                    reqwest::Method::GET,
                    &format!("/api/v1/operations/{id}"),
                    Value::Null,
                    &world.customer,
                )
                .await;
            let attempt = &operation["attempts"][0];
            assert_eq!(attempt["channel"], world.channels[channel]);
            assert_eq!(
                attempt["protocol"],
                if channel == 1 { "anthropic" } else { "openai" }
            );
            let seen = world.supplier.seen.lock().unwrap().last().unwrap().clone();
            assert_eq!(attempt["upstreamModel"], seen.1["model"]);
            assert_eq!(seen.0, channel == 1);
            if channel == 1 {
                assert_eq!(seen.2["x-api-key"], "supplier-secret-1");
                assert_eq!(seen.2["anthropic-version"], "2023-06-01");
                assert!(seen.1.get("stream_options").is_none());
                let usage: Value = sqlx::query_scalar(
                    "SELECT usage_json FROM oxsum.request_attempts WHERE operation_id=$1",
                )
                .bind(id.parse::<Uuid>().unwrap())
                .fetch_one(world.db.pool())
                .await
                .unwrap();
                assert!(usage.to_string().contains("cache_creation"), "{usage}");
            }
            let before = world.supplier.seen.lock().unwrap().len();
            let replay = world.post(&body, &key).await;
            assert_eq!(request_id(&replay), id);
            let _ = replay.bytes().await.unwrap();
            assert_eq!(world.supplier.seen.lock().unwrap().len(), before);
            world.receipt(&id, Some(14)).await;
            ids.push(id);
        }
    }
    world.supplier.mode.store(0, Ordering::SeqCst);
    let mut whole = world.body();
    whole["stream"] = json!(false);
    let response = world.post(&whole, "whole").await;
    let id = request_id(&response);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["object"], "chat.completion");
    assert_eq!(body["model"], world.model);
    world.receipt(&id, Some(14)).await;
    // Refused fields cannot reach a supplier or reserve money.
    let before = world.supplier.seen.lock().unwrap().len();
    for field in ["logprobs", "response_format", "reasoning_effort"] {
        let mut body = world.body();
        body[field] = json!(true);
        let response = world.post(&body, field).await;
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "{}",
            response.text().await.unwrap()
        );
    }
    assert_eq!(world.supplier.seen.lock().unwrap().len(), before);
    // Equal-weight routes lead alphabetically: Anthropic leads with both enabled.
    // EOF after content must not dispatch the available native fallback.
    world.select(&[0, 1]).await;
    world.supplier.mode.store(3, Ordering::SeqCst);
    let response = world.post(&world.body(), "truncated").await;
    let id = request_id(&response);
    let text = response.text().await.unwrap();
    assert!(text.contains("anthropic_stream_incomplete"), "{text}");
    assert!(!text.contains("[DONE]"));
    assert_eq!(world.supplier.seen.lock().unwrap().len(), before + 1);
    world.receipt(&id, None).await;
    // Cancellation drops the supplier body and settles once under accepted legacy terms.
    world.supplier.mode.store(2, Ordering::SeqCst);
    let mut response = world.post(&world.body(), "cancel").await;
    let id = request_id(&response);
    while let Some(chunk) = response.chunk().await.unwrap() {
        if String::from_utf8_lossy(&chunk).contains("Hello") {
            break;
        }
    }
    drop(response);
    world.receipt(&id, None).await;
    // A pre-body HTTP 503 may rotate to the other protocol under one operation.
    world.supplier.mode.store(0, Ordering::SeqCst);
    world.select(&[0, 1]).await;
    world.supplier.refuse.store(true, Ordering::SeqCst);
    let response = world.post(&world.body(), "failover").await;
    let id = request_id(&response);
    let text = response.text().await.unwrap();
    assert!(text.contains("[DONE]"), "{text}");
    world.receipt(&id, Some(14)).await;
    let attempts: i64 =
        sqlx::query_scalar("SELECT count(*) FROM oxsum.request_attempts WHERE operation_id=$1")
            .bind(id.parse::<Uuid>().unwrap())
            .fetch_one(world.db.pool())
            .await
            .unwrap();
    assert_eq!(attempts, 2);
    let operation = world
        .api(
            reqwest::Method::GET,
            &format!("/api/v1/operations/{id}"),
            Value::Null,
            &world.customer,
        )
        .await;
    assert_eq!(operation["attempts"][0]["protocol"], "anthropic");
    assert_eq!(operation["attempts"][0]["status"], "refused");
    assert_eq!(operation["attempts"][1]["protocol"], "openai");
    assert_eq!(operation["attempts"][1]["status"], "answered");
    let owner_receipt = world
        .api(
            reqwest::Method::GET,
            &format!("/api/v1/business/charge-receipt?identifier={id}"),
            Value::Null,
            &world.owner,
        )
        .await;
    assert_eq!(
        owner_receipt["supplierAttempts"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        owner_receipt["supplierAttempts"][0]["protocol"],
        "anthropic"
    );
    assert_eq!(owner_receipt["supplierAttempts"][1]["protocol"], "openai");
    assert!(owner_receipt["receipt"].get("supplierAttempts").is_none());
    // Supplier diagnostics are separate from the shareable customer receipt.
    // Support staff may read the financial receipt but cannot read this owner audit.
    let owners: Vec<Uuid> = sqlx::query_scalar("UPDATE oxsum.business_staff SET role='support' WHERE business_id=(SELECT business_id FROM oxsum.customer_profiles WHERE organization_id=$1) AND role='owner' RETURNING user_id")
        .bind(world.organization).fetch_all(world.db.pool()).await.unwrap();
    let support_receipt = world
        .api(
            reqwest::Method::GET,
            &format!("/api/v1/business/charge-receipt?identifier={id}"),
            Value::Null,
            &world.owner,
        )
        .await;
    assert!(support_receipt.get("supplierAttempts").is_none());
    assert_eq!(support_receipt["receipt"]["chargedMinor"], 14);
    sqlx::query("UPDATE oxsum.business_staff SET role='owner' WHERE user_id=ANY($1)")
        .bind(owners)
        .execute(world.db.pool())
        .await
        .unwrap();
    let tenants = oxsum_core::Tenants::new(world.db.pool().clone());
    for _ in 0..2 {
        oxsum_core::sweep_stale_holds(
            &world.db,
            &tenants,
            time::OffsetDateTime::now_utc() - time::Duration::minutes(30),
            time::OffsetDateTime::now_utc().date(),
        )
        .await
        .unwrap();
    }
    world.receipt(&id, Some(14)).await;
    let calls = world.supplier.seen.lock().unwrap().len();
    let replay = world.post(&world.body(), "failover").await;
    let _ = replay.bytes().await.unwrap();
    assert_eq!(world.supplier.seen.lock().unwrap().len(), calls);
    {
        let world = self::world(profile).await;
        let tenants = oxsum_core::Tenants::new(world.db.pool().clone());
        // Simulate lost-worker recovery by aging this live translated request's
        // watch row. The sweeper takes the lease; subsequent stream Drop and
        // repeated sweep/replay must lose to the durable zero-charge closure.
        world.select(&[1]).await;
        world.supplier.mode.store(2, Ordering::SeqCst);
        let mut pending = world.post(&world.body(), "recovery-race").await;
        let recovery_id = request_id(&pending);
        let mut prefix = String::new();
        while let Some(chunk) = pending.chunk().await.unwrap() {
            prefix.push_str(&String::from_utf8_lossy(&chunk));
            if prefix.contains("Hello") {
                break;
            }
        }
        sqlx::query(
            "UPDATE oxsum.open_holds SET opened_at=now()-interval '1 hour' WHERE request_id=$1",
        )
        .bind(&recovery_id)
        .execute(world.db.pool())
        .await
        .unwrap();
        for _ in 0..2 {
            oxsum_core::sweep_stale_holds(
                &world.db,
                &tenants,
                time::OffsetDateTime::now_utc() - time::Duration::minutes(30),
                time::OffsetDateTime::now_utc().date(),
            )
            .await
            .unwrap();
        }
        drop(pending);
        let recovered = world.receipt(&recovery_id, Some(0)).await;
        assert_eq!(recovered["settlementKind"], "swept");
        let calls = world.supplier.seen.lock().unwrap().len();
        let replay = world.post(&world.body(), "recovery-race").await;
        assert_eq!(request_id(&replay), recovery_id);
        let _ = replay.bytes().await.unwrap();
        assert_eq!(world.supplier.seen.lock().unwrap().len(), calls);
        world.receipt(&recovery_id, Some(0)).await;
    }
    let bills = world
        .api(
            reqwest::Method::GET,
            "/api/v1/bills",
            Value::Null,
            &world.customer,
        )
        .await;
    assert!(!bills.is_null());
    for id in ids {
        let operation = world
            .api(
                reqwest::Method::GET,
                &format!("/api/v1/operations/{id}"),
                Value::Null,
                &world.customer,
            )
            .await;
        assert!(operation.to_string().contains(&id));
    }
    // Never silently apply the OpenAI-specific recovery contract to Messages.
    let policy = world
        .db
        .publish_billing_policy(
            &world.owner,
            &oxsum_core::BillingPolicyPublish {
                idempotency_key: Uuid::new_v4().to_string(),
                expected_version: 0,
                implementation: "provider-reported-text-v2".into(),
                evidence_window_secs: 900,
                reason: "relay policy boundary".into(),
            },
        )
        .await
        .unwrap();
    world
        .db
        .accept_billing_policy(
            &world.customer,
            &oxsum_core::BillingPolicyAccept {
                expected_organization_id: world.organization,
                idempotency_key: Uuid::new_v4().to_string(),
                version: policy.version,
                digest: policy.digest,
                expected_acceptance_id: None,
            },
        )
        .await
        .unwrap();
    let before = world.supplier.seen.lock().unwrap().len();
    let response = world.post(&world.body(), "unsupported-policy").await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let denied = request_id(&response);
    assert!(
        response
            .text()
            .await
            .unwrap()
            .contains("legacy billing terms")
    );
    assert_eq!(world.supplier.seen.lock().unwrap().len(), before);
    let held: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM oxsum.open_holds WHERE request_id=$1)")
            .bind(denied)
            .fetch_one(world.db.pool())
            .await
            .unwrap();
    assert!(!held);
}

#[tokio::test]
async fn disabled_relay_keeps_chat_on_native_channels() {
    let world = world_with_relay("native", false).await;
    world.select(&[1]).await;
    let response = world
        .post(&world.body(), "native-only-no-credentials")
        .await;
    let _ = response.bytes().await.unwrap();
    assert!(world.supplier.seen.lock().unwrap().is_empty());
    world.select(&[0]).await;
    let response = world.post(&world.body(), "native-only").await;
    assert_eq!(response.status(), StatusCode::OK);
    let id = request_id(&response);
    assert_chat_stream(&response.text().await.unwrap(), false);
    world.receipt(&id, Some(14)).await;
    assert!(!world.supplier.seen.lock().unwrap()[0].0);
}

#[tokio::test]
async fn native_operator_to_bill_cross_protocol_conformance() {
    conformance("native").await;
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway"]
async fn combined_operator_to_bill_cross_protocol_conformance() {
    conformance("combined").await;
}

#[tokio::test]
#[ignore = "matched real-proxy latency measurement"]
async fn matched_stream_latency() {
    let mut output = serde_json::Map::new();
    for profile in ["native", "combined"] {
        let world = world(profile).await;
        world.select(&[1]).await;
        let mut first = Vec::new();
        let mut total = Vec::new();
        for index in 0..25 {
            let start = Instant::now();
            let mut response = world.post(&world.body(), &format!("latency-{index}")).await;
            let id = request_id(&response);
            let mut content = String::new();
            let mut first_content = None;
            while let Some(bytes) = response.chunk().await.unwrap() {
                content.push_str(&String::from_utf8_lossy(&bytes));
                if first_content.is_none() && content.contains("Hello") {
                    first_content = Some(start.elapsed().as_secs_f64() * 1000.0);
                }
            }
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            assert!(content.contains("[DONE]"));
            world.receipt(&id, Some(14)).await;
            if index >= 5 {
                first.push(first_content.unwrap());
                total.push(elapsed);
            }
        }
        first.sort_by(f64::total_cmp);
        total.sort_by(f64::total_cmp);
        output.insert(profile.into(),json!({"requests":20,"errors":0,"chargedMinor":280,"firstContentMs":{"p50":first[9],"p95":first[18]},"endToEndMs":{"p50":total[9],"p95":total[18]},"firstContentSamplesMs":first,"endToEndSamplesMs":total}));
    }
    let result = json!({"supplier":"deterministic loopback Anthropic SSE; 8ms per event; 13-byte fragments","profiles":output});
    println!("{result}");
    if let Ok(path) = std::env::var("OXSUM_RELAY_REPORT") {
        std::fs::write(path, serde_json::to_vec_pretty(&result).unwrap()).unwrap();
    }
}

#[tokio::test]
#[ignore = "interactive local portal fixture; OXSUM_RELAY_DEMO selects its private state file"]
async fn interactive_portal_fixture() {
    let path = std::env::var("OXSUM_RELAY_DEMO").expect("private fixture state path");
    let world = world("combined").await;
    world.select(&[1]).await;
    let state = json!({"portal":world._running.http_base,"baseUrl":format!("{}/v1",world.base),"ownerSession":world.owner,"customerSession":world.customer,"key":world.key,"model":world.model,"channels":world.channels,"organization":world.organization});
    std::fs::write(&path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    println!("Relay portal fixture ready; private state at {path}");
    let deadline = Instant::now() + Duration::from_secs(1800);
    while !std::path::Path::new(&format!("{path}.stop")).exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    std::fs::remove_file(&path).unwrap();
}
