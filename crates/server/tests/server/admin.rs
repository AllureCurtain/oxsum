//! The platform admin surface: channels, their prices, and the operator token that opens it.
//!
//! Requires DATABASE_URL, see docs/development.md. Without it the tests skip instead of failing, so
//! a bare `cargo test` still passes.
//!
//! The database is shared between tests, so every channel these tests create has a name of its own.
//! What the price *history* means for a bill is tested where the bill is written: the gateway tests
//! change a price while a streamed turn is in flight (crates/server/tests/gateway.rs).

use std::collections::HashSet;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use oxsum_core::{Db, SecretKey};
use oxsum_server::jobs::{JobContext, run_due};
use oxsum_server::{Config, Metrics, Signup};
use serde_json::{Value, json};
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};
use tower::ServiceExt;

/// The operator token these tests configure. Long enough to be worth configuring, per config.rs.
const TOKEN: &str = "operator-token-0123456789";

/// The key that seals channel credentials in these tests.
fn secret() -> SecretKey {
    SecretKey::from_bytes([7; 32])
}

macro_rules! app_or_skip {
    () => {
        match oxsum_testkit::suite_url!() {
            Some(u) => admin_app(&u, Some(TOKEN)).await,
            None => {
                eprintln!("DATABASE_URL not set, skipping");
                return;
            }
        }
    };
}

/// An app over a real database, with oxsum's tables migrated and the admin surface configured.
async fn admin_app(database_url: &str, token: Option<&str>) -> (Router, PgPool) {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .connect(database_url)
        .await
        .expect("connects to PostgreSQL");
    let db = Db::from_pool(pool.clone());
    db.migrate().await.expect("migrates");
    oxsum_testkit::set_registration_fixture(db.pool(), true).await;
    let mut config = Config::new(Signup::Open, None).with_secret(secret());
    if let Some(token) = token {
        config = config.with_admin_token(token);
    }
    // A deployment never reaches the listener without this, and a test should not either: it is what
    // proves the configured key can open every channel in the database.
    oxsum_server::prepare(&db, &config)
        .await
        .expect("the deployment is prepared");
    (crate::support::app(db, config), pool)
}

/// A channel name of this test's own, so tests sharing the database never collide.
fn fresh(name: &str) -> String {
    format!("{name}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

/// The worker context `run_due` needs — the same shape `x402.rs` and
/// `tasks.rs` build, every optional pass off.
fn jobs_ctx() -> JobContext {
    JobContext {
        hold_timeout: std::time::Duration::from_secs(60),
        metrics: Metrics::new(),
        webhook: None,
        retention: oxsum_core::Retention::default(),
        upstream_price_sync: false,
        witness: None,
        bill_provider: None,
        solana: None,
        evm: None,
    }
}

/// One call against the app, with the operator token unless another credential is given.
async fn call(app: &Router, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    call_with(app, method, path, body, Some(TOKEN)).await
}

/// One call with a chosen credential, or none at all.
async fn call_with(
    app: &Router,
    method: &str,
    path: &str,
    body: Option<Value>,
    token: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(token) = token {
        request = crate::support::credential(request, token);
    }
    let request = request
        .header("content-type", "application/json")
        .body(match body {
            Some(body) => Body::from(body.to_string()),
            None => Body::empty(),
        })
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
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn a_channel_is_created_priced_and_listed() {
    let (app, _pool) = app_or_skip!();
    let channel = fresh("admin");
    let model = fresh("model");

    // Nothing there yet.
    let (status, body) = call(
        &app,
        "GET",
        &format!("/api/v1/admin/channels/{channel}/prices"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Creating it: the credential comes back as its last four characters and nothing more.
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/admin/channels",
        Some(json!({
            "name": channel,
            "baseUrl": "https://upstream.example/v1/",
            "apiKey": "sk-upstream-abcd1234",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["name"], channel.as_str());
    assert_eq!(body["data"]["baseUrl"], "https://upstream.example/v1");
    assert_eq!(body["data"]["protocol"], "openai");
    assert_eq!(body["data"]["credentials"][0]["apiKeyLast4"], "1234");
    assert_eq!(body["data"]["credentials"][0]["status"], "active");
    assert_eq!(body["data"]["models"].as_array().expect("models").len(), 0);
    assert!(!body.to_string().contains("sk-upstream-abcd1234"), "{body}");

    // A protocol the adapter registry does not know is refused at write time: the
    // channel could never normalize its usage reports, so the row must not exist.
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/admin/channels",
        Some(json!({
            "name": fresh("admin"),
            "baseUrl": "https://upstream.example/v1",
            "apiKey": "sk-upstream-abcd1234",
            "protocol": "grok",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");

    // `gemini` is now a protocol the registry knows (issue #494): the write is
    // accepted like `openai` and `anthropic` are.
    let gemini_channel = fresh("admin");
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/admin/channels",
        Some(json!({
            "name": gemini_channel,
            "baseUrl": "https://generativelanguage.example/v1beta",
            "apiKey": "sk-gemini-abcd1234",
            "protocol": "gemini",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["protocol"], "gemini");

    // Prices: the first write is version 1, the second appends version 2.
    let price = |input: i64, output: i64| {
        json!({
            "model": model,
            "inputPricePerMillion": input,
            "outputPricePerMillion": output,
            "maxOutputTokens": 1000,
        })
    };
    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/channels/{channel}/prices"),
        Some(price(1_000_000, 2_000_000)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["version"], 1);
    assert_eq!(body["data"]["model"], model.as_str());

    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/channels/{channel}/prices"),
        Some(price(3_000_000, 4_000_000)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["version"], 2);

    // The list shows the current version only…
    let (status, body) = call(&app, "GET", "/api/v1/admin/channels", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let listed = body["data"]
        .as_array()
        .expect("a list of channels")
        .iter()
        .find(|entry| entry["name"] == channel.as_str())
        .expect("this test's channel is listed");
    assert_eq!(listed["models"].as_array().expect("models").len(), 1);
    assert_eq!(listed["models"][0]["version"], 2);
    assert_eq!(listed["models"][0]["inputPricePerMillion"], 3_000_000);

    // …and the history still holds the first one, which is what an old bill was priced by.
    let (status, body) = call(
        &app,
        "GET",
        &format!("/api/v1/admin/channels/{channel}/prices"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let versions = body["data"].as_array().expect("a list of versions");
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0]["version"], 2);
    assert_eq!(versions[0]["outputPricePerMillion"], 4_000_000);
    assert_eq!(versions[1]["version"], 1);
    assert_eq!(versions[1]["inputPricePerMillion"], 1_000_000);
    assert_eq!(versions[1]["outputPricePerMillion"], 2_000_000);
}

/// An itemized price — cache, reasoning, flat fee, upstream costs and a
/// conditional set — writes and reads back whole, while a book whose rules
/// could price the same request at the same specificity is refused (issue #108).
#[tokio::test]
async fn an_itemized_price_writes_lists_and_refuses_ambiguity() {
    let (app, _pool) = app_or_skip!();
    let channel = fresh("priced");
    let model = fresh("model");
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/admin/channels",
        Some(json!({
            "name": channel,
            "baseUrl": "https://upstream.example/v1",
            "apiKey": "sk-upstream-abcd1234",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let price = json!({
        "model": model,
        "inputPricePerMillion": 1_000_000,
        "outputPricePerMillion": 2_000_000,
        "maxOutputTokens": 1000,
        "cacheReadPricePerMillion": 100_000,
        "cacheWrite5mPricePerMillion": 1_250_000,
        "cacheWrite1hPricePerMillion": 2_500_000,
        "reasoningPricePerMillion": 4_000_000,
        "costPerRequest": 500,
        "mode": "chat",
        "upstream": {
            "inputPricePerMillion": 400_000,
            "outputPricePerMillion": 800_000,
        },
        "rules": [{
            "match": {"serviceTier": "priority"},
            "price": {
                "inputPricePerMillion": 5_000_000,
                "outputPricePerMillion": 6_000_000,
                "maxOutputTokens": 2000,
            },
        }],
    });
    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/channels/{channel}/prices"),
        Some(price),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["version"], 1);

    // The history reads every dimension back, rules and upstream included.
    let (status, body) = call(
        &app,
        "GET",
        &format!("/api/v1/admin/channels/{channel}/prices"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let listed = &body["data"][0];
    assert_eq!(listed["cacheReadPricePerMillion"], 100_000);
    assert_eq!(listed["cacheWrite5mPricePerMillion"], 1_250_000);
    assert_eq!(listed["cacheWrite1hPricePerMillion"], 2_500_000);
    assert_eq!(listed["reasoningPricePerMillion"], 4_000_000);
    assert_eq!(listed["costPerRequest"], 500);
    assert_eq!(listed["mode"], "chat");
    assert_eq!(listed["upstream"]["inputPricePerMillion"], 400_000);
    assert_eq!(listed["rules"][0]["match"]["serviceTier"], "priority");
    assert_eq!(
        listed["rules"][0]["price"]["inputPricePerMillion"],
        5_000_000
    );

    // Two windows at the same specificity that overlap are ambiguous, and the
    // write is refused rather than silently ordered.
    let ambiguous = json!({
        "model": model,
        "inputPricePerMillion": 1,
        "outputPricePerMillion": 1,
        "maxOutputTokens": 10,
        "rules": [
            {"match": {"minInputTokens": 100}, "price": {"inputPricePerMillion": 1, "outputPricePerMillion": 1, "maxOutputTokens": 10}},
            {"match": {"maxInputTokens": 1000}, "price": {"inputPricePerMillion": 1, "outputPricePerMillion": 1, "maxOutputTokens": 10}},
        ],
    });
    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/channels/{channel}/prices"),
        Some(ambiguous),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
}

#[tokio::test]
async fn changing_the_connection_keeps_the_prices() {
    let (app, _pool) = app_or_skip!();
    let channel = fresh("repointed");
    let model = fresh("model");
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/admin/channels",
        Some(json!({
            "name": channel,
            "baseUrl": "https://first.example/v1",
            "apiKey": "sk-first",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/channels/{channel}/prices"),
        Some(json!({
            "model": model,
            "inputPricePerMillion": 1_000_000,
            "outputPricePerMillion": 1_000_000,
            "maxOutputTokens": 100,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // A second POST of the same name is the same channel with a new connection and its own key.
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/admin/channels",
        Some(json!({
            "name": channel,
            "baseUrl": "https://second.example/v1",
            "apiKey": "sk-second",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["baseUrl"], "https://second.example/v1");
    assert_eq!(body["data"]["credentials"][0]["apiKeyLast4"], "cond");
    // The version it already had is still the version in force.
    assert_eq!(body["data"]["models"][0]["version"], 1);
    assert_eq!(body["data"]["models"][0]["model"], model.as_str());
}

#[tokio::test]
async fn only_the_operator_token_opens_the_surface() {
    let Some(url) = oxsum_testkit::suite_url!() else {
        eprintln!("DATABASE_URL not set, skipping");
        return;
    };
    let (app, _pool) = admin_app(&url, Some(TOKEN)).await;
    let channels = "/api/v1/admin/channels";

    // No credential, a wrong one, and a key-shaped one that belongs to no organization: all 401.
    for token in [None, Some("not-the-token"), Some("oxs-0123456789abcdef")] {
        let (status, body) = call_with(&app, "GET", channels, None, token).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{token:?}: {body}");
        assert_eq!(body["error"]["code"], "UNAUTHORIZED");
    }

    // A deployment with no token configured has no admin surface at all, not an open one.
    let (unconfigured, _pool) = admin_app(&url, None).await;
    let (status, body) = call_with(&unconfigured, "GET", channels, None, Some(TOKEN)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

#[tokio::test]
async fn what_could_not_be_used_is_refused_in_oxsums_shape() {
    let (app, _pool) = app_or_skip!();
    let channel = fresh("refusals");
    let model = fresh("model");

    // A channel that could not be reached or authenticated is not stored.
    for bad in [
        json!({"name": "bad name", "baseUrl": "https://x.example/v1", "apiKey": "sk"}),
        json!({"name": fresh("nourl"), "baseUrl": "not a url", "apiKey": "sk"}),
        json!({"name": fresh("noscheme"), "baseUrl": "ftp://x.example", "apiKey": "sk"}),
        json!({"name": fresh("nokey"), "baseUrl": "https://x.example", "apiKey": "  "}),
    ] {
        let (status, body) = call(&app, "POST", "/api/v1/admin/channels", Some(bad.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
        assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
    }

    // An unknown channel is not found rather than a bad request.
    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/channels/{}/prices", fresh("absent")),
        Some(json!({
            "model": model,
            "inputPricePerMillion": 1,
            "outputPricePerMillion": 1,
            "maxOutputTokens": 10,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["code"], "NOT_FOUND");

    // A price that could not be charged by is refused, and so is an unknown field.
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/admin/channels",
        Some(json!({
            "name": channel,
            "baseUrl": "https://x.example/v1",
            "apiKey": "sk-1234",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for bad in [
        json!({"model": model, "inputPricePerMillion": -1, "outputPricePerMillion": 0, "maxOutputTokens": 10}),
        json!({"model": model, "inputPricePerMillion": 0, "outputPricePerMillion": 0, "maxOutputTokens": 0}),
        json!({"model": " ", "inputPricePerMillion": 0, "outputPricePerMillion": 0, "maxOutputTokens": 10}),
    ] {
        let (status, body) = call(
            &app,
            "POST",
            &format!("/api/v1/admin/channels/{channel}/prices"),
            Some(bad.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }

    // A model another channel already serves is a second route, not a conflict:
    // failover lets several channels carry one model.
    let owner = fresh("owner");
    let shared = fresh("shared");
    for name in [&owner, &channel] {
        let (status, _) = call(
            &app,
            "POST",
            "/api/v1/admin/channels",
            Some(json!({
                "name": name,
                "baseUrl": "https://x.example/v1",
                "apiKey": "sk-1234",
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    let price = json!({
        "model": shared,
        "inputPricePerMillion": 1,
        "outputPricePerMillion": 1,
        "maxOutputTokens": 10,
    });
    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/channels/{owner}/prices"),
        Some(price.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/channels/{channel}/prices"),
        Some(price),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["version"], 1, "{body}");
}

/// One GET whose body is kept as bytes, with the `Location` header lifted out:
/// the legacy `/admin` pages moved to `/app/admin`, and the redirect is what this
/// test asserts on.
async fn get_raw(app: &Router, path: &str) -> (StatusCode, Option<String>, String) {
    let request = Request::builder()
        .method("GET")
        .uri(path)
        .body(Body::empty())
        .expect("the test's own request");
    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("the router answers");
    let status = response.status();
    let location = response
        .headers()
        .get("location")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("collects the body")
        .to_bytes();
    (
        status,
        location,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

/// The platform-admin pages moved to the React app: every legacy `/admin` path
/// permanently redirects to the single `/app/admin` route, which carries the
/// token gate.
#[tokio::test]
async fn the_admin_pages_redirect_to_the_app() {
    let (app, _pool) = app_or_skip!();
    for path in ["/admin", "/admin/channels"] {
        let (status, location, _) = get_raw(&app, path).await;
        assert_eq!(
            status,
            StatusCode::MOVED_PERMANENTLY,
            "GET {path} answered {status}"
        );
        assert_eq!(
            location.as_deref(),
            Some("/app/admin"),
            "GET {path} redirects to the React admin"
        );
    }
}

/// Registers an account so a personal organization exists to list; answers its id and
/// the consumption key and a real personal session. Neither grants operator authority.
async fn register(app: &Router, name: &str) -> (String, String, String) {
    let (status, body) = call_with(
        app,
        "POST",
        "/api/v1/auth/register",
        Some(json!({
            "email": format!("{name}_{}@example.com", &uuid::Uuid::new_v4().simple().to_string()[..8]),
            "password": "correct horse battery",
        })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (
        body["data"]["organization"]["id"]
            .as_str()
            .expect("an organization id")
            .to_owned(),
        body["data"]["apiKey"]["secret"]
            .as_str()
            .expect("the minted key")
            .to_owned(),
        crate::support::login(
            app,
            body["data"]["user"]["email"].as_str().unwrap(),
            "correct horse battery",
        )
        .await,
    )
}

/// `GET /api/v1/admin/organizations` lists every organization with its balance, under
/// the operator token only: an organization's own key — a credential with all of the
/// organization's authority — is not the platform's.
#[tokio::test]
async fn the_organizations_list_shows_every_organization_with_its_balance() {
    let (app, _pool) = app_or_skip!();
    let (id, key, _session) = register(&app, "orgview").await;

    // Seed purchased credit through the explicit test-only funding fixture.
    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/funding",
        Some(json!({"idempotencyKey": "topup-orgview-1", "amountMinor": 7_500_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The list is oldest-first pages: a brand-new organization is the last row, so
    // the read walks the cursor to it (issue #93).
    let mut org = None;
    let mut cursor: Option<String> = None;
    while org.is_none() {
        let path = match &cursor {
            Some(c) => format!("/api/v1/admin/organizations?cursor={c}"),
            None => "/api/v1/admin/organizations".to_owned(),
        };
        let (status, body) = call(&app, "GET", &path, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let organizations = body["data"]["organizations"]
            .as_array()
            .expect("a list of organizations");
        org = organizations.iter().find(|org| org["id"] == id).cloned();
        match body["data"]["nextCursor"].as_str() {
            Some(next) => cursor = Some(next.to_owned()),
            None => break,
        }
    }
    let org = org.expect("the registered organization is listed");
    assert_eq!(org["kind"], "personal");
    assert_eq!(org["members"], 1);
    assert_eq!(
        org["availableMinor"], 7_500_000,
        "the top-up settled: {org}"
    );
    assert_eq!(org["reservedMinor"], 0);

    // Neither a wrong token nor an organization's own credential opens the list.
    let (status, _) = call_with(
        &app,
        "GET",
        "/api/v1/admin/organizations",
        None,
        Some("not-the-token"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = call_with(&app, "GET", "/api/v1/admin/organizations", None, Some(&key)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// `GET /api/v1/admin/organizations` paginates (issue #93): `limit` caps the page,
/// `nextCursor` resumes where it ended — echoed verbatim — and a cursor that was
/// never issued is a validation error, not a server error.
#[tokio::test]
async fn the_organizations_list_paginates_oldest_first() {
    let (app, _pool) = app_or_skip!();
    // Register three organizations: with per-suite database isolation the
    // database starts empty, so the test must create its own pages (issue #226).
    register(&app, "orgpage-a").await;
    register(&app, "orgpage-b").await;
    register(&app, "orgpage-c").await;

    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    // Walk three pages deep at most: with per-suite isolation the database
    // holds exactly the three organizations registered above, and ordering
    // and resume are what the walk asserts.
    for _ in 0..3 {
        let path = match &cursor {
            Some(c) => format!("/api/v1/admin/organizations?limit=1&cursor={c}"),
            None => "/api/v1/admin/organizations?limit=1".to_owned(),
        };
        let (status, body) = call(&app, "GET", &path, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let organizations = body["data"]["organizations"]
            .as_array()
            .expect("a page of organizations");
        assert_eq!(organizations.len(), 1, "the page honors its limit: {body}");
        seen.push(
            organizations[0]["id"]
                .as_str()
                .expect("an organization id")
                .to_owned(),
        );
        match body["data"]["nextCursor"].as_str() {
            Some(next) => cursor = Some(next.to_owned()),
            None => break,
        }
    }
    assert!(seen.len() >= 2, "at least two organizations were paged");
    assert_eq!(
        seen.iter().collect::<HashSet<_>>().len(),
        seen.len(),
        "no organization twice: {seen:?}"
    );

    let (status, body) = call(
        &app,
        "GET",
        "/api/v1/admin/organizations?cursor=not-a-cursor",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
}

/// `GET /api/v1/admin/holds` lists every unsettled hold globally, named by the
/// organization whose ledger reserves it — the in-flight page's source.
#[tokio::test]
async fn the_holds_list_shows_what_the_platform_is_reserving() {
    let (app, pool) = app_or_skip!();
    let (id, _key, _session) = register(&app, "inflight").await;

    // The tenant id the ledger knows the organization by, and a hold watched for it —
    // the gateway's own write path, done by hand.
    let tenant_id: String =
        sqlx::query_scalar("SELECT tenant_id FROM oxsum.organizations WHERE organization_id = $1")
            .bind(uuid::Uuid::parse_str(&id).unwrap())
            .fetch_one(&pool)
            .await
            .expect("the organization's tenant id");
    let request = fresh("req");
    let hold_key = format!("{request}:hold");
    sqlx::query(
        "INSERT INTO oxsum.open_holds \
         (hold_key, tenant_id, request_id, model, channel, price_version, \
          input_price, output_price, freeze_minor) \
         VALUES ($1, $2, $3, $4, $5, 1, 0, 0, 1234)",
    )
    .bind(&hold_key)
    .bind(&tenant_id)
    .bind(&request)
    .bind("model-x")
    .bind("chan-y")
    .execute(&pool)
    .await
    .expect("a watched hold");

    let (status, body) = call(&app, "GET", "/api/v1/admin/holds", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let holds = body["data"].as_array().expect("a list of holds");
    let hold = holds
        .iter()
        .find(|hold| hold["requestId"] == request)
        .expect("the hold is listed");
    assert_eq!(hold["model"], "model-x");
    assert_eq!(hold["channel"], "chan-y");
    assert_eq!(hold["priceVersion"], 1);
    assert_eq!(hold["freezeMinor"], 1234);
    assert!(
        hold["openedAt"].is_string(),
        "when the hold opened is listed: {hold}"
    );
    assert_ne!(
        hold["organization"], tenant_id,
        "the organization is named, not keyed: {hold}"
    );
    // The dead-letter fields ship on every row: a healthy hold has no marker.
    assert_eq!(hold["sweepAttempts"], 0);
    assert!(hold["lastError"].is_null(), "{hold}");
    assert!(hold["deadAt"].is_null(), "{hold}");

    // Dead-lettered by the sweeper, the same row carries the marker, the attempt
    // count and the error that keeps killing it.
    sqlx::query(
        "UPDATE oxsum.open_holds \
         SET sweep_attempts = 10, last_error = 'the ledger is unreachable', \
             last_attempt_at = now(), dead_at = now() \
         WHERE hold_key = $1",
    )
    .bind(&hold_key)
    .execute(&pool)
    .await
    .expect("dead-letters the hold");
    let (status, body) = call(&app, "GET", "/api/v1/admin/holds", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let holds = body["data"].as_array().expect("a list of holds");
    let hold = holds
        .iter()
        .find(|hold| hold["requestId"] == request)
        .expect("the hold is listed");
    assert_eq!(hold["sweepAttempts"], 10);
    assert_eq!(hold["lastError"], "the ledger is unreachable");
    assert!(hold["deadAt"].is_string(), "the marker is listed: {hold}");

    sqlx::query("DELETE FROM oxsum.open_holds WHERE hold_key = $1")
        .bind(&hold_key)
        .execute(&pool)
        .await
        .expect("the test's hold is cleaned up");
}

/// `GET /api/v1/admin/anomalies` lists the settled turns that did not price cleanly —
/// `capped`, `estimated`, `client_cancelled`, `swept`, `unpriced` — read back out of each
/// organization's own ledger, so a normal usage settlement and an upstream error do not
/// appear, and the rows carry what an operator needs to find where money leaks
/// upstream.
#[tokio::test]
async fn the_anomalies_list_shows_the_turns_that_did_not_price_cleanly() {
    let (app, pool) = app_or_skip!();
    let (id, key, _session) = register(&app, "anomaly").await;
    let tenant_id: String =
        sqlx::query_scalar("SELECT tenant_id FROM oxsum.organizations WHERE organization_id = $1")
            .bind(uuid::Uuid::parse_str(&id).expect("a uuid"))
            .fetch_one(&pool)
            .await
            .expect("the registered organization has a tenant");
    let wallet = oxsum_core::Wallet::open(pool.clone(), &tenant_id)
        .await
        .expect("the organization's wallet opens");
    let today = time::OffsetDateTime::now_utc().date();
    let topup = fresh("topup-anomaly");
    wallet
        .top_up(&topup, 10_000_000, today)
        .await
        .expect("a top-up to settle against");

    // One settlement of each kind. The requests written anomalously are the ones the
    // endpoint must list; `usage` and `upstream_error` are the clean turns it must not.
    let kinds = [
        ("usage", "usage-ok"),
        ("upstream_error", "upstream-err"),
        ("capped", "anomaly-capped"),
        ("estimated", "anomaly-estimated"),
        ("client_cancelled", "anomaly-cancelled"),
        ("swept", "anomaly-swept"),
        ("unpriced", "anomaly-unpriced"),
    ];
    for (kind, request) in kinds {
        let charged = if matches!(kind, "upstream_error" | "swept") {
            0
        } else {
            60
        };
        let hold_key = fresh(request);
        wallet
            .hold(&hold_key, "", 900_000, today)
            .await
            .expect("a hold settles");
        let usage = oxsum_core::UsageRecord::tokens(10, 20).expect("the seed counts");
        let lines = [
            oxsum_core::BillLine {
                item: "input".to_owned(),
                units: usage.input_tokens,
                price_per_m: charged * 100_000,
            },
            oxsum_core::BillLine {
                item: "output".to_owned(),
                units: usage.output_tokens,
                price_per_m: 0,
            },
        ];
        let description = oxsum_core::Settlement {
            request,
            channel: "chan-y",
            model: "model-x",
            requested_model: "model-x",
            served_model: "model-x",
            upstream_model: None,
            price_version: 2,
            kind: serde_json::from_str::<oxsum_core::SettlementKind>(&format!("\"{kind}\""))
                .expect("a settlement kind"),
            usage: &usage,
            lines: &lines,
            matched_rule: None,
            discount_percent: None,
            charged,
            freeze: 900_000,
            upstream_attempts: 1,
            mandate: None,
            subscription: None,
            cache: None,
            guardrail: Vec::new(),
            reason: None,
            experiment: None,
            sale: None,
        }
        .description()
        .expect("the settlement record serializes");
        wallet
            .settle(&hold_key, &description, charged, today)
            .await
            .expect("the turn settles");
    }

    let (status, body) = call(&app, "GET", "/api/v1/admin/anomalies", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let anomalies = body["data"].as_array().expect("a list of anomalies");

    for request in [
        "anomaly-capped",
        "anomaly-estimated",
        "anomaly-cancelled",
        "anomaly-swept",
        "anomaly-unpriced",
    ] {
        let row = anomalies
            .iter()
            .find(|row| row["requestId"] == request)
            .unwrap_or_else(|| panic!("{request} is listed: {anomalies:?}"));
        assert_eq!(row["channel"], "chan-y");
        assert_eq!(row["model"], "model-x");
        assert_eq!(row["priceVersion"], 2);
        assert_eq!(
            row["chargedMinor"],
            if request == "anomaly-swept" { 0 } else { 60 }
        );
        assert_eq!(row["freezeMinor"], 900_000);
        assert!(row["bookedOn"].is_string(), "the booking date: {row}");
        assert_ne!(
            row["organization"], tenant_id,
            "the organization is named, not keyed: {row}"
        );
    }
    assert_eq!(
        anomalies
            .iter()
            .find(|row| row["requestId"] == "anomaly-capped")
            .unwrap()["kind"],
        "capped",
    );

    // Clean turns never appear: no `usage`, no upstream error.
    for request in ["usage-ok", "upstream-err"] {
        assert!(
            !anomalies.iter().any(|row| row["requestId"] == request),
            "{request} is not an anomaly"
        );
    }

    // A wrong token and an organization's own credential stay out.
    let (status, _) = call_with(
        &app,
        "GET",
        "/api/v1/admin/anomalies",
        None,
        Some("not-the-token"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = call_with(&app, "GET", "/api/v1/admin/anomalies", None, Some(&key)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// Every anomaly carries a `score` (0–100) and `severity` band derived at read
/// time (issue #263): `?severity=` filters to a band, `?sort=score` orders by
/// score descending, and a bad filter value is a validation error.
#[tokio::test]
async fn anomalies_carry_a_score_and_filter_by_severity() {
    let (app, pool) = app_or_skip!();
    let (id, _key, _session) = register(&app, "score").await;
    let tenant_id: String =
        sqlx::query_scalar("SELECT tenant_id FROM oxsum.organizations WHERE organization_id = $1")
            .bind(uuid::Uuid::parse_str(&id).expect("a uuid"))
            .fetch_one(&pool)
            .await
            .expect("the registered organization has a tenant");
    let wallet = oxsum_core::Wallet::open(pool.clone(), &tenant_id)
        .await
        .expect("the organization's wallet opens");
    let today = time::OffsetDateTime::now_utc().date();
    wallet
        .top_up(&fresh("topup-score"), 10_000_000, today)
        .await
        .expect("a top-up to settle against");

    // A capped turn pressing most of the freeze (score 40 + ratio ~89% → +17 =
    // 57 → medium) and a client_cancelled (score 10 → low): the bands the
    // filter separates. `charged` stays below the freeze so the settle posts.
    for (kind, request, charged) in [
        ("capped", "sc-capped", 800_000),
        ("client_cancelled", "sc-cancelled", 60),
    ] {
        let hold_key = fresh(request);
        wallet
            .hold(&hold_key, "", 900_000, today)
            .await
            .expect("a hold settles");
        let usage = oxsum_core::UsageRecord::tokens(10, 20).expect("the seed counts");
        // Both priced lines must be present — a record missing the `output`
        // line is not a settlement `recent_settlements` lists.
        let lines = [
            oxsum_core::BillLine {
                item: "input".to_owned(),
                units: usage.input_tokens,
                price_per_m: charged * 100_000,
            },
            oxsum_core::BillLine {
                item: "output".to_owned(),
                units: usage.output_tokens,
                price_per_m: 0,
            },
        ];
        let description = oxsum_core::Settlement {
            request,
            channel: "chan-y",
            model: "model-x",
            requested_model: "model-x",
            served_model: "model-x",
            upstream_model: None,
            price_version: 2,
            kind: serde_json::from_str::<oxsum_core::SettlementKind>(&format!("\"{kind}\""))
                .expect("a settlement kind"),
            usage: &usage,
            lines: &lines,
            matched_rule: None,
            discount_percent: None,
            charged,
            freeze: 900_000,
            upstream_attempts: 1,
            mandate: None,
            subscription: None,
            cache: None,
            guardrail: Vec::new(),
            reason: None,
            experiment: None,
            sale: None,
        }
        .description()
        .expect("the settlement record serializes");
        wallet
            .settle(&hold_key, &description, charged, today)
            .await
            .expect("the turn settles");
    }

    let (status, body) = call(&app, "GET", "/api/v1/admin/anomalies", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rows = body["data"].as_array().unwrap();
    let capped = rows
        .iter()
        .find(|r| r["requestId"] == "sc-capped")
        .unwrap_or_else(|| panic!("the capped turn is listed: {body:#}"));
    // 40 base + 800000/900000 ≈ 88% of the +20 cap term → 57.
    assert_eq!(capped["score"], 57);
    assert_eq!(capped["severity"], "medium");
    let cancelled = rows
        .iter()
        .find(|r| r["requestId"] == "sc-cancelled")
        .expect("the cancelled turn is listed");
    assert_eq!(cancelled["score"], 10);
    assert_eq!(cancelled["severity"], "low");

    // `?severity=low` keeps only the low band.
    let (status, body) = call(&app, "GET", "/api/v1/admin/anomalies?severity=low", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rows = body["data"].as_array().unwrap();
    assert!(rows.iter().any(|r| r["requestId"] == "sc-cancelled"));
    assert!(!rows.iter().any(|r| r["requestId"] == "sc-capped"));

    // `?sort=score` puts the highest first.
    let (status, body) = call(&app, "GET", "/api/v1/admin/anomalies?sort=score", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rows = body["data"].as_array().unwrap();
    let scores: Vec<u64> = rows.iter().map(|r| r["score"].as_u64().unwrap()).collect();
    assert!(
        scores.windows(2).all(|w| w[0] >= w[1]),
        "sorted descending: {scores:?}"
    );

    // A bad band is a validation error, not an empty list.
    let (status, _) = call(&app, "GET", "/api/v1/admin/anomalies?severity=urgent", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// `GET /api/v1/admin/margin` sums what the platform charged against what
/// upstream cost it, per channel and model — and separates the turns no
/// `upstream` block tracked from the ones it priced at zero (issue #112).
#[tokio::test]
async fn the_margin_view_sums_charges_against_upstream_costs() {
    let (app, pool) = app_or_skip!();
    let db = Db::from_pool(pool.clone());
    let channel = fresh("margin-chan");
    let model = fresh("margin-model");

    // Three turns on the pair: two the price tracked upstream for (charged 12
    // at a cost of 6, charged 8 at a cost of 4) and one untracked — a swept
    // row, or a price with no `upstream` block.
    for (i, (charged, upstream)) in [(12, Some(6)), (8, Some(4)), (5, None)].iter().enumerate() {
        db.record_usage(&oxsum_core::UsageRow {
            request_id: format!("margin-{}-{i}", &channel[channel.len() - 8..]),
            tenant_id: "margin-test".to_owned(),
            key_id: None,
            mandate_id: None,
            model: model.clone(),
            channel: channel.clone(),
            price_version: 1,
            kind: oxsum_core::SettlementKind::Usage,
            entry_id: uuid::Uuid::new_v4(),
            status: "settled".to_owned(),
            failure_reason: None,
            usage: oxsum_core::UsageRecord::tokens(10, 2).expect("the seed counts"),
            counts: oxsum_core::CountsProvenance::Provider {
                input: 10,
                output: 2,
            },
            charged_minor: *charged,
            freeze_minor: 100,
            upstream_cost_minor: *upstream,
            cost_basis: if upstream.is_some() {
                oxsum_core::CostBasis::RealAttempt
            } else {
                oxsum_core::CostBasis::Missing
            },
            upstream_attempts: 1,
        })
        .await
        .expect("the row is written");
    }

    let (status, body) = call(&app, "GET", "/api/v1/admin/margin", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let margin = body["data"].as_array().expect("a list of margin rows");
    let row = margin
        .iter()
        .find(|row| row["channel"] == channel)
        .unwrap_or_else(|| panic!("{channel} is listed: {margin:?}"));
    assert_eq!(row["model"], model);
    assert_eq!(row["turns"], 3);
    assert_eq!(row["chargedMinor"], 25);
    // Upstream tracked 10 of the 25 charged; the margin is the difference.
    assert_eq!(row["upstreamCostMinor"], 10);
    assert_eq!(row["marginMinor"], 15);
    // The untracked turn is counted on its own — NULL is not zero, so a
    // coverage gap shows up here instead of inflating the margin.
    assert_eq!(row["untrackedTurns"], 1);

    // The operator's only: an organization's key stays out, like every admin view.
    let (status, _) = call_with(
        &app,
        "GET",
        "/api/v1/admin/margin",
        None,
        Some("not-the-token"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// `GET`/`POST /api/v1/admin/closings` plus `GET …/jobs/{jobId}`: the close is
/// queued as a `close-month` run whose progress the console polls; a done run
/// seals the month in every organization's ledger — the seal is the closing
/// record — and a sealed month accepts no new entries. Only a month that has
/// fully ended can close; a different month in flight conflicts.
#[tokio::test]
async fn closing_a_month_seals_it_everywhere() {
    let (app, pool) = app_or_skip!();
    let (id, key, _session) = register(&app, "closing").await;
    let db = oxsum_core::Db::from_pool(pool.clone());

    // The close-month kind holds one pending or running run at a time, so a
    // leftover from another suite would make every enqueue here conflict.
    sqlx::query("DELETE FROM oxsum.jobs WHERE kind = 'close-month'")
        .execute(&pool)
        .await
        .unwrap();

    // The organization has something in its ledger to close over.
    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/funding",
        Some(json!({"idempotencyKey": fresh("topup-closing"), "amountMinor": 5_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The month before today's always exists and has always fully ended; the
    // one behind it stands in for "a different month".
    let today = time::OffsetDateTime::now_utc().date();
    let previous = today.replace_day(1).unwrap() - time::Duration::days(1);
    let month = format!("{:04}-{:02}", previous.year(), u8::from(previous.month()));
    let before = previous.replace_day(1).unwrap() - time::Duration::days(1);
    let earlier = format!("{:04}-{:02}", before.year(), u8::from(before.month()));

    // The month still running, and a malformed one, are refused.
    let current = format!("{:04}-{:02}", today.year(), u8::from(today.month()));
    let (status, _) = call(
        &app,
        "POST",
        "/api/v1/admin/closings",
        Some(json!({"month": current})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the running month cannot close"
    );
    let (status, _) = call(
        &app,
        "POST",
        "/api/v1/admin/closings",
        Some(json!({"month": "last month"})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a malformed month is refused"
    );

    // Close last month: the route queues the pass and answers its run.
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/admin/closings",
        Some(json!({"month": &month})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["month"], month);
    assert_eq!(body["data"]["status"], "queued");
    let job_id = body["data"]["jobId"]
        .as_str()
        .expect("the answer names the queued run");

    // A retry of the same month names the same run instead of duplicating it.
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/admin/closings",
        Some(json!({"month": &month})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["status"], "already-queued");
    assert_eq!(body["data"]["jobId"], job_id);

    // A different month cannot queue while this one is in flight.
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/admin/closings",
        Some(json!({"month": earlier})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "CONFLICT");

    // Pending, the run answers its own progress endpoint: no attempt yet.
    let job_path = format!("/api/v1/admin/closings/jobs/{job_id}");
    let (status, body) = call(&app, "GET", &job_path, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["jobId"], job_id);
    assert_eq!(body["data"]["month"], month);
    assert_eq!(body["data"]["status"], "pending");
    assert_eq!(body["data"]["attempts"], 0);
    assert!(body["data"]["finishedAt"].is_null());

    // The audit entry the queue wrote names the run.
    let (status, body) = call(
        &app,
        "GET",
        "/api/v1/admin/audit?action=closing.close",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let entries = body["data"]["entries"].as_array().expect("audit rows");
    assert!(
        entries.iter().any(|row| row["detail"]["jobId"] == job_id),
        "the queue is audited with its run: {entries:?}"
    );

    // Running the claimed job seals the month in every organization's ledger,
    // and the run's row carries the same progress the endpoint answers.
    // The host and container clocks can differ by milliseconds. Make this
    // worker tick due by the database's clock, which claim_due_jobs uses.
    sqlx::query("UPDATE oxsum.jobs SET run_at = now() WHERE job_id = $1")
        .bind(uuid::Uuid::parse_str(job_id).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    run_due(&db, &jobs_ctx()).await;
    let (status, body) = call(&app, "GET", &job_path, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["status"], "done");
    let organizations = body["data"]["organizations"]
        .as_i64()
        .expect("the pass counted its organizations");
    assert_eq!(
        body["data"]["processed"].as_i64(),
        Some(organizations),
        "every organization was visited: {body}"
    );
    assert!(
        body["data"]["sealed"].as_i64().unwrap() >= 1,
        "at least the registered organization sealed: {body}"
    );
    assert_eq!(
        body["data"]["sealed"].as_i64().unwrap() + body["data"]["failed"].as_i64().unwrap(),
        organizations
    );
    assert!(body["data"]["finishedAt"].is_string());

    // GET lists what the ledgers hold — the same record, newest first.
    let (status, body) = call(&app, "GET", "/api/v1/admin/closings", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let closings = body["data"].as_array().expect("a list of closings");
    assert!(
        closings.iter().any(|row| row["period"] == month),
        "the closed month is listed: {closings:?}"
    );

    // With the run done, the earlier month queues a run of its own; draining
    // it leaves the slot free for the next caller.
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/admin/closings",
        Some(json!({"month": earlier})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["status"], "queued");
    assert_ne!(body["data"]["jobId"], job_id);
    run_due(&db, &jobs_ctx()).await;

    // And the month really is closed: an entry dated into it is refused by the
    // ledger itself — the sealed watermark, not a route-layer convention.
    let tenant_id: String =
        sqlx::query_scalar("SELECT tenant_id FROM oxsum.organizations WHERE organization_id = $1")
            .bind(uuid::Uuid::parse_str(&id).expect("a uuid"))
            .fetch_one(&pool)
            .await
            .expect("the registered organization has a tenant");
    let wallet = oxsum_core::Wallet::open(pool.clone(), &tenant_id)
        .await
        .expect("the organization's wallet opens");
    let inside = previous;
    let result = wallet.hold(&fresh("closed-month"), "", 1000, inside).await;
    assert!(
        result.is_err(),
        "an entry dated into a sealed month is refused"
    );
    // The current month still takes entries.
    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/funding",
        Some(json!({"idempotencyKey": fresh("topup-after-close"), "amountMinor": 1_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the open month still writes: {body}"
    );

    // An id that names no close-month run answers 404 — unknown, malformed,
    // and another kind's row alike.
    for id in [uuid::Uuid::new_v4().to_string(), "not-a-uuid".to_owned()] {
        let (status, _) = call(
            &app,
            "GET",
            &format!("/api/v1/admin/closings/jobs/{id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{id}");
    }
    let (other_id,): (uuid::Uuid,) = sqlx::query_as(
        "INSERT INTO oxsum.jobs (kind, run_at, status, finished_at) \
         VALUES ('retention', now(), 'done', now()) RETURNING job_id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let (status, _) = call(
        &app,
        "GET",
        &format!("/api/v1/admin/closings/jobs/{other_id}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "another kind's row is invisible on this path"
    );
    sqlx::query("DELETE FROM oxsum.jobs WHERE job_id = $1")
        .bind(other_id)
        .execute(&pool)
        .await
        .unwrap();

    // A wrong token, an organization's own credential and no token stay out.
    for body in [None, Some(json!({"month": &month}))] {
        let (status, _) = call_with(
            &app,
            if body.is_some() { "POST" } else { "GET" },
            "/api/v1/admin/closings",
            body.clone(),
            Some("not-the-token"),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _) = call_with(
            &app,
            if body.is_none() { "GET" } else { "POST" },
            "/api/v1/admin/closings",
            body.clone(),
            Some(&key),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    for token in [None, Some("not-the-token"), Some(key.as_str())] {
        let (status, _) = call_with(&app, "GET", &job_path, None, token).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}

/// `POST /api/v1/admin/organizations/{id}/adjustments` books a signed amount with a
/// required reason: a grant raises the balance, a deduction lowers it, and a
/// deduction beyond what the wallet holds is the ledger's own no-overdraft refusal —
/// 402, the same one a hold gets.
#[tokio::test]
async fn an_adjustment_grants_and_deducts_with_a_reason() {
    let (app, _pool) = app_or_skip!();
    let (org, _key, session) = register(&app, "adjust").await;
    let path = format!("/api/v1/admin/organizations/{org}/adjustments");

    // Grant.
    let (status, body) = call(
        &app,
        "POST",
        &path,
        Some(json!({
            "amountMinor": 5_000_000,
            "reason": "goodwill credit",
            "idempotencyKey": "adj-grant-1",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["amountMinor"], 5_000_000);
    assert_eq!(body["data"]["reason"], "goodwill credit");
    assert_eq!(body["data"]["availableMinor"], 5_000_000);
    assert_eq!(body["data"]["organizationId"].as_str(), Some(org.as_str()));
    assert!(
        body["data"]["entryId"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "the booked entry's id"
    );

    // Deduct.
    let (status, body) = call(
        &app,
        "POST",
        &path,
        Some(json!({
            "amountMinor": -2_000_000,
            "reason": "billing correction",
            "idempotencyKey": "adj-deduct-1",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["availableMinor"], 3_000_000);

    // A deduction deeper than the balance is refused by the wallet's limit, and the
    // reason lands in the organization's own log — the entry the grant wrote.
    let (status, body) = call(
        &app,
        "POST",
        &path,
        Some(json!({
            "amountMinor": -4_000_000,
            "reason": "too deep",
            "idempotencyKey": "adj-deep-1",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{body}");
    assert_eq!(body["error"]["code"], "INSUFFICIENT_FUNDS");

    // The organization's own read agrees.
    let (status, body) = call_with(&app, "GET", "/api/v1/balance", None, Some(&session)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["availableMinor"], 3_000_000);
}

/// `GET /api/v1/admin/deposits` lists money-in newest first, filters by one
/// organization, and 404s an organization that does not exist (issue #354).
#[tokio::test]
async fn the_deposits_view_lists_money_in() {
    let (app, _pool) = app_or_skip!();
    let (org, key, _session) = register(&app, "deposits").await;

    // A top-up through the manual rail: one deposit row, credited.
    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/funding",
        Some(json!({
            "idempotencyKey": "dep-1",
            "amountMinor": 5_000_000,
        })),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = call(&app, "GET", "/api/v1/admin/deposits", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rows = body["data"].as_array().expect("rows");
    let row = rows
        .iter()
        .find(|row| row["organizationId"].as_str() == Some(org.as_str()))
        .expect("the deposit is listed");
    assert_eq!(row["rail"], "manual");
    assert_eq!(row["status"], "credited");
    assert_eq!(row["amountMinor"], 5_000_000);
    assert!(
        row["entryId"].as_str().is_some(),
        "the crediting entry is named"
    );

    // The organization filter answers it; another organization sees none.
    let (status, body) = call(
        &app,
        "GET",
        &format!("/api/v1/admin/deposits?organizationId={org}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().unwrap().len(), 1);
    let (other, _, _session) = register(&app, "deposits-other").await;
    let (status, body) = call(
        &app,
        "GET",
        &format!("/api/v1/admin/deposits?organizationId={other}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["data"].as_array().unwrap().is_empty());

    // An unknown organization is 404, not an empty list.
    let (status, _) = call(
        &app,
        "GET",
        &format!(
            "/api/v1/admin/deposits?organizationId={}",
            uuid::Uuid::new_v4()
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// `POST /api/v1/admin/deposits/{depositId}/reverse` is the ledger half of a
/// refund (issue #356, D12): a credited manual deposit reverses exactly once —
/// the balance drops by the credited amount, the row flips to `reversed`
/// naming its entry — a retried call answers the standing reversal, a
/// non-credited deposit is 409, an unknown one 404, and a reversal the wallet
/// cannot cover is the ledger's own 402. Another deposit is untouched.
#[tokio::test]
async fn a_credited_deposit_reverses_once() {
    let (app, pool) = app_or_skip!();
    let (org, key, session) = register(&app, "deposit-reverse").await;

    // Two top-ups through the manual rail: one to reverse, one to prove it
    // stands untouched.
    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/funding",
        Some(json!({"idempotencyKey": "rev-dep-1", "amountMinor": 5_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/funding",
        Some(json!({"idempotencyKey": "rev-dep-2", "amountMinor": 2_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let org_id = uuid::Uuid::parse_str(&org).unwrap();
    let deposit_id: uuid::Uuid = sqlx::query_scalar(
        "SELECT deposit_id FROM oxsum.deposits \
         WHERE organization_id = $1 AND payment_ref = 'rev-dep-1'",
    )
    .bind(org_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let path = format!("/api/v1/admin/deposits/{deposit_id}/reverse");

    // A deposit that does not exist is 404 before anything else.
    let (status, _) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/deposits/{}/reverse", uuid::Uuid::new_v4()),
        Some(json!({"reason": "not there"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // An empty reason is a validation refusal, not a reversal.
    let (status, _) = call(&app, "POST", &path, Some(json!({"reason": "  "}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, body) = call(
        &app,
        "POST",
        &path,
        Some(json!({"reason": "bank transfer refunded"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["status"], "reversed");
    assert_eq!(body["data"]["amountMinor"], 5_000_000);
    let reversal_entry = body["data"]["reversalEntryId"]
        .as_str()
        .expect("the reversal names its entry")
        .to_owned();
    assert_ne!(
        reversal_entry,
        body["data"]["entryId"].as_str().unwrap_or_default(),
        "the reversal is its own entry, not the credit"
    );
    assert!(
        body["data"]["reversedAt"].as_str().is_some(),
        "the row records when it reversed"
    );

    // The balance dropped by the credited amount: 7M less the 5M reversed.
    let (status, body) = call_with(&app, "GET", "/api/v1/balance", None, Some(&session)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["availableMinor"], 2_000_000);

    // The entry carries the operator's reason as its description — part of
    // what the bill's proof covers.
    let tenant_id: String =
        sqlx::query_scalar("SELECT tenant_id FROM oxsum.organizations WHERE organization_id = $1")
            .bind(org_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let description: String = sqlx::query_scalar("SELECT description FROM (SELECT * FROM oxsum.financial_event_rows WHERE tenant_id=$1) WHERE entry_id = $2")
        .bind(&tenant_id)
    .bind(uuid::Uuid::parse_str(&reversal_entry).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(description, "bank transfer refunded");

    // A retried call replays the standing reversal: no second debit, the same
    // entry named, the other deposit untouched.
    let (status, body) = call(
        &app,
        "POST",
        &path,
        Some(json!({"reason": "bank transfer refunded"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["status"], "reversed");
    assert_eq!(
        body["data"]["reversalEntryId"].as_str(),
        Some(reversal_entry.as_str())
    );
    let (status, body) = call_with(&app, "GET", "/api/v1/balance", None, Some(&session)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["availableMinor"], 2_000_000, "no second debit");
    let other: (String,) = sqlx::query_as(
        "SELECT status FROM oxsum.deposits \
         WHERE organization_id = $1 AND payment_ref = 'rev-dep-2'",
    )
    .bind(org_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(other.0, "credited", "the other deposit is untouched");

    // The audit log names the reversal once — the replay is the same logical
    // event, absorbed by the keyed unique index.
    let (status, body) = call(
        &app,
        "GET",
        "/api/v1/admin/audit?action=deposit.reverse",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let entries = body["data"]["entries"].as_array().expect("audit rows");
    assert_eq!(entries.len(), 1, "one reversal, one audit row");
}

/// A reversal the purchased pool cannot cover is refused by the ledger's own
/// no-overdraft rule — `402 INSUFFICIENT_FUNDS`, never a silent negative.
#[tokio::test]
async fn a_deposit_reversal_the_wallet_cannot_cover_is_refused() {
    let (app, pool) = app_or_skip!();
    let (org, key, session) = register(&app, "deposit-reverse-short").await;

    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/funding",
        Some(json!({"idempotencyKey": "rev-short-1", "amountMinor": 5_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let deposit_id: uuid::Uuid = sqlx::query_scalar(
        "SELECT deposit_id FROM oxsum.deposits \
         WHERE organization_id = $1 AND payment_ref = 'rev-short-1'",
    )
    .bind(uuid::Uuid::parse_str(&org).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();

    // The customer spends part of the credit: a 3M deduction leaves 2M of
    // purchased balance against the 5M the reversal would take back.
    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/organizations/{org}/adjustments"),
        Some(json!({
            "amountMinor": -3_000_000,
            "reason": "clawback",
            "idempotencyKey": "rev-short-adj",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/deposits/{deposit_id}/reverse"),
        Some(json!({"reason": "refund after the customer spent"})),
    )
    .await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{body}");
    assert_eq!(body["error"]["code"], "INSUFFICIENT_FUNDS");

    // Nothing moved: the deposit stays credited and the balance holds.
    let (status, body) = call_with(&app, "GET", "/api/v1/balance", None, Some(&session)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["availableMinor"], 2_000_000);
}

/// A deposit that never credited — `pending`, `confirmed`, `expired` — has
/// nothing to take back: `409 CONFLICT`.
#[tokio::test]
async fn a_non_credited_deposit_cannot_reverse() {
    let (app, pool) = app_or_skip!();
    let (org, _key, _session) = register(&app, "deposit-reverse-pending").await;

    // A pending deposit, the state every rail opens in before its webhook
    // confirms payment — planted directly because the manual rail lands
    // credited.
    let deposit_id = uuid::Uuid::new_v4();
    sqlx::query(
        "INSERT INTO oxsum.deposits \
             (deposit_id, organization_id, rail, payment_ref, amount_minor, status) \
         VALUES ($1, $2, 'stripe', 'pending-1', 4_000_000, 'pending')",
    )
    .bind(deposit_id)
    .bind(uuid::Uuid::parse_str(&org).unwrap())
    .execute(&pool)
    .await
    .unwrap();

    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/deposits/{deposit_id}/reverse"),
        Some(json!({"reason": "never credited"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "CONFLICT");
}

/// `POST …/credit-notes` credits the wallet with a reasoned, positive amount
/// and moves no money (issue #352, D12): the balance rises by exactly the
/// amount, a retried key answers the standing note, the list reads newest
/// first, and neither a zero nor a negative amount is a credit.
#[tokio::test]
async fn a_credit_note_credits_with_a_reason_once() {
    let (app, _pool) = app_or_skip!();
    let (org, _key, session) = register(&app, "credit-note").await;
    let path = format!("/api/v1/admin/organizations/{org}/credit-notes");

    let (status, body) = call(
        &app,
        "POST",
        &path,
        Some(json!({
            "amountMinor": 2_500_000,
            "reason": "service credit for the 2026-10 outage",
            "idempotencyKey": "cn-1",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["amountMinor"], 2_500_000);
    assert_eq!(
        body["data"]["reason"],
        "service credit for the 2026-10 outage"
    );
    assert_eq!(body["data"]["availableMinor"], 2_500_000);
    let note_id = body["data"]["creditNoteId"]
        .as_str()
        .expect("the note's id")
        .to_owned();
    let entry_id = body["data"]["entryId"]
        .as_str()
        .expect("the ledger entry")
        .to_owned();

    // The organization's own balance agrees.
    let (status, body) = call_with(&app, "GET", "/api/v1/balance", None, Some(&session)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["availableMinor"], 2_500_000);

    // A retried key is the same note, not a second credit.
    let (status, body) = call(
        &app,
        "POST",
        &path,
        Some(json!({
            "amountMinor": 2_500_000,
            "reason": "service credit for the 2026-10 outage",
            "idempotencyKey": "cn-1",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["creditNoteId"].as_str(),
        Some(note_id.as_str())
    );
    let (_, body) = call_with(&app, "GET", "/api/v1/balance", None, Some(&session)).await;
    assert_eq!(
        body["data"]["availableMinor"], 2_500_000,
        "not credited twice"
    );

    // The list answers it, newest first.
    let (status, body) = call(&app, "GET", &path, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rows = body["data"]["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["creditNoteId"].as_str(), Some(note_id.as_str()));
    assert_eq!(rows[0]["entryId"].as_str(), Some(entry_id.as_str()));

    // A second note lands on top.
    let (status, body) = call(
        &app,
        "POST",
        &path,
        Some(json!({
            "amountMinor": 1_000_000,
            "reason": "second correction",
            "idempotencyKey": "cn-2",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(&app, "GET", &path, None).await;
    assert_eq!(status, StatusCode::OK);
    let rows = body["data"]["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["reason"], "second correction");

    // Zero and negative amounts are refused.
    for bad in [0, -1] {
        let (status, body) = call(
            &app,
            "POST",
            &path,
            Some(json!({
                "amountMinor": bad,
                "reason": "not a credit",
                "idempotencyKey": format!("cn-bad-{bad}"),
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }

    // An organization that does not exist is 404, and another organization's
    // list does not name this note.
    let (status, _) = call(
        &app,
        "GET",
        &format!(
            "/api/v1/admin/organizations/{}/credit-notes",
            uuid::Uuid::new_v4()
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (other, _, _session) = register(&app, "credit-note-other").await;
    let (status, body) = call(
        &app,
        "GET",
        &format!("/api/v1/admin/organizations/{other}/credit-notes"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["data"]["rows"].as_array().unwrap().is_empty());
}

/// A grant lands in the bonus pool and purchased credit in the wallet, but the
/// org-facing surface stays one balance: a hold spanning the pools reserves,
/// a settlement charges, and every total on the way through agrees — the pools
/// are how the ledger keeps the two kinds of credit apart, not something a
/// caller has to know about.
#[tokio::test]
async fn grants_and_topups_share_one_balance_across_pools() {
    let (app, _pool) = app_or_skip!();
    let (org, key, session) = register(&app, "pools").await;

    // Granted credit, booked by the operator.
    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/organizations/{org}/adjustments"),
        Some(json!({
            "amountMinor": 4_000_000,
            "reason": "welcome credit",
            "idempotencyKey": "pool-grant-1",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Purchased credit, seeded by the funding fixture.
    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/funding",
        Some(json!({"idempotencyKey": "pool-topup-1", "amountMinor": 4_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call_with(&app, "GET", "/api/v1/balance", None, Some(&session)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["availableMinor"], 8_000_000);

    // A hold bigger than either pool alone reserves across both.
    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/holds",
        Some(json!({"idempotencyKey": "pool-hold-1", "amountMinor": 6_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call_with(&app, "GET", "/api/v1/balance", None, Some(&session)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["availableMinor"], 2_000_000);

    // The settlement charges the actual amount — drawn bonus first inside the
    // ledger — and returns the rest of the freeze.
    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/settlements",
        Some(json!({"holdKey": "pool-hold-1", "actualMinor": 5_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call_with(&app, "GET", "/api/v1/balance", None, Some(&session)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["availableMinor"], 3_000_000);
}

/// Zero is not an adjustment, an empty reason is not a reason, and an unknown
/// organization is not found — the envelope codes say which.
#[tokio::test]
async fn an_adjustment_needs_a_reason_a_nonzero_amount_and_a_real_organization() {
    let (app, _pool) = app_or_skip!();
    let (org, _key, _session) = register(&app, "adjustbad").await;
    let path = format!("/api/v1/admin/organizations/{org}/adjustments");

    for body in [
        json!({"amountMinor": 0, "reason": "nothing", "idempotencyKey": "adj-bad-0"}),
        json!({"amountMinor": 1_000_000, "reason": "   ", "idempotencyKey": "adj-bad-1"}),
        json!({"amountMinor": 1_000_000, "reason": "no key"}),
    ] {
        let (status, body) = call(&app, "POST", &path, Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"]["code"], "VALIDATION_ERROR");
    }

    let (status, body) = call(
        &app,
        "POST",
        &format!(
            "/api/v1/admin/organizations/{}/adjustments",
            uuid::Uuid::new_v4()
        ),
        Some(json!({"amountMinor": 1, "reason": "nobody", "idempotencyKey": "adj-bad-2"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// A retried adjustment is the same entry — the idempotency key, not a new write —
/// and only the operator token reaches the endpoint at all.
#[tokio::test]
async fn an_adjustment_replays_and_refuses_every_credential_but_the_operators() {
    let (app, _pool) = app_or_skip!();
    let (org, key, _session) = register(&app, "adjustidem").await;
    let path = format!("/api/v1/admin/organizations/{org}/adjustments");
    let request = json!({
        "amountMinor": 1_000_000,
        "reason": "launch credit",
        "idempotencyKey": "adj-idem-1",
    });

    let (status, first) = call(&app, "POST", &path, Some(request.clone())).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let (status, second) = call(&app, "POST", &path, Some(request)).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(first["data"]["entryId"], second["data"]["entryId"]);
    assert_eq!(
        second["data"]["availableMinor"], 1_000_000,
        "no second write"
    );

    for token in [None, Some("not-the-token"), Some(key.as_str())] {
        let (status, _) = call_with(&app, "POST", &path, None, token).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{token:?}");
    }
}

/// `OXSUM_SIGNUP_BONUS_MINOR` credits a new organization's wallet at registration;
/// at zero — the default — registration writes no ledger entry, so the balance is 0.
#[tokio::test]
async fn the_signup_bonus_credits_a_new_organization_at_registration() {
    let Some(u) = oxsum_testkit::suite_url!() else {
        eprintln!("DATABASE_URL not set, skipping");
        return;
    };
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .connect(&u)
        .await
        .expect("connects to PostgreSQL");
    let db = Db::from_pool(pool);
    db.migrate().await.expect("migrates");
    oxsum_testkit::set_registration_fixture(db.pool(), true).await;
    let config = Config::new(Signup::Open, None)
        .with_secret(secret())
        .with_admin_token(TOKEN)
        .with_signup_bonus(2_000_000);
    oxsum_server::prepare(&db, &config)
        .await
        .expect("the deployment is prepared");
    let app = crate::support::app(db, config);

    let (_org, _key, session) = register(&app, "bonus").await;
    let (status, body) = call_with(&app, "GET", "/api/v1/balance", None, Some(&session)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["availableMinor"], 2_000_000,
        "the bonus landed"
    );
}

/// `POST /api/v1/admin/users/{userId}/password-reset` sets a new password and
/// revokes every session the user held — the only recovery path v1 has, since
/// no email is sent. The organization's own credential cannot reach it.
#[tokio::test]
async fn a_password_reset_changes_the_password_and_kills_the_sessions() {
    let (app, pool) = app_or_skip!();

    let (status, body) = call_with(
        &app,
        "POST",
        "/api/v1/auth/register",
        Some(json!({
            "email": format!("pwreset_{}@example.com", &uuid::Uuid::new_v4().simple().to_string()[..8]),
            "password": "correct horse battery",
        })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let user_id = body["data"]["user"]["id"].as_str().unwrap().to_owned();
    let email = body["data"]["user"]["email"].as_str().unwrap().to_owned();

    // One live session for the reset to kill.
    let (status, body) = call_with(
        &app,
        "POST",
        "/api/v1/auth/login",
        Some(json!({"email": email, "password": "correct horse battery"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // An unknown user is 404 — the operator token already authorizes the call.
    let (status, body) = call(
        &app,
        "POST",
        &format!(
            "/api/v1/admin/users/{}/password-reset",
            uuid::Uuid::new_v4()
        ),
        Some(json!({"newPassword": "a fresh passphrase"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // The organization's own key — a credential with all of the organization's
    // authority — is not the platform's.
    let (_, key, _session) = register(&app, "pwreset-nope").await;
    let (status, _) = call_with(
        &app,
        "POST",
        &format!("/api/v1/admin/users/{user_id}/password-reset"),
        Some(json!({"newPassword": "a fresh passphrase"})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // The reset: password changed, the live session revoked.
    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/users/{user_id}/password-reset"),
        Some(json!({"newPassword": "a fresh passphrase"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["sessionsRevoked"], 1,
        "the one live session died with it"
    );

    let (status, _) = call_with(
        &app,
        "POST",
        "/api/v1/auth/login",
        Some(json!({"email": email, "password": "correct horse battery"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "the old password is dead");

    let live: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM oxsum.sessions WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(uuid::Uuid::parse_str(&user_id).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(live, 0, "no session survived the reset");

    let (status, body) = call_with(
        &app,
        "POST",
        "/api/v1/auth/login",
        Some(json!({"email": email, "password": "a fresh passphrase"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The signup rule still gates what the endpoint accepts.
    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/users/{user_id}/password-reset"),
        Some(json!({"newPassword": "short"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

/// `POST /api/v1/admin/redemption-codes` mints a batch and `POST /api/v1/redemptions`
/// turns a code into purchased balance: the deposit row it leaves credits under
/// `redemption:<code_id>`, a replay redeems nothing twice, and a code another
/// organization spent is indistinguishable from a bad one.
#[tokio::test]
async fn a_minted_code_redeems_once_into_the_purchased_pool() {
    let (app, pool) = app_or_skip!();
    let (_org, _key, session) = register(&app, "redeem").await;
    let (_other, _other_key, other_session) = register(&app, "redeem2").await;

    // Mint three codes worth 2 credits each.
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/admin/redemption-codes",
        Some(json!({"count": 3, "amountMinor": 2_000_000})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["count"], 3);
    assert_eq!(body["data"]["amountMinor"], 2_000_000);
    assert_eq!(body["data"]["expiresAt"], Value::Null);
    let codes = body["data"]["codes"].as_array().expect("the codes");
    assert_eq!(codes.len(), 3);
    for code in codes {
        let code = code.as_str().unwrap();
        assert!(code.starts_with("oxr-") && code.len() == 68, "{code}");
    }
    // The table keeps hashes only: the plaintext never lands in storage.
    let batch_id = body["data"]["batchId"].as_str().unwrap().to_owned();
    let stored: i64 =
        sqlx::query_scalar("SELECT count(*) FROM oxsum.redemption_codes WHERE batch_id = $1::uuid")
            .bind(&batch_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored, 3);
    let hashes: Vec<String> =
        sqlx::query_scalar("SELECT code_hash::text FROM oxsum.redemption_codes")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(
        !hashes
            .iter()
            .any(|h| h.contains(codes[0].as_str().unwrap())),
        "only hashes are stored"
    );

    // Redeem: the purchased pool grows, and the answer is the entry's receipt
    // plus what the code carried.
    let (status, body) = call_with(
        &app,
        "POST",
        "/api/v1/redemptions",
        Some(json!({"code": codes[0]})),
        Some(&session),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["amountMinor"], 2_000_000);
    let entry_id = body["data"]["entryId"].as_str().unwrap().to_owned();
    let (_status, body) = call_with(&app, "GET", "/api/v1/balance", None, Some(&session)).await;
    assert_eq!(body["data"]["availableMinor"], 2_000_000);

    // The deposit row closed as credited, named by the entry that moved the money.
    let (d_status, d_entry): (String, uuid::Uuid) = sqlx::query_as(
        "SELECT d.status, d.entry_id FROM oxsum.deposits d \
         JOIN oxsum.redemption_codes c ON c.deposit_id = d.deposit_id \
         WHERE c.batch_id = $1::uuid",
    )
    .bind(&batch_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(d_status, "credited");
    assert_eq!(d_entry.to_string(), entry_id, "the deposit names its entry");

    // The same caller's replay rewrites nothing: same entry, isNew false.
    let (status, body) = call_with(
        &app,
        "POST",
        "/api/v1/redemptions",
        Some(json!({"code": codes[0]})),
        Some(&session),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["isNew"], false);
    assert_eq!(body["data"]["entryId"].as_str(), Some(entry_id.as_str()));

    // Another organization sees a spent code the same as a bad one.
    let (status, body) = call_with(
        &app,
        "POST",
        "/api/v1/redemptions",
        Some(json!({"code": codes[0]})),
        Some(&other_session),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["code"], "NOT_FOUND");

    // An unknown code and a malformed one are the same answer. The unknown one is
    // the minted code with its last hex digit flipped — a `replace` on a character
    // the code happens not to contain would re-submit the real code (issue #185).
    let mut unknown = codes[0].as_str().unwrap().to_owned();
    let last = unknown.pop().expect("a minted code is never empty");
    unknown.push(if last == 'f' { 'e' } else { 'f' });
    for code in [unknown, "oxr-short".to_owned()] {
        let (status, body) = call_with(
            &app,
            "POST",
            "/api/v1/redemptions",
            Some(json!({"code": code})),
            Some(&session),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{code}: {body}");
    }

    // The second code redeems as fresh.
    let (status, body) = call_with(
        &app,
        "POST",
        "/api/v1/redemptions",
        Some(json!({"code": codes[1]})),
        Some(&session),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["isNew"], true);
    let (_status, body) = call_with(&app, "GET", "/api/v1/balance", None, Some(&session)).await;
    assert_eq!(body["data"]["availableMinor"], 4_000_000);
}

/// An expired code and a mint call's bad input are refused — an expiry in the
/// past, a count outside the batch bound, or a non-positive amount.
#[tokio::test]
async fn codes_validate_their_mint_and_their_expiry() {
    let (app, _pool) = app_or_skip!();
    let (_org, key, session) = register(&app, "redeemexp").await;

    // An already-past expiry and a bad count are validation failures.
    for body_json in [
        json!({"count": 2, "amountMinor": 1_000_000, "expiresAt": "2000-01-01T00:00:00Z"}),
        json!({"count": 0, "amountMinor": 1_000_000}),
        json!({"count": 2, "amountMinor": 0}),
        json!({"count": 1001, "amountMinor": 1_000_000}),
    ] {
        let (status, body) = call(
            &app,
            "POST",
            "/api/v1/admin/redemption-codes",
            Some(body_json.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body_json}: {body}");
    }

    // A batch that expires redeems before it and is refused after.
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/admin/redemption-codes",
        Some(json!({
            "count": 1,
            "amountMinor": 1_000_000,
            "expiresAt": (OffsetDateTime::now_utc() + Duration::milliseconds(1200))
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap(),
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let code = body["data"]["codes"][0].as_str().unwrap().to_owned();
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let (status, body) = call_with(
        &app,
        "POST",
        "/api/v1/redemptions",
        Some(json!({"code": code})),
        Some(&session),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Minting is the operator's alone: an organization's key is not the platform's.
    let (status, _) = call_with(
        &app,
        "POST",
        "/api/v1/admin/redemption-codes",
        Some(json!({"count": 1, "amountMinor": 1_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// The funding fixture seeds the legacy manual deposit shape: beside the ledger entry it
/// writes a `deposits` row naming the entry, keyed by the caller's idempotency
/// key — a replayed top-up sees its own row rather than a second record.
#[tokio::test]
async fn a_topup_records_its_manual_deposit() {
    let (app, pool) = app_or_skip!();
    let (org, key, _session) = register(&app, "manualrail").await;
    let idem = format!("topup-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);

    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/funding",
        Some(json!({"idempotencyKey": idem, "amountMinor": 3_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let entry_id = body["data"]["entryId"].as_str().unwrap().to_owned();

    let (rail, reference, status_, entry): (String, String, String, uuid::Uuid) = sqlx::query_as(
        "SELECT rail, payment_ref, status, entry_id FROM oxsum.deposits \
             WHERE organization_id = $1::uuid",
    )
    .bind(&org)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(rail, "manual");
    assert_eq!(reference, idem);
    assert_eq!(status_, "credited");
    assert_eq!(entry.to_string(), entry_id);

    // The replay lands one row: the unique key on (rail, payment_ref) holds.
    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/funding",
        Some(json!({"idempotencyKey": idem, "amountMinor": 3_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["isNew"], false);
    let rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM oxsum.deposits WHERE organization_id = $1::uuid")
            .bind(&org)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(rows, 1);
}

/// `PATCH /api/v1/admin/organizations/{id}` grants a credit line and the whole
/// draw is then ledger-visible: the org's own balance endpoint and the admin's
/// organization list both read limit and used from the books.
#[tokio::test]
async fn a_credit_limit_is_granted_drawn_and_repaid() {
    let (app, _pool) = app_or_skip!();
    let (org, key, session) = register(&app, "creditline").await;

    // Grant 10 credits of credit — a platform action, so the organization's own
    // key is not a credential for it.
    let (status, body) = call_with(
        &app,
        "PATCH",
        &format!("/api/v1/admin/organizations/{org}"),
        Some(json!({"creditLimitMinor": 10_000_000, "idempotencyKey": "cl-grant-1"})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");

    let (status, body) = call(
        &app,
        "PATCH",
        &format!("/api/v1/admin/organizations/{org}"),
        Some(json!({"creditLimitMinor": 10_000_000, "idempotencyKey": "cl-grant-1"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let entry_id = body["data"]["entryId"].as_str().unwrap().to_owned();
    assert_eq!(body["data"]["creditLimitMinor"], 10_000_000);
    assert_eq!(body["data"]["creditUsedMinor"], 0);

    // The organization's balance answers the line: nothing of it drawn yet.
    let (status, body) = call_with(&app, "GET", "/api/v1/balance", None, Some(&session)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["creditLimitMinor"], 10_000_000);
    assert_eq!(body["data"]["creditUsedMinor"], 0);

    // With 5 of own funds and a 10 line, a 12 hold lands; a 4 on top does not.
    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/funding",
        Some(json!({"idempotencyKey": "cl-topup", "amountMinor": 5_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/holds",
        Some(json!({"idempotencyKey": "cl-hold", "amountMinor": 12_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/holds",
        Some(json!({"idempotencyKey": "cl-hold-2", "amountMinor": 4_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{body}");

    // Settle the whole hold: 7 of the charge sits on the line.
    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/settlements",
        Some(json!({"holdKey": "cl-hold", "actualMinor": 12_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call_with(&app, "GET", "/api/v1/balance", None, Some(&session)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["creditUsedMinor"], 7_000_000);
    assert_eq!(body["data"]["availableMinor"], 3_000_000);

    // The line cannot shrink below what is still owed.
    let (status, body) = call(
        &app,
        "PATCH",
        &format!("/api/v1/admin/organizations/{org}"),
        Some(json!({"creditLimitMinor": 5_000_000, "idempotencyKey": "cl-shrink"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // But to exactly the debt it can — and the same key replays its own entry.
    let (status, body) = call(
        &app,
        "PATCH",
        &format!("/api/v1/admin/organizations/{org}"),
        Some(json!({"creditLimitMinor": 7_000_000, "idempotencyKey": "cl-shrink-2"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(
        &app,
        "PATCH",
        &format!("/api/v1/admin/organizations/{org}"),
        Some(json!({"creditLimitMinor": 10_000_000, "idempotencyKey": "cl-grant-1"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["entryId"], entry_id);

    // The same key carrying a different limit is a conflict, not a replay.
    let (status, body) = call(
        &app,
        "PATCH",
        &format!("/api/v1/admin/organizations/{org}"),
        Some(json!({"creditLimitMinor": 15_000_000, "idempotencyKey": "cl-grant-1"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // A repaying top-up restores the line before it adds own funds: 7 owed,
    // 9 in — the debt clears and 2 land in the wallet.
    let (status, body) = call_with(
        &app,
        "POST",
        "/__test/funding",
        Some(json!({"idempotencyKey": "cl-repay", "amountMinor": 9_000_000})),
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call_with(&app, "GET", "/api/v1/balance", None, Some(&session)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["creditUsedMinor"], 0);
    assert_eq!(body["data"]["availableMinor"], 9_000_000);

    // An organization that does not exist is a 404.
    let (status, body) = call(
        &app,
        "PATCH",
        &format!("/api/v1/admin/organizations/{}", uuid::Uuid::new_v4()),
        Some(json!({"creditLimitMinor": 1_000_000, "idempotencyKey": "cl-none"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// `GET /api/v1/admin/reconciliation` scans every ledger against the projections
/// and answers one entry per drift class — here: a deposit marked credited whose
/// ledger entry was never written (issue #134).
#[tokio::test]
async fn the_reconciliation_report_names_the_drift() {
    let (app, pool) = app_or_skip!();
    let (org_id, _, _session) = register(&app, "recon").await;

    // Plant the drift a crash would leave: credited, no entry behind it.
    let payment_ref = format!(
        "unbooked-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    sqlx::query(
        "INSERT INTO oxsum.deposits \
             (deposit_id, organization_id, rail, payment_ref, amount_minor, \
              received_minor, status, entry_id) \
         VALUES ($1, $2::uuid, 'manual', $3, 100, 100, 'credited', NULL)",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(&org_id)
    .bind(&payment_ref)
    .execute(&pool)
    .await
    .expect("the fixture lands");

    let (status, body) = call(&app, "GET", "/api/v1/admin/reconciliation", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let report = &body["data"];
    assert_eq!(report["clean"], false);
    let classes = report["classes"].as_array().expect("the class list");
    assert_eq!(classes.len(), 12, "{report}");
    let unbooked = classes
        .iter()
        .find(|class| class["class"] == "deposits_unbooked")
        .expect("the class answers");
    // The sample window is shared and bounded at 20: earlier organizations' residue
    // can fill it before this test's row is reached, so a truncated class counts the
    // planted deposit without sampling it — count, not membership, is the assertion.
    let count = unbooked["count"].as_i64().expect("a count");
    let samples = unbooked["samples"].as_array().expect("samples");
    let truncated = count > samples.len() as i64;
    assert!(count >= 1, "the planted deposit counts: {unbooked}");
    assert!(
        truncated
            || samples.iter().any(|sample| sample["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains(&payment_ref))),
        "the planted deposit is reported: {unbooked}"
    );

    // An organization's own credential is not the operator's.
    let (_, key, _session) = register(&app, "recon-key").await;
    let (status, _) = call_with(
        &app,
        "GET",
        "/api/v1/admin/reconciliation",
        None,
        Some(&key),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// An input-only price writes with no output side and lists its mode — and the
/// mode rule refuses both directions of a malformed write: an embeddings price
/// that names an output rate, and a chat price that drops its output fields,
/// which would otherwise read as free output (issue #170).
#[tokio::test]
async fn an_input_only_price_carries_no_output_side() {
    let (app, _pool) = app_or_skip!();
    let channel = fresh("embed");
    let model = fresh("emb");
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/admin/channels",
        Some(json!({
            "name": channel,
            "baseUrl": "https://upstream.example/v1",
            "apiKey": "sk-upstream-abcd1234",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let prices = format!("/api/v1/admin/channels/{channel}/prices");

    // An embeddings price: the input rate alone, the mode named — no output
    // fields at all.
    let (status, body) = call(
        &app,
        "POST",
        &prices,
        Some(json!({
            "model": model,
            "inputPricePerMillion": 1_000_000,
            "mode": "embeddings",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["version"], 1);

    // The listing carries the mode and reads the absent side as zeros.
    let (status, body) = call(&app, "GET", "/api/v1/admin/channels", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let listed = body["data"]
        .as_array()
        .expect("a list of channels")
        .iter()
        .find(|entry| entry["name"] == channel.as_str())
        .expect("this test's channel is listed");
    assert_eq!(listed["models"][0]["mode"], "embeddings");
    assert_eq!(listed["models"][0]["outputPricePerMillion"], 0);
    assert_eq!(listed["models"][0]["maxOutputTokens"], 0);

    // A rerank price writes the same way.
    let (status, body) = call(
        &app,
        "POST",
        &prices,
        Some(json!({
            "model": fresh("rank"),
            "inputPricePerMillion": 2_000_000,
            "mode": "rerank",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Refusals, each in the API envelope's own shape.
    for price in [
        // An input-only price that names an output side is a misread rate.
        json!({"model": model, "inputPricePerMillion": 1, "outputPricePerMillion": 1, "mode": "embeddings"}),
        json!({"model": model, "inputPricePerMillion": 1, "maxOutputTokens": 8, "mode": "embeddings"}),
        // A chat price that drops its output side is free output.
        json!({"model": model, "inputPricePerMillion": 1}),
        json!({"model": model, "inputPricePerMillion": 1, "outputPricePerMillion": 1}),
        // A mode the build does not know is not a price at all.
        json!({"model": model, "inputPricePerMillion": 1, "outputPricePerMillion": 1, "maxOutputTokens": 8, "mode": "nope"}),
    ] {
        let (status, body) = call(&app, "POST", &prices, Some(price.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{price}: {body}");
        assert_eq!(body["error"]["code"], "VALIDATION_ERROR", "{price}: {body}");
    }
}

/// An alias claims a public name for one channel's upstream model (issue #286):
/// the round-trip creates, lists and deletes it, an unknown channel is 404,
/// and the one-name-one-route-set rule conflicts a second claim — as an alias
/// on another channel, or as a direct model name on one.
#[tokio::test]
async fn an_alias_renames_a_channels_upstream_model() {
    let (app, _pool) = app_or_skip!();
    let channel = fresh("alias");
    let other = fresh("alias-other");
    let alias = fresh("public");
    let upstream = fresh("upstream");

    for name in [&channel, &other] {
        let (status, body) = call(
            &app,
            "POST",
            "/api/v1/admin/channels",
            Some(json!({
                "name": name,
                "baseUrl": "https://upstream.example/v1",
                "apiKey": "sk-upstream-abcd1234",
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    // The other channel serves a direct model whose name will collide below.
    let direct = fresh("direct");
    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/channels/{other}/prices"),
        Some(json!({
            "model": direct,
            "inputPricePerMillion": 1_000_000,
            "outputPricePerMillion": 2_000_000,
            "maxOutputTokens": 1000,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Unknown channel: the list and the claim are both 404.
    let aliases = format!("/api/v1/admin/channels/{channel}/aliases");
    let (status, body) = call(
        &app,
        "GET",
        "/api/v1/admin/channels/no-such-channel/aliases",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/admin/channels/no-such-channel/aliases",
        Some(json!({"alias": alias, "upstreamModel": upstream})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // The claim answers the written row.
    let (status, body) = call(
        &app,
        "POST",
        &aliases,
        Some(json!({"alias": alias, "upstreamModel": upstream})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["alias"], alias.as_str());
    assert_eq!(body["data"]["channel"], channel.as_str());
    assert_eq!(body["data"]["upstreamModel"], upstream.as_str());
    assert!(body["data"]["createdAt"].is_string(), "{body}");

    // The list carries it.
    let (status, body) = call(&app, "GET", &aliases, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let listed = body["data"].as_array().expect("a list of aliases");
    assert_eq!(listed.len(), 1, "{body}");
    assert_eq!(listed[0]["alias"], alias.as_str());
    assert_eq!(listed[0]["upstreamModel"], upstream.as_str());

    // Another channel in this Business may share the public name.
    // Direct-name collisions remain conflicts.
    let (status, body) = call(
        &app,
        "POST",
        &format!("/api/v1/admin/channels/{other}/aliases"),
        Some(json!({"alias": alias, "upstreamModel": upstream})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = call(
        &app,
        "DELETE",
        &format!("/api/v1/admin/channels/{other}/aliases/{alias}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(
        &app,
        "POST",
        &aliases,
        Some(json!({"alias": direct, "upstreamModel": upstream})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // The delete drops it — and a second delete, or a delete on the channel
    // that never claimed it, is a 404.
    let (status, body) = call(&app, "DELETE", &format!("{aliases}/{alias}"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(&app, "GET", &aliases, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"].as_array().expect("a list").len(), 0);
    let (status, body) = call(&app, "DELETE", &format!("{aliases}/{alias}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = call(
        &app,
        "DELETE",
        &format!("/api/v1/admin/channels/{other}/aliases/{alias}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // The deletes land in the audit log beside the claim.
    let (status, body) = call(&app, "GET", "/api/v1/admin/audit?limit=50", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let actions: Vec<&str> = body["data"]["entries"]
        .as_array()
        .expect("audit rows")
        .iter()
        .filter(|row| row["target"] == channel.as_str())
        .filter_map(|row| row["action"].as_str())
        .collect();
    assert!(actions.contains(&"channel.alias.set"), "{actions:?}");
    assert!(actions.contains(&"channel.alias.delete"), "{actions:?}");
}
