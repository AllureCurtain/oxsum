//! Retired response-cache settings cannot bypass native supplier execution or
//! current authority. Preserve quota, guardrail, scope and proof regressions.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use http_body_util::BodyExt;
use oxsum_core::{Db, Tenants};
use oxsum_server::{Config, Signup};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

/// The operator token the admin app in these tests is configured with.
const OPERATOR_TOKEN: &str = "operator-token-0123456789";

// ── the scripted upstream ────────────────────────────────────────────────────

/// The upstream's state: the answer it gives every model, and what it has been
/// asked; every independently admitted request must execute once.
#[derive(Clone, Default)]
struct Script {
    seen: Arc<Mutex<Vec<Value>>>,
}

impl Script {
    fn seen(&self) -> Vec<Value> {
        self.seen.lock().unwrap().clone()
    }
}

/// Starts the scripted upstream and returns its base URL, as a deployment
/// would configure it. Every completion carries the same usage report so the
/// arithmetic below reads plainly: 10 input and 2 output tokens per call.
async fn start_upstream(script: Script) -> String {
    let app = Router::new()
        .route("/v1/chat/completions", post(upstream))
        .route("/v1/responses", post(responses_upstream))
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

async fn upstream(State(script): State<Script>, axum::Json(body): axum::Json<Value>) -> Response {
    script.seen.lock().unwrap().push(body.clone());
    let model = body["model"].as_str().unwrap_or_default().to_owned();
    axum::Json(json!({
        "id": "chatcmpl-cached",
        "object": "chat.completion",
        "created": 1_700_000_000,
        "model": model,
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "the cached answer"},
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 10,
            "completion_tokens": 2,
            "total_tokens": 12
        }
    }))
    .into_response()
}

async fn responses_upstream(
    State(script): State<Script>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    script.seen.lock().unwrap().push(body.clone());
    axum::Json(json!({
        "id": "resp-cached",
        "object": "response",
        "model": body["model"],
        "status": "completed",
        "output": [{"type": "message", "role": "assistant", "content": [
            {"type": "output_text", "text": "the responses answer"}
        ]}],
        "usage": {"input_tokens": 10, "output_tokens": 2, "total_tokens": 12}
    }))
    .into_response()
}

// ── the world a test runs in ─────────────────────────────────────────────────

/// An app wired to the scripted upstream, one funded organization, and the
/// handles to check what a turn left behind.
struct World {
    app: Router,
    tenants: Tenants,
    tenant_id: String,
    /// The registered organization's id, for the second world's isolation check.
    organization_id: String,
    key: String,
    script: Script,
    channel: String,
    /// The scripted upstream's base URL, resent on every channel `set` — the
    /// endpoint replaces the connection wholesale, and a test that touched
    /// only `semanticCache` must not move it.
    base_url: String,
    /// What its model name is — one per world, since a model belongs to one channel.
    model: String,
    pool: PgPool,
}

impl World {
    /// The ledger of the organization this world registered.
    async fn wallet(&self) -> Arc<oxsum_core::Wallet> {
        self.tenants
            .get(&self.tenant_id)
            .await
            .expect("the organization's ledger opens")
    }

    /// What the settlement entry for a request says, once it is there.
    async fn settlement(&self, request_id: &str) -> Option<Value> {
        let hold_key = format!("req-{request_id}:hold");
        let entry_id = self
            .wallet()
            .await
            .event_id_for(&oxsum_core::settlement_key_for(&hold_key));
        let bundle = self
            .wallet()
            .await
            .receipt_proof(entry_id, None)
            .await
            .expect("the proof is built")
            .map(|bundle| bundle.entry);
        bundle.map(|entry| {
            serde_json::from_str(entry.description().as_str()).expect("the description is JSON")
        })
    }

    /// Waits for a settlement that happens off the response path.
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

    /// Writes this world's channel `semanticCache` through the admin API — the
    /// same call an operator makes, so the test reads what the gateway reads.
    /// The connection fields are resent unchanged: `set` re-credentials and
    /// re-addresses the channel wholesale, and this helper is a settings write,
    /// not a reconfiguration.
    async fn semantic_cache(&self, policy: Value) {
        let app = admin_app(self);
        let (status, body) = call(
            &app,
            "POST",
            "/api/v1/admin/channels",
            Some(json!({
                "name": self.channel,
                "baseUrl": self.base_url,
                "semanticCache": policy,
            })),
            Some(OPERATOR_TOKEN),
        )
        .await;
        assert!(status.is_success(), "the policy write failed: {body}");
    }
}

/// An app over the same database with the operator token configured: the admin
/// surface, as gateway.rs's own copy of the pattern puts it.
fn admin_app(world: &World) -> Router {
    let config = Config::new(Signup::Open, None)
        .with_secret(oxsum_core::SecretKey::from_bytes([7; 32]))
        .with_admin_token(OPERATOR_TOKEN);
    crate::support::app(Db::from_pool(world.pool.clone()), config)
}

macro_rules! world {
    () => {
        match oxsum_testkit::suite_url!() {
            Some(url) => build_world(&url).await,
            None => {
                eprintln!("DATABASE_URL not set, skipping");
                return;
            }
        }
    };
}

async fn build_world(url: &str) -> World {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .connect(url)
        .await
        .expect("connects to PostgreSQL");
    let db = Db::from_pool(pool.clone());
    db.migrate().await.expect("migrates");
    oxsum_testkit::set_registration_fixture(db.pool(), true).await;

    let suffix = uuid::Uuid::new_v4().simple().to_string()[..8].to_owned();
    let channel = format!("cache-{suffix}");
    let model = format!("cached-{suffix}");
    let secret = oxsum_core::SecretKey::from_bytes([7; 32]);
    let script = Script::default();
    let base_url = start_upstream(script.clone()).await;
    db.set_channel_pool_policy(
        &channel,
        &base_url,
        Some(&["upstream-secret".to_owned()]),
        "openai",
        &secret,
        Some(&oxsum_core::ProviderDestinationPolicy {
            network: oxsum_core::ProviderNetwork::Internal,
            allowed_ips: vec![std::net::Ipv4Addr::LOCALHOST.into()],
        }),
    )
    .await
    .expect("the channel is written");
    // Reported fresh input costs one minor unit per token. Historical cache
    // settings must not convert it to the cheaper provider-cache dimension.
    let book = oxsum_core::PriceBook::from_json(
        &channel,
        &json!({
            model.clone(): {
                "inputPricePerMillion": 1_000_000,
                "outputPricePerMillion": 1_000_000,
                "maxOutputTokens": 1000,
                "cacheReadPricePerMillion": 100_000,
            }
        })
        .to_string(),
    )
    .expect("the test's own prices parse");
    for (model, price) in book.models() {
        db.append_price(&channel, model, price.clone(), 100)
            .await
            .expect("the price is written");
    }
    let config = Config::new(Signup::Open, None)
        .with_secret(secret)
        .with_admin_token(OPERATOR_TOKEN);
    oxsum_server::prepare(&db, &config)
        .await
        .expect("the deployment is prepared");
    let app = crate::support::app(db, config);
    let tenants = Tenants::new(pool.clone());

    let (registration, key) = register(&app).await;
    let tenant_id = registration["organization"]["tenantId"]
        .as_str()
        .expect("registration names a tenant")
        .to_owned();
    let organization_id = registration["organization"]["id"]
        .as_str()
        .expect("registration names the organization")
        .to_owned();
    let (status, body) = call(
        &app,
        "POST",
        "/__test/funding",
        Some(json!({"idempotencyKey": "top-1", "amountMinor": 100_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the top-up failed: {body}");
    World {
        app,
        tenants,
        tenant_id,
        organization_id,
        key,
        script,
        channel,
        base_url,
        model,
        pool,
    }
}

/// Registers an organization and returns its document and its first API key.
async fn register(app: &Router) -> (Value, String) {
    let email = format!(
        "cache_{}@example.com",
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

/// One JSON call against the API.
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
        request = request.header("authorization", format!("Bearer {key}"));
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

/// A chat request, answered with its headers and status — the cache marker
/// rides the head, not the body.
async fn chat(app: &Router, key: &str, body: Value) -> (StatusCode, HeaderMap, Value) {
    gateway(app, key, "/v1/chat/completions", body).await
}

async fn gateway(
    app: &Router,
    key: &str,
    path: &str,
    body: Value,
) -> (StatusCode, HeaderMap, Value) {
    gateway_with_headers(app, key, path, body, &[]).await
}

async fn gateway_with_headers(
    app: &Router,
    key: &str,
    path: &str,
    body: Value,
    semantic_headers: &[(&str, &str)],
) -> (StatusCode, HeaderMap, Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {key}"));
    for (name, value) in semantic_headers {
        request = request.header(*name, *value);
    }
    let request = request
        .body(Body::from(body.to_string()))
        .expect("the test's own request");
    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("the router answers");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("collects the body")
        .to_bytes();
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// The same ask the tests repeat: one user turn of text.
fn ask(model: &str, text: &str) -> Value {
    json!({"model": model, "messages": [{"role": "user", "content": text}]})
}

/// Execute a fresh turn and require its financial receipt before continuing.
async fn fresh_request(world: &World, path: &str, body: Value) -> Value {
    let (status, headers, response) = gateway(&world.app, &world.key, path, body).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert!(headers.get("x-oxsum-cache").is_none());
    let id = headers["x-oxsum-request-id"].to_str().unwrap();
    assert_eq!(world.settlement_within(id).await["upstreamAttempts"], 1);
    response
}

#[tokio::test]
async fn historical_cache_settings_never_reuse_a_paid_response() {
    let world = world!();
    let before = world.wallet().await.available().await.unwrap();
    let mut ids = std::collections::HashSet::new();
    for policy in [
        json!({"enabled":true}),
        json!({"enabled":false}),
        json!({"enabled":true,"ttlSeconds":1,"excludeSystem":true}),
    ] {
        world.semantic_cache(policy).await;
        for _ in 0..2 {
            let (status, headers, body) =
                chat(&world.app, &world.key, ask(&world.model, "repeat")).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(headers.get("x-oxsum-cache").is_none());
            let id = headers["x-oxsum-request-id"].to_str().unwrap();
            assert!(ids.insert(id.to_owned()));
            let receipt = world.settlement_within(id).await;
            assert_eq!(receipt["charged"], 12);
            assert_eq!(receipt["upstreamAttempts"], 1);
            assert!(receipt.get("cache").is_none());
        }
    }
    assert_eq!(world.script.seen().len(), 6);
    assert_eq!(world.wallet().await.available().await.unwrap(), before - 72);
    assert_eq!(world.wallet().await.reserved().await.unwrap(), 0);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.cached_responses")
        .fetch_one(&world.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn repeated_quota_funded_calls_commit_independent_proofs() {
    let world = world!();
    world.semantic_cache(json!({"enabled": true})).await;
    let db = Db::from_pool(world.pool.clone());
    let organization = world.organization_id.parse().unwrap();
    let plan = db
        .set_subscription_plan(
            &format!("cache-quota-{}", uuid::Uuid::new_v4()),
            Some(1_000_000),
            oxsum_core::ResetPeriod::Monthly,
            false,
            None,
            None,
            true,
            0,
        )
        .await
        .unwrap();
    let subscription = db
        .bind_subscription(organization, plan.plan_id, "admin", None)
        .await
        .unwrap();
    let wallet = world.wallet().await;
    let before = wallet.available().await.unwrap();
    let request = ask(&world.model, "the quota-funded answer");
    let (status, headers, _) = chat(&world.app, &world.key, request.clone()).await;
    assert_eq!(status, StatusCode::OK);
    let source_request = headers["x-oxsum-request-id"].to_str().unwrap();
    world.settlement_within(source_request).await;
    let (status, headers, _) = chat(&world.app, &world.key, request).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers.get("x-oxsum-cache").is_none());
    let request_id = headers["x-oxsum-request-id"].to_str().unwrap();
    let record = world.settlement_within(request_id).await;
    assert_eq!(record["charged"], 12);
    assert_eq!(record["subscription"]["chargedMinor"], 12);
    assert_eq!(
        record["subscription"]["subscriptionId"],
        subscription.subscription_id.to_string()
    );
    assert!(record.get("cache").is_none());
    assert_eq!(record["upstreamAttempts"], 1);
    let hold_key = format!("req-{request_id}:hold");
    let proof = wallet
        .receipt_proof(
            wallet.event_id_for(&oxsum_core::settlement_key_for(&hold_key)),
            None,
        )
        .await
        .unwrap()
        .unwrap();
    let description = proof.entry.description().as_str();
    assert!(description.len() <= oxsum_core::GATEWAY_SETTLEMENT_JSON_BYTES);
    assert!(oxsum_core::SettlementRecord::parse(description).is_some());
    assert!(
        oxsum_core::verify_bundle(
            &serde_json::to_string(&proof).unwrap(),
            &proof.entry.content_hash()
        )
        .unwrap()
    );
    assert_eq!(
        oxsum_verify::verify_charge(description),
        oxsum_verify::ChargeCheck::Recomputed
    );
    assert_eq!(world.script.seen().len(), 2);
    assert_eq!(wallet.available().await.unwrap(), before);
    assert_eq!(wallet.reserved().await.unwrap(), 0);
    assert_eq!(
        db.active_subscription(organization)
            .await
            .unwrap()
            .unwrap()
            .consumed_minor,
        24
    );
    let usage: (i64, String) = sqlx::query_as(
        "SELECT charged_minor,cost_basis FROM oxsum.usage_records WHERE request_id=$1",
    )
    .bind(request_id)
    .fetch_one(&world.pool)
    .await
    .unwrap();
    assert_eq!(usage, (12, "missing".into()));
    let watches: i64 =
        sqlx::query_scalar("SELECT count(*) FROM oxsum.open_holds WHERE tenant_id=$1")
            .bind(&world.tenant_id)
            .fetch_one(&world.pool)
            .await
            .unwrap();
    assert_eq!(watches, 0);
}

#[tokio::test]
async fn current_guardrails_recheck_repeated_requests_and_answers() {
    let world = world!();
    world.semantic_cache(json!({"enabled": true})).await;
    let body = ask(&world.model, "hello");
    fresh_request(&world, "/v1/chat/completions", body.clone()).await;
    let before = world.wallet().await.available().await.unwrap();
    for pattern in ["the cached answer", "hello"] {
        let policy = format!("guard-{}", world.channel);
        let (status, response) = call(
            &world.app,
            "PUT",
            &format!("/api/v1/admin/guardrail-policies/{policy}"),
            Some(json!({"kind": "keyword", "config": {"patterns": [{"re": pattern, "action": "block"}]}})),
            Some(OPERATOR_TOKEN),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{response}");
        let (status, response) = call(
            &world.app,
            "PUT",
            &format!("/api/v1/admin/guardrail-bindings/channel/{}", world.channel),
            Some(json!({"policies": [policy]})),
            Some(OPERATOR_TOKEN),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{response}");
        let (status, _, response) = chat(&world.app, &world.key, body.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{response}");
        assert_eq!(world.script.seen().len(), 2);
        assert_eq!(world.wallet().await.available().await.unwrap(), before);
    }
}

#[tokio::test]
async fn permission_changes_apply_to_identical_repeated_requests() {
    let world = world!();
    world.semantic_cache(json!({"enabled": true})).await;
    let db = Db::from_pool(world.pool.clone());
    let (org, key) = db.authenticate(&world.key).await.unwrap().unwrap();
    let body = ask(&world.model, "permission snapshot");
    fresh_request(&world, "/v1/chat/completions", body.clone()).await;
    db.update_key_constraints(
        org.id,
        key.key_id,
        oxsum_core::KeyScope::All,
        oxsum_core::KeyConstraints {
            model_allowlist: Some(vec![world.model.clone()]),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .unwrap();
    fresh_request(&world, "/v1/chat/completions", body.clone()).await;
    db.update_key_constraints(
        org.id,
        key.key_id,
        oxsum_core::KeyScope::All,
        oxsum_core::KeyConstraints {
            model_allowlist: Some(vec!["excluded-model".into()]),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .unwrap();
    let balance = world.wallet().await.available().await.unwrap();
    let (status, headers, _) = chat(&world.app, &world.key, body).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(headers.get("x-oxsum-cache").is_none());
    assert_eq!(world.script.seen().len(), 2);
    assert_eq!(world.wallet().await.available().await.unwrap(), balance);
}

#[tokio::test]
async fn credential_revocation_stops_identical_repeated_requests() {
    let world = world!();
    world.semantic_cache(json!({"enabled": true})).await;
    let db = Db::from_pool(world.pool.clone());
    let secret = oxsum_core::SecretKey::from_bytes([7; 32]);
    let original = db
        .channel_credentials(&world.channel)
        .await
        .unwrap()
        .unwrap()[0]
        .credential_id;
    let body = ask(&world.model, "credential context");
    fresh_request(&world, "/v1/chat/completions", body.clone()).await;
    let added = db
        .add_credential(&world.channel, "replacement-upstream-secret", &secret)
        .await
        .unwrap();
    fresh_request(&world, "/v1/chat/completions", body.clone()).await;
    db.set_credential_status(&world.channel, original, "disabled")
        .await
        .unwrap();
    fresh_request(&world, "/v1/chat/completions", body.clone()).await;
    db.drop_credential(&world.channel, original).await.unwrap();
    fresh_request(&world, "/v1/chat/completions", body.clone()).await;
    assert_eq!(world.script.seen().len(), 4);
    let balance = world.wallet().await.available().await.unwrap();
    db.set_credential_status(&world.channel, added.credential_id, "disabled")
        .await
        .unwrap();
    let (status, headers, _) = chat(&world.app, &world.key, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(headers.get("x-oxsum-cache").is_none());
    assert_eq!(world.script.seen().len(), 4);
    assert_eq!(world.wallet().await.available().await.unwrap(), balance);
}

#[tokio::test]
async fn identical_requests_keep_separate_customer_charges() {
    let world = world!();
    world.semantic_cache(json!({"enabled": true})).await;
    chat(&world.app, &world.key, ask(&world.model, "hello?")).await;

    // A second organization on the same deployment, funded and keyed.
    let (registration, other_key) = register(&world.app).await;
    let (status, body) = call(
        &world.app,
        "POST",
        "/__test/funding",
        Some(json!({"idempotencyKey": "top-other", "amountMinor": 100_000_000})),
        Some(&other_key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the other top-up failed: {body}");
    let (status, headers, body) = chat(&world.app, &other_key, ask(&world.model, "hello?")).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the other org's call failed: {body}"
    );
    assert!(
        headers.get("x-oxsum-cache").is_none(),
        "one organization's answer never serves another's"
    );
    assert_eq!(world.script.seen().len(), 2, "the second org went upstream");
    let tenant = registration["organization"]["tenantId"].as_str().unwrap();
    let wallet = world.tenants.get(tenant).await.unwrap();
    assert_eq!(wallet.available().await.unwrap(), 100_000_000 - 12);
    assert_eq!(
        world.wallet().await.available().await.unwrap(),
        100_000_000 - 12
    );
    assert_eq!(wallet.reserved().await.unwrap(), 0);
}

#[tokio::test]
async fn only_explicit_idempotency_reuses_a_completed_turn() {
    let world = world!();
    world.semantic_cache(json!({"enabled":true})).await;
    let body = ask(&world.model, "exact replay");
    let (status, first_headers, first) = gateway_with_headers(
        &world.app,
        &world.key,
        "/v1/chat/completions",
        body.clone(),
        &[("idempotency-key", "one-turn")],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, headers, replay) = gateway_with_headers(
        &world.app,
        &world.key,
        "/v1/chat/completions",
        body,
        &[("idempotency-key", "one-turn")],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replay, first);
    assert_eq!(
        headers["x-oxsum-request-id"],
        first_headers["x-oxsum-request-id"]
    );
    assert_eq!(headers["idempotent-replayed"], "true");
    assert_eq!(world.script.seen().len(), 1);
    assert_eq!(
        world.wallet().await.available().await.unwrap(),
        100_000_000 - 12
    );
    assert_eq!(world.wallet().await.reserved().await.unwrap(), 0);
}

#[tokio::test]
async fn repeated_native_surfaces_keep_separate_usage_evidence() {
    let world = world!();
    world.semantic_cache(json!({"enabled":true})).await;
    for _ in 0..2 {
        fresh_request(
            &world,
            "/v1/chat/completions",
            ask(&world.model, "same text"),
        )
        .await;
        fresh_request(
            &world,
            "/v1/responses",
            json!({"model":world.model,"input":"same text","max_output_tokens":32}),
        )
        .await;
    }
    assert_eq!(world.script.seen().len(), 4);
    assert_eq!(world.wallet().await.reserved().await.unwrap(), 0);
}
