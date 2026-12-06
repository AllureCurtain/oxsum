//! HTTP tests for PR-3: Business analytics, public pricing catalog,
//! gateway connect-info, and Business redemption code mint/CSV/list endpoints.
#[path = "../../../core/tests/support/integration.rs"]
mod setup;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use oxsum_core::{
    Db, KeyConstraints, MarkupRoundingMode, NewUser, Price, ProviderChange, ProviderConnection,
    ProviderPriceInput, SaleBookSyncOptions, SecretKey,
};
use oxsum_server::{Config, Signup};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

async fn call_raw(
    app: &Router,
    method: &str,
    path: &str,
    body: Value,
    cookie: Option<&str>,
    bearer: Option<&str>,
) -> (StatusCode, String) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(token) = cookie {
        request = request.header("cookie", format!("oxsum_session={token}"));
    }
    if let Some(token) = bearer {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let body_bytes = if matches!(method, "GET" | "HEAD") {
        Body::empty()
    } else {
        Body::from(body.to_string())
    };
    let response = app
        .clone()
        .oneshot(request.body(body_bytes).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    body: Value,
    cookie: Option<&str>,
    bearer: Option<&str>,
) -> (StatusCode, Value) {
    let (status, text) = call_raw(app, method, path, body, cookie, bearer).await;
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

#[tokio::test]
async fn analytics_public_catalog_connect_info_and_redemption_routes() {
    let Some(url) = oxsum_testkit::suite_db_url("analytics_catalog_http") else {
        return;
    };
    let db = Db::connect(&url, 12).await.unwrap();
    db.migrate().await.unwrap();
    let owner = setup::owner(&db).await;
    let secret = SecretKey::from_bytes([33; 32]);

    let customer_reg = db
        .register(NewUser {
            email: format!("{}@example.com", Uuid::new_v4()),
            password: "http catalog user pass".into(),
            organization_name: Some("HTTP Buyer".into()),
        })
        .await
        .unwrap();
    let customer_session = db
        .login(&customer_reg.user.email, "http catalog user pass")
        .await
        .unwrap()
        .into_session()
        .token;
    let customer_key = db
        .create_key(
            customer_reg.organization.id,
            Some("client-key".into()),
            None,
            None,
            KeyConstraints::default(),
        )
        .await
        .unwrap();

    // Seed one channel + model synced into default book.
    db.change_business_provider(
        &owner,
        &Uuid::new_v4().to_string(),
        "setup http channel",
        &ProviderChange::Connection {
            config: ProviderConnection {
                name: "http-openai".into(),
                base_url: "https://provider.example/v1".into(),
                protocol: "openai".into(),
                api_keys: Some(vec!["not-a-live-provider-key".into()]),
                destination_policy: None,
                cloud_provider: None,
            },
        },
        &secret,
    )
    .await
    .unwrap();
    let base_price: Price = serde_json::from_value(json!({
        "inputPricePerMillion": 1_000_000,
        "outputPricePerMillion": 3_000_000,
        "maxOutputTokens": 4096,
        "upstream": {
            "inputPricePerMillion": 500_000,
            "outputPricePerMillion": 1_500_000
        }
    }))
    .unwrap();
    db.change_business_provider(
        &owner,
        &Uuid::new_v4().to_string(),
        "sync model price",
        &ProviderChange::Price {
            channel: "http-openai".into(),
            config: Box::new(ProviderPriceInput {
                model: "gpt-4o".into(),
                price: Some(base_price),
                weight: 100,
                apply_preset_cost: false,
                sync_to_default_sale_book: Some(SaleBookSyncOptions {
                    markup_bps: 15_000,
                    rounding_mode: MarkupRoundingMode::Ceil,
                    discount_percent: 0,
                    auto_publish: true,
                }),
            }),
        },
        &secret,
    )
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO oxsum.usage_records \
         (request_id, tenant_id, model, channel, price_version, kind, entry_id, \
          input_tokens, output_tokens, cached_tokens, charged_minor, freeze_minor, upstream_cost_minor, status) \
         VALUES ('http-an-1', $1, 'gpt-4o', 'http-openai', 1, 'usage', $2, 1000, 500, 100, 2000, 2000, 1000, 'settled')",
    )
    .bind(&customer_reg.organization.tenant_id)
    .bind(Uuid::new_v4())
    .execute(db.pool())
    .await
    .unwrap();

    let app = oxsum_server::app(
        db.clone(),
        Config::new(Signup::Invite, None)
            .with_secret(secret.clone())
            .with_gateway_public_url("https://gw.oxsum.test/"),
    );

    // 1. Public pricing is 404 before enabling, 200 without secrets after enabling.
    assert_eq!(
        call(
            &app,
            "GET",
            "/api/v1/public/pricing",
            Value::Null,
            None,
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let (status, _) = call(
        &app,
        "POST",
        "/api/v1/business/profile",
        json!({
            "idempotencyKey": "enable-public-http",
            "reason": "enable catalog",
            "expectedRevision": 0,
            "branding": {
                "name": "Catalog Gateway",
                "logoUrl": null,
                "accentColor": "#2563eb",
                "contactEmail": null,
                "helpUrl": null,
                "publicCatalogEnabled": true
            }
        }),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, pub_pricing) = call(
        &app,
        "GET",
        "/api/v1/public/pricing",
        Value::Null,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{pub_pricing}");
    assert_eq!(pub_pricing["data"]["business"]["name"], "Catalog Gateway");
    assert_eq!(pub_pricing["data"]["models"][0]["model"], "gpt-4o");
    assert!(
        pub_pricing["data"]["models"][0]["salePrice"]
            .get("upstream")
            .is_none()
    );

    // 2. Analytics endpoints enforce personal Business authority (`oxs-` key refused 403).
    assert_eq!(
        call(
            &app,
            "GET",
            "/api/v1/business/analytics/overview",
            Value::Null,
            None,
            Some(&customer_key.secret),
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    for path in [
        "/api/v1/business/analytics/overview?window=24h",
        "/api/v1/business/analytics/timeseries?window=24h&bucket=hour",
        "/api/v1/business/analytics/breakdown?by=model&sort=revenueDesc",
        "/api/v1/business/analytics/alerts",
    ] {
        let (status, body) = call(&app, "GET", path, Value::Null, Some(&owner), None).await;
        assert_eq!(status, StatusCode::OK, "{path} -> {body}");
    }

    // 3. Gateway connect-info accepts both customer session and `oxs-` key.
    for (cookie, bearer) in [
        (Some(customer_session.as_str()), None),
        (None, Some(customer_key.secret.as_str())),
    ] {
        let (status, info) = call(
            &app,
            "GET",
            "/api/v1/gateway/connect-info",
            Value::Null,
            cookie,
            bearer,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{info}");
        assert_eq!(
            info["data"]["gatewayUrls"]["openaiBaseUrl"],
            "https://gw.oxsum.test/v1"
        );
        assert_eq!(
            info["data"]["gatewayUrls"]["anthropicBaseUrl"],
            "https://gw.oxsum.test"
        );
        assert_eq!(
            info["data"]["gatewayUrls"]["geminiBaseUrl"],
            "https://gw.oxsum.test/v1beta"
        );
        assert_eq!(info["data"]["defaultModel"], "gpt-4o");
        assert_eq!(info["data"]["models"][0]["model"], "gpt-4o");
    }

    // 4. Business batch redemption codes CSV export, replay, list, and customer redeem.
    let (status, csv_body) = call_raw(
        &app,
        "POST",
        "/api/v1/business/redemption-codes?format=csv",
        json!({
            "idempotencyKey": "http-csv-batch-1",
            "reason": "export csv stock",
            "count": 2,
            "amountMinor": 2_500_000,
            "label": "HTTP CSV Batch"
        }),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{csv_body}");
    let lines: Vec<&str> = csv_body.lines().collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0], "code,amount_minor,expires_at");
    let first_code = lines[1].split(',').next().unwrap();
    assert!(first_code.starts_with("oxr-"));

    // Replay returns metadata via JSON with empty `codes`.
    let (status, replay_json) = call(
        &app,
        "POST",
        "/api/v1/business/redemption-codes",
        json!({
            "idempotencyKey": "http-csv-batch-1",
            "reason": "export csv stock",
            "count": 2,
            "amountMinor": 2_500_000,
            "label": "HTTP CSV Batch"
        }),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{replay_json}");
    assert_eq!(replay_json["data"]["replayed"], true);
    assert!(replay_json["data"]["codes"].as_array().unwrap().is_empty());

    // Customer redeems code and list reflects redeemed state without leaking plaintext.
    let (status, redeem_res) = call(
        &app,
        "POST",
        "/api/v1/redemptions",
        json!({ "code": first_code }),
        Some(&customer_session),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{redeem_res}");
    assert_eq!(redeem_res["data"]["amountMinor"], 2_500_000);

    let (status, list_res) = call(
        &app,
        "GET",
        "/api/v1/business/redemption-codes?status=redeemed",
        Value::Null,
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list_res}");
    assert_eq!(list_res["data"]["totalCodes"], 1);
    assert_eq!(list_res["data"]["codes"][0]["status"], "redeemed");
}
