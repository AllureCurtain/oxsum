//! PR-4 end-to-end tests: Creem (MoR), Dodo Payments (MoR + Standard Webhooks),
//! EPay (`mapi` / `submit` + anti-spoof `act=order` lookup + GET/POST),
//! `minOrderMinor` enforcement, and Stripe `railOptions.paymentMethodMode` + order refund reversal.
#[path = "../../../core/tests/support/integration.rs"]
mod setup;

use axum::Router;
use axum::body::Body;
use axum::extract::Query;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::{get, post};
use base64::Engine;
use hmac::{KeyInit, Mac, SimpleHmac};
use http_body_util::BodyExt;
use oxsum_core::{CollectionCurrency, Db, NewUser, Retention, SecretKey, kinds};
use oxsum_server::jobs::{JobContext, run_due};
use oxsum_server::{Config, Metrics, Signup};
use serde_json::{Value, json};
use sha2::Sha256;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tower::ServiceExt;
use uuid::Uuid;

struct World {
    app: Router,
    db: Db,
    owner: String,
    customer_cookie: String,
}

async fn setup_world(slug: &str) -> Option<World> {
    let url = oxsum_testkit::suite_db_url(slug)?;
    let db = Db::connect(&url, 12).await.unwrap();
    db.migrate().await.unwrap();
    let owner = setup::owner(&db).await;
    db.bootstrap_collection_terms(&CollectionCurrency {
        code: "USD".into(),
        rate_per_credit: "1".into(),
    })
    .await
    .unwrap();
    let email = format!("{}@example.com", Uuid::new_v4());
    db.register(NewUser {
        email: email.clone(),
        password: "customer fixture password".into(),
        organization_name: None,
    })
    .await
    .unwrap();
    let customer_cookie = db
        .login(&email, "customer fixture password")
        .await
        .unwrap()
        .into_session()
        .token;
    let app = oxsum_server::app(
        db.clone(),
        Config::new(Signup::Invite, None)
            .with_secret(SecretKey::from_bytes([61; 32]))
            .with_public_url("https://shop.example.com"),
    );
    Some(World {
        app,
        db,
        owner,
        customer_cookie,
    })
}

async fn run_reconcile(db: &Db) {
    sqlx::query(
        "INSERT INTO oxsum.jobs (kind, run_at) VALUES ($1, now() - interval '1 second') \
         ON CONFLICT DO NOTHING",
    )
    .bind(kinds::RECONCILE)
    .execute(db.pool())
    .await
    .unwrap();
    let ctx = JobContext {
        hold_timeout: Duration::from_secs(60),
        metrics: Metrics::new(),
        webhook: None,
        retention: Retention::default(),
        upstream_price_sync: false,
        witness: None,
        bill_provider: None,
        solana: None,
        evm: None,
    };
    run_due(db, &ctx).await;
}

async fn call_json(
    app: &Router,
    method: &str,
    path: &str,
    body: Value,
    cookie: Option<&str>,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(cookie) = cookie {
        req = req.header("cookie", format!("oxsum_session={cookie}"));
    }
    let payload = if body.is_null() {
        Body::empty()
    } else {
        Body::from(body.to_string())
    };
    let resp = app
        .clone()
        .oneshot(req.body(payload).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn setup_merchant_and_route(world: &World, rail: &str, config: Value) -> (String, String) {
    let create = json!({
        "idempotencyKey": Uuid::new_v4().to_string(),
        "reason": format!("create {rail} merchant"),
        "name": format!("{rail}-primary-{}", Uuid::new_v4().simple()),
        "rail": rail,
        "mode": "test",
        "accountId": format!("acct_{rail}"),
        "config": config,
    });
    let (status, created) = call_json(
        &world.app,
        "POST",
        "/api/v1/business/merchants",
        create,
        Some(&world.owner),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let merchant_id = created["data"]["merchantId"].as_str().unwrap().to_owned();
    let version_id = created["data"]["versionId"].as_str().unwrap().to_owned();

    let (status, enabled) = call_json(
        &world.app,
        "POST",
        &format!("/api/v1/business/merchants/{merchant_id}/status"),
        json!({"idempotencyKey": Uuid::new_v4().to_string(), "reason": "enable", "enabled": true}),
        Some(&world.owner),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{enabled}");

    let (status, route) = call_json(
        &world.app,
        "POST",
        "/api/v1/business/checkout-routes",
        json!({
            "idempotencyKey": Uuid::new_v4().to_string(),
            "reason": "select route",
            "rail": rail,
            "expectedRevision": 0,
            "merchantId": merchant_id,
        }),
        Some(&world.owner),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{route}");

    (merchant_id, version_id)
}

async fn customer_available(world: &World) -> i64 {
    let (status, body) = call_json(
        &world.app,
        "GET",
        "/api/v1/balance",
        Value::Null,
        Some(&world.customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"]["availableMinor"].as_i64().unwrap()
}

async fn spawn_stub(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (format!("http://{addr}"), task)
}

fn internal_policy() -> Value {
    json!({"network": "internal", "allowedIps": ["127.0.0.1"]})
}

fn hex_hmac_sha256(secret: &str, body: &[u8]) -> String {
    let mut mac = <SimpleHmac<Sha256> as KeyInit>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body);
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn stripe_signature(secret: &str, body: &[u8]) -> String {
    let ts = time::OffsetDateTime::now_utc().unix_timestamp();
    let signed = format!("{ts}.{}", std::str::from_utf8(body).unwrap());
    let sig = hex_hmac_sha256(secret, signed.as_bytes());
    format!("t={ts},v1={sig}")
}

fn dodo_standard_headers(secret_whsec: &str, msg_id: &str, ts: i64, body: &[u8]) -> HeaderMap {
    let raw = secret_whsec.strip_prefix("whsec_").unwrap_or(secret_whsec);
    let key = base64::engine::general_purpose::STANDARD
        .decode(raw)
        .unwrap();
    let mut mac = <SimpleHmac<Sha256> as KeyInit>::new_from_slice(&key).unwrap();
    mac.update(format!("{msg_id}.{ts}.").as_bytes());
    mac.update(body);
    let sig = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
    let mut headers = HeaderMap::new();
    headers.insert("webhook-id", msg_id.parse().unwrap());
    headers.insert("webhook-timestamp", ts.to_string().parse().unwrap());
    headers.insert("webhook-signature", format!("v1,{sig}").parse().unwrap());
    headers
}

#[tokio::test]
async fn creem_mor_checkout_and_signed_webhook_credits_once() {
    let Some(world) = setup_world("fiat_rails_creem").await else {
        return;
    };
    let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured = Arc::clone(&requests);
    let stub = Router::new().route(
        "/v1/checkouts",
        post(
            move |headers: HeaderMap, axum::Json(body): axum::Json<Value>| {
                let captured = Arc::clone(&captured);
                async move {
                    assert_eq!(headers.get("x-api-key").unwrap(), "creem_test_key_1234");
                    captured.lock().unwrap().push(body.clone());
                    axum::Json(json!({
                        "id": "ch_creem_1",
                        "checkout_url": "https://creem.io/pay/ch_creem_1"
                    }))
                }
            },
        ),
    );
    let (base, stub_task) = spawn_stub(stub).await;

    let webhook_secret = "creem_whsec_test_1234";
    let config = json!({
        "apiUrl": base,
        "apiKey": "creem_test_key_1234",
        "webhookSecret": webhook_secret,
        "destinationPolicy": internal_policy(),
        "railOptions": { "defaultProductId": "prod_creem_pack" }
    });
    let (merchant_id, version_id) = setup_merchant_and_route(&world, "creem", config).await;

    let (status, order_res) = call_json(
        &world.app,
        "POST",
        "/api/v1/orders",
        json!({
            "idempotencyKey": Uuid::new_v4().to_string(),
            "rail": "creem",
            "purpose": "walletTopup",
            "displayAmountMinor": 500,
            "displayCurrency": "USD"
        }),
        Some(&world.customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{order_res}");
    assert_eq!(
        order_res["data"]["checkoutUrl"].as_str(),
        Some("https://creem.io/pay/ch_creem_1")
    );
    let sent = requests.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["product_id"], json!("prod_creem_pack"));

    let order_id = order_res["data"]["order"]["orderId"].as_str().unwrap();
    let credit_minor = order_res["data"]["order"]["amountMinor"].as_i64().unwrap();
    let (status, customer_org) = call_json(
        &world.app,
        "GET",
        &format!("/api/v1/orders/{order_id}"),
        Value::Null,
        Some(&world.customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{customer_org}");
    let org_id = customer_org["data"]["organizationId"].as_str().unwrap();

    let webhook_path = format!("/api/v1/webhooks/merchants/{merchant_id}/versions/{version_id}");
    let event_body = json!({
        "id": format!("evt_creem_{}", Uuid::new_v4()),
        "eventType": "checkout.completed",
        "object": {
            "id": "ch_creem_1",
            "amount": 500,
            "currency": "USD",
            "metadata": {
                "payment_id": order_id,
                "organization_id": org_id
            }
        }
    })
    .to_string();

    // Bad signature returns 401 and leaves balance at 0.
    let bad_req = Request::builder()
        .method("POST")
        .uri(&webhook_path)
        .header("content-type", "application/json")
        .header("creem-signature", "deadbeef")
        .body(Body::from(event_body.clone()))
        .unwrap();
    assert_eq!(
        world.app.clone().oneshot(bad_req).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(customer_available(&world).await, 0);

    // Valid HMAC credits once; replay is idempotent.
    let sig = hex_hmac_sha256(webhook_secret, event_body.as_bytes());
    for _ in 0..2 {
        let req = Request::builder()
            .method("POST")
            .uri(&webhook_path)
            .header("content-type", "application/json")
            .header("creem-signature", &sig)
            .body(Body::from(event_body.clone()))
            .unwrap();
        assert_eq!(
            world.app.clone().oneshot(req).await.unwrap().status(),
            StatusCode::OK
        );
    }
    run_reconcile(&world.db).await;
    assert_eq!(customer_available(&world).await, credit_minor);

    stub_task.abort();
}

#[tokio::test]
async fn dodo_standard_webhooks_freshness_replay_and_credit() {
    let Some(world) = setup_world("fiat_rails_dodo").await else {
        return;
    };
    let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured = Arc::clone(&requests);
    let stub = Router::new().route(
        "/checkouts",
        post(
            move |headers: HeaderMap, axum::Json(body): axum::Json<Value>| {
                let captured = Arc::clone(&captured);
                async move {
                    assert_eq!(
                        headers.get("authorization").unwrap(),
                        "Bearer dodo_test_key_1234"
                    );
                    captured.lock().unwrap().push(body.clone());
                    axum::Json(json!({
                        "session_id": "cks_dodo_1",
                        "checkout_url": "https://checkout.dodopayments.com/session/cks_dodo_1"
                    }))
                }
            },
        ),
    );
    let (base, stub_task) = spawn_stub(stub).await;

    let webhook_secret = format!(
        "whsec_{}",
        base64::engine::general_purpose::STANDARD.encode(b"0123456789abcdef0123456789abcdef")
    );
    let config = json!({
        "apiUrl": base,
        "apiKey": "dodo_test_key_1234",
        "webhookSecret": webhook_secret,
        "destinationPolicy": internal_policy(),
        "railOptions": { "defaultProductId": "pdt_dodo_pack" }
    });
    let (merchant_id, version_id) = setup_merchant_and_route(&world, "dodo", config).await;

    let (status, order_res) = call_json(
        &world.app,
        "POST",
        "/api/v1/orders",
        json!({
            "idempotencyKey": Uuid::new_v4().to_string(),
            "rail": "dodo",
            "purpose": "walletTopup",
            "displayAmountMinor": 500,
            "displayCurrency": "USD"
        }),
        Some(&world.customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{order_res}");
    assert_eq!(
        order_res["data"]["checkoutUrl"].as_str(),
        Some("https://checkout.dodopayments.com/session/cks_dodo_1")
    );
    assert_eq!(
        requests.lock().unwrap()[0]["product_cart"][0]["product_id"],
        json!("pdt_dodo_pack")
    );

    let order_id = order_res["data"]["order"]["orderId"].as_str().unwrap();
    let credit_minor = order_res["data"]["order"]["amountMinor"].as_i64().unwrap();
    let org_id = order_res["data"]["order"]["organizationId"]
        .as_str()
        .unwrap();

    let webhook_path = format!("/api/v1/webhooks/merchants/{merchant_id}/versions/{version_id}");
    let body = json!({
        "type": "payment.succeeded",
        "data": {
            "checkout_session_id": "cks_dodo_1",
            "payment_id": "pay_dodo_1",
            "total_amount": 500,
            "currency": "USD",
            "metadata": {
                "payment_id": order_id,
                "organization_id": org_id
            }
        }
    })
    .to_string();

    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    // Stale timestamp (>300s) is rejected with 401.
    let stale_headers =
        dodo_standard_headers(&webhook_secret, "msg_stale", now - 400, body.as_bytes());
    let mut stale_req = Request::builder()
        .method("POST")
        .uri(&webhook_path)
        .header("content-type", "application/json")
        .body(Body::from(body.clone()))
        .unwrap();
    stale_req.headers_mut().extend(stale_headers);
    assert_eq!(
        world.app.clone().oneshot(stale_req).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    // Valid headers fulfill once and replay idempotently.
    let valid_headers = dodo_standard_headers(&webhook_secret, "msg_ok_1", now, body.as_bytes());
    for _ in 0..2 {
        let mut req = Request::builder()
            .method("POST")
            .uri(&webhook_path)
            .header("content-type", "application/json")
            .body(Body::from(body.clone()))
            .unwrap();
        req.headers_mut().extend(valid_headers.clone());
        assert_eq!(
            world.app.clone().oneshot(req).await.unwrap().status(),
            StatusCode::OK
        );
    }
    run_reconcile(&world.db).await;
    assert_eq!(customer_available(&world).await, credit_minor);

    stub_task.abort();
}

#[tokio::test]
async fn min_order_minor_rejects_under_minimum_and_allows_exact() {
    let Some(world) = setup_world("fiat_rails_min_order").await else {
        return;
    };
    let stub = Router::new().route(
        "/v1/checkouts",
        post(|| async {
            axum::Json(json!({
                "id": "ch_min_ok",
                "checkout_url": "https://creem.io/pay/ch_min_ok"
            }))
        }),
    );
    let (base, stub_task) = spawn_stub(stub).await;
    let config = json!({
        "apiUrl": base,
        "apiKey": "creem_test_key_1234",
        "webhookSecret": "creem_whsec_test_1234",
        "destinationPolicy": internal_policy(),
        "railOptions": { "defaultProductId": "prod_min_ok" },
        "minOrderMinor": 500
    });
    let _ = setup_merchant_and_route(&world, "creem", config).await;

    let (status, under) = call_json(
        &world.app,
        "POST",
        "/api/v1/orders",
        json!({
            "idempotencyKey": Uuid::new_v4().to_string(),
            "rail": "creem",
            "purpose": "walletTopup",
            "displayAmountMinor": 400,
            "displayCurrency": "USD"
        }),
        Some(&world.customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{under}");

    let (status, exact) = call_json(
        &world.app,
        "POST",
        "/api/v1/orders",
        json!({
            "idempotencyKey": Uuid::new_v4().to_string(),
            "rail": "creem",
            "purpose": "walletTopup",
            "displayAmountMinor": 500,
            "displayCurrency": "USD"
        }),
        Some(&world.customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{exact}");

    stub_task.abort();
}

#[tokio::test]
async fn epay_mapi_submit_anti_spoof_query_and_callbacks() {
    let Some(world) = setup_world("fiat_rails_epay").await else {
        return;
    };
    #[derive(Clone, Default)]
    struct EpayStub {
        mapi_calls: Arc<AtomicUsize>,
        query_calls: Arc<AtomicUsize>,
        query_500: Arc<AtomicBool>,
        query_money: Arc<Mutex<String>>,
    }
    let state = EpayStub {
        query_money: Arc::new(Mutex::new("10.00".into())),
        ..Default::default()
    };
    let s1 = state.clone();
    let s2 = state.clone();
    let stub = Router::new()
        .route(
            "/mapi.php",
            post(move || {
                let s1 = s1.clone();
                async move {
                    s1.mapi_calls.fetch_add(1, Ordering::SeqCst);
                    axum::Json(json!({
                        "code": 1,
                        "trade_no": "202612060001",
                        "payurl": "https://epay.example.com/cashier/202612060001"
                    }))
                }
            }),
        )
        .route(
            "/api.php",
            get(move |Query(q): Query<BTreeMap<String, String>>| {
                let s2 = s2.clone();
                async move {
                    s2.query_calls.fetch_add(1, Ordering::SeqCst);
                    if s2.query_500.load(Ordering::SeqCst) {
                        return (StatusCode::INTERNAL_SERVER_ERROR, axum::Json(json!({})));
                    }
                    let money = s2.query_money.lock().unwrap().clone();
                    (
                        StatusCode::OK,
                        axum::Json(json!({
                            "code": 1,
                            "status": 1,
                            "out_trade_no": q.get("out_trade_no").cloned().unwrap_or_default(),
                            "trade_no": "202612060001",
                            "money": money
                        })),
                    )
                }
            }),
        );
    let (base, stub_task) = spawn_stub(stub).await;

    let key = "epay_secret_key_1234";
    let config = json!({
        "apiUrl": base,
        "clientId": "1001",
        "apiKey": key,
        "webhookSecret": key,
        "destinationPolicy": internal_policy(),
        "railOptions": {
            "submitMode": "mapi",
            "verifyByQuery": true,
            "allowedChannels": ["alipay", "wxpay"],
            "currency": "USD"
        }
    });
    let (merchant_id, version_id) = setup_merchant_and_route(&world, "epay", config.clone()).await;

    let (status, order_res) = call_json(
        &world.app,
        "POST",
        "/api/v1/orders",
        json!({
            "idempotencyKey": Uuid::new_v4().to_string(),
            "rail": "epay",
            "purpose": "walletTopup",
            "displayAmountMinor": 1000,
            "displayCurrency": "USD"
        }),
        Some(&world.customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{order_res}");
    assert_eq!(state.mapi_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        order_res["data"]["checkoutUrl"].as_str(),
        Some("https://epay.example.com/cashier/202612060001")
    );

    let order_id =
        Uuid::parse_str(order_res["data"]["order"]["orderId"].as_str().unwrap()).unwrap();
    let credit_minor = order_res["data"]["order"]["amountMinor"].as_i64().unwrap();
    let out_trade_no = order_id.simple().to_string();

    let mut cb_params = BTreeMap::new();
    cb_params.insert("pid".into(), "1001".into());
    cb_params.insert("trade_no".into(), "202612060001".into());
    cb_params.insert("out_trade_no".into(), out_trade_no.clone());
    cb_params.insert("type".into(), "alipay".into());
    cb_params.insert("name".into(), "oxsum wallet top-up".into());
    cb_params.insert("money".into(), "10.00".into());
    cb_params.insert("trade_status".into(), "TRADE_SUCCESS".into());
    let sign = oxsum_integrations::epay::sign_params(&cb_params, key);
    cb_params.insert("sign".into(), sign);
    cb_params.insert("sign_type".into(), "MD5".into());

    let encoded_query = cb_params
        .iter()
        .map(|(k, v)| format!("{k}={}", v.replace(' ', "%20")))
        .collect::<Vec<_>>()
        .join("&");
    let cb_base = format!("/api/v1/webhooks/merchants/{merchant_id}/versions/{version_id}/epay");

    // 1. Bad signature -> 401 and zero queries to api.php.
    let bad_req = Request::builder()
        .method("GET")
        .uri(format!("{cb_base}?{encoded_query}&sign=bad000"))
        .body(Body::empty())
        .unwrap();
    // Wait: query has two sign= params; better replace sign in bad query string:
    let bad_query = encoded_query.replacen(
        cb_params["sign"].as_str(),
        "00000000000000000000000000000000",
        1,
    );
    drop(bad_req);
    let bad_req = Request::builder()
        .method("GET")
        .uri(format!("{cb_base}?{bad_query}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        world.app.clone().oneshot(bad_req).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(state.query_calls.load(Ordering::SeqCst), 0);

    // 2. api.php returns 500 -> 503 retryable, wallet still 0.
    state.query_500.store(true, Ordering::SeqCst);
    let req_503 = Request::builder()
        .method("GET")
        .uri(format!("{cb_base}?{encoded_query}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        world.app.clone().oneshot(req_503).await.unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(customer_available(&world).await, 0);
    state.query_500.store(false, Ordering::SeqCst);

    // 3. Anti-spoof: api.php returns mismatched money -> 400 validation, wallet still 0.
    *state.query_money.lock().unwrap() = "1.00".into();
    let req_spoof = Request::builder()
        .method("GET")
        .uri(format!("{cb_base}?{encoded_query}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        world.app.clone().oneshot(req_spoof).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(customer_available(&world).await, 0);

    // 4. Exact match confirms via GET -> 200 "success", credits once; replay via POST form -> 200 "success", still credits once.
    *state.query_money.lock().unwrap() = "10.00".into();
    let req_ok = Request::builder()
        .method("GET")
        .uri(format!("{cb_base}?{encoded_query}"))
        .body(Body::empty())
        .unwrap();
    let resp = world.app.clone().oneshot(req_ok).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body_bytes = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body_bytes[..], b"success");
    run_reconcile(&world.db).await;
    assert_eq!(customer_available(&world).await, credit_minor);

    let post_replay = Request::builder()
        .method("POST")
        .uri(&cb_base)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(encoded_query))
        .unwrap();
    let resp = world.app.clone().oneshot(post_replay).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    run_reconcile(&world.db).await;
    assert_eq!(customer_available(&world).await, credit_minor);

    // 5. Submit mode builds signed submit.php URL without calling mapi.php.
    let mut submit_config = config;
    submit_config["railOptions"]["submitMode"] = json!("submit");
    let (status, rot) = call_json(
        &world.app,
        "POST",
        &format!("/api/v1/business/merchants/{merchant_id}/versions"),
        json!({
            "idempotencyKey": Uuid::new_v4().to_string(),
            "reason": "switch to submit mode",
            "config": submit_config
        }),
        Some(&world.owner),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rot}");

    let (status, submit_order) = call_json(
        &world.app,
        "POST",
        "/api/v1/orders",
        json!({
            "idempotencyKey": Uuid::new_v4().to_string(),
            "rail": "epay",
            "purpose": "walletTopup",
            "displayAmountMinor": 1000,
            "displayCurrency": "USD"
        }),
        Some(&world.customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{submit_order}");
    assert_eq!(state.mapi_calls.load(Ordering::SeqCst), 1);
    let checkout_url = submit_order["data"]["checkoutUrl"].as_str().unwrap();
    assert!(
        checkout_url.starts_with(&format!("{base}/submit.php?")),
        "{checkout_url}"
    );
    assert!(checkout_url.contains("sign_type=MD5"), "{checkout_url}");

    stub_task.abort();
}

#[tokio::test]
async fn stripe_explicit_payment_methods_and_order_refund_reverses_wallet() {
    let Some(world) = setup_world("fiat_rails_stripe_refund").await else {
        return;
    };
    let captured_forms = Arc::new(Mutex::new(Vec::<String>::new()));
    let forms_ref = Arc::clone(&captured_forms);
    let stub = Router::new()
        .route(
            "/v1/checkout/sessions",
            post(move |body: String| {
                let forms_ref = Arc::clone(&forms_ref);
                async move {
                    forms_ref.lock().unwrap().push(body);
                    axum::Json(json!({
                        "id": "cs_explicit_1",
                        "url": "https://checkout.stripe.com/pay/cs_explicit_1"
                    }))
                }
            }),
        )
        .route(
            "/v1/checkout/sessions/cs_explicit_1",
            get(|| async {
                axum::Json(json!({
                    "id": "cs_explicit_1",
                    "payment_intent": "pi_explicit_1"
                }))
            }),
        )
        .route(
            "/v1/refunds",
            post(|| async {
                axum::Json(json!({
                    "id": "re_explicit_1",
                    "object": "refund",
                    "payment_intent": "pi_explicit_1",
                    "amount": 500,
                    "currency": "usd",
                    "status": "pending"
                }))
            }),
        );
    let (base, stub_task) = spawn_stub(stub).await;

    let webhook_secret = "whsec_stripe_explicit_1234";
    let config = json!({
        "apiUrl": base,
        "apiKey": "sk_test_explicit_1234",
        "webhookSecret": webhook_secret,
        "destinationPolicy": internal_policy(),
        "railOptions": {
            "paymentMethodMode": "explicit",
            "paymentMethodTypes": ["card", "alipay", "wechat_pay"]
        }
    });
    let (merchant_id, version_id) = setup_merchant_and_route(&world, "stripe", config).await;

    let (status, order_res) = call_json(
        &world.app,
        "POST",
        "/api/v1/orders",
        json!({
            "idempotencyKey": Uuid::new_v4().to_string(),
            "rail": "stripe",
            "purpose": "walletTopup",
            "displayAmountMinor": 500,
            "displayCurrency": "USD"
        }),
        Some(&world.customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{order_res}");
    let form = captured_forms.lock().unwrap()[0].clone();
    assert!(form.contains("payment_method_types%5B0%5D=card"), "{form}");
    assert!(
        form.contains("payment_method_types%5B1%5D=alipay"),
        "{form}"
    );
    assert!(
        form.contains("payment_method_types%5B2%5D=wechat_pay"),
        "{form}"
    );
    assert!(
        form.contains("payment_method_options%5Bwechat_pay%5D%5Bclient%5D=web"),
        "{form}"
    );

    let order_id = order_res["data"]["order"]["orderId"].as_str().unwrap();
    let credit_minor = order_res["data"]["order"]["amountMinor"].as_i64().unwrap();
    let org_id = order_res["data"]["order"]["organizationId"]
        .as_str()
        .unwrap();

    let webhook_path = format!("/api/v1/webhooks/merchants/{merchant_id}/versions/{version_id}");
    let paid_body = json!({
        "id": "evt_cs_paid_1",
        "type": "checkout.session.completed",
        "data": {
            "object": {
                "id": "cs_explicit_1",
                "mode": "payment",
                "payment_status": "paid",
                "amount_total": 500,
                "currency": "usd",
                "client_reference_id": order_id,
                "metadata": { "payment_id": order_id, "organization_id": org_id }
            }
        }
    })
    .to_string();
    let req_paid = Request::builder()
        .method("POST")
        .uri(&webhook_path)
        .header("content-type", "application/json")
        .header(
            "stripe-signature",
            stripe_signature(webhook_secret, paid_body.as_bytes()),
        )
        .body(Body::from(paid_body))
        .unwrap();
    assert_eq!(
        world.app.clone().oneshot(req_paid).await.unwrap().status(),
        StatusCode::OK
    );
    run_reconcile(&world.db).await;
    assert_eq!(customer_available(&world).await, credit_minor);

    // Customer requests refund -> owner approves -> Stripe refund webhook reverses balance to 0.
    let (status, rreq) = call_json(
        &world.app,
        "POST",
        &format!("/api/v1/orders/{order_id}/refund-request"),
        json!({"idempotencyKey": "ref-req-1", "reason": "unused balance"}),
        Some(&world.customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rreq}");
    let refund_id = rreq["data"]["refundId"].as_str().unwrap();

    let (status, approved) = call_json(
        &world.app,
        "POST",
        &format!("/api/v1/business/refunds/{refund_id}/resolve"),
        json!({"idempotencyKey": "ref-app-1", "decision": "approve", "reason": "approved"}),
        Some(&world.owner),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["data"]["state"], json!("provider_pending"));

    let refund_body = json!({
        "id": "evt_ref_updated_1",
        "type": "refund.updated",
        "data": {
            "object": {
                "id": "re_explicit_1",
                "object": "refund",
                "payment_intent": "pi_explicit_1",
                "amount": 500,
                "currency": "usd",
                "status": "succeeded",
                "metadata": {
                    "refund_id": refund_id,
                    "order_id": order_id,
                    "payment_id": order_id,
                    "organization_id": org_id
                }
            }
        }
    })
    .to_string();
    let req_ref = Request::builder()
        .method("POST")
        .uri(&webhook_path)
        .header("content-type", "application/json")
        .header(
            "stripe-signature",
            stripe_signature(webhook_secret, refund_body.as_bytes()),
        )
        .body(Body::from(refund_body))
        .unwrap();
    assert_eq!(
        world.app.clone().oneshot(req_ref).await.unwrap().status(),
        StatusCode::OK
    );
    assert_eq!(customer_available(&world).await, 0);

    stub_task.abort();
}
