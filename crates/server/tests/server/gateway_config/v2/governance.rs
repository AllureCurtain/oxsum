//! Credential rotation, classified isolation and operator observation API.

use std::sync::atomic::Ordering;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::World;

async fn admin(
    world: &World,
    method: &str,
    path: &str,
    body: Value,
    authorized: bool,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if authorized {
        request = request.header("authorization", "Bearer gateway-operations-test-token");
    }
    let response = world
        .app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    (
        status,
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap(),
    )
}
#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn bad_key_isolated_then_other_pool_key_serves_without_paid_replay() {
    let world = World::new("openai").await;
    world.fund().await;
    world
        .db
        .add_credential(
            "v2-channel",
            "synthetic-upstream-key-second",
            &super::super::secret(),
        )
        .await
        .unwrap();
    world.reload().await;
    world.supplier.status.store(401, Ordering::SeqCst);
    let response = world.request("openai", false).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(world.supplier.requests.lock().unwrap().len(), 1);
    world.await_closed(0).await;
    let alerts = world.db.gateway_alerts().await.unwrap();
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].reason, "http_401");
    world.supplier.status.store(200, Ordering::SeqCst);
    world.reload().await;
    world.success("openai", false).await;
    world.closed(10).await;
    let credentials = world
        .db
        .channel_credentials("v2-channel")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        credentials
            .iter()
            .filter(|c| c.status == "disabled")
            .count(),
        1
    );
    let (_, health) = admin(
        &world,
        "GET",
        "/api/v1/admin/gateway/health",
        Value::Null,
        true,
    )
    .await;
    assert_eq!(health["data"]["alerts"].as_array().unwrap().len(), 1);
    assert!(!health.to_string().contains("synthetic-upstream"));
}
#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn throttled_key_cools_and_pool_recovers_on_a_later_request() {
    let world = World::new("openai").await;
    world.fund().await;
    world
        .db
        .add_credential(
            "v2-channel",
            "synthetic-upstream-key-second",
            &super::super::secret(),
        )
        .await
        .unwrap();
    world.reload().await;
    world.supplier.status.store(429, Ordering::SeqCst);
    assert_eq!(
        world
            .request("openai", false)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(world.supplier.requests.lock().unwrap().len(), 1);
    world.await_closed(0).await;
    assert!(
        world
            .db
            .channel_credentials("v2-channel")
            .await
            .unwrap()
            .unwrap()
            .iter()
            .any(|c| c.cooldown_until.is_some())
    );
    assert!(world.db.gateway_alerts().await.unwrap().is_empty());
    world.supplier.status.store(200, Ordering::SeqCst);
    world.reload().await;
    world.success("openai", false).await;
    world.closed(10).await;
}
#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn operator_probe_policy_and_real_stats_are_authorized_and_bounded() {
    let world = World::new("openai").await;
    let health = "/api/v1/admin/gateway/health";
    assert_eq!(
        admin(&world, "GET", health, Value::Null, false).await.0,
        StatusCode::UNAUTHORIZED
    );
    let probe = "/api/v1/admin/channels/v2-channel/probe";
    assert_eq!(
        admin(&world, "POST", probe, json!({}), false).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, value) = admin(
        &world,
        "POST",
        probe,
        json!({"model":"supplier-model"}),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert_eq!(value["data"][0]["state"], "healthy");
    assert_eq!(value["data"][0]["status"], 200);
    assert_eq!(world.supplier.catalog_calls.load(Ordering::SeqCst), 1);
    admin(
        &world,
        "POST",
        probe,
        json!({"model":"supplier-model"}),
        true,
    )
    .await;
    assert_eq!(world.supplier.catalog_calls.load(Ordering::SeqCst), 1);
    assert!(world.supplier.requests.lock().unwrap().is_empty());
    let (status, value) = admin(&world, "GET", health, Value::Null, true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["data"]["metrics"]["state"], "available");
    assert!(!value.to_string().contains("synthetic-upstream"));
    let policy = json!({"consecutiveFailures":1,"evictionSeconds":30,"requestsPerMinute":10,"tokensPerMinute":1000});
    assert_eq!(
        admin(
            &world,
            "PUT",
            "/api/v1/admin/gateway/policy",
            policy.clone(),
            true
        )
        .await
        .1["data"],
        policy
    );
    assert_eq!(
        admin(
            &world,
            "PUT",
            "/api/v1/admin/gateway/policy",
            json!({"consecutiveFailures":0}),
            true
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn worker_probes_catalog_and_stops_without_inference_or_holds() {
    let world = World::new("openai").await;
    world.fund().await;
    let cancel = tokio_util::sync::CancellationToken::new();
    let runtime = world.runtime.clone();
    let worker = tokio::spawn(runtime.run_gateway_probes(cancel.clone()));
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while world.db.gateway_probes().await.unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    cancel.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(1), worker)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(world.supplier.catalog_calls.load(Ordering::SeqCst), 1);
    assert!(world.supplier.requests.lock().unwrap().is_empty());
    world.closed(0).await;
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn classified_outcomes_ignore_stale_keys_and_preserve_concurrent_cooldown() {
    let world = World::new("openai").await;
    let route = world
        .db
        .gateway_config_snapshot()
        .await
        .unwrap()
        .routes
        .remove(0);
    let mut stale = route.clone();
    stale.api_key_sealed = "stale-secret".into();
    world
        .db
        .note_gateway_outcome(&stale, Some(403), 2, true)
        .await
        .unwrap();
    assert!(world.db.gateway_alerts().await.unwrap().is_empty());
    for status in [402, 403] {
        world
            .db
            .note_gateway_outcome(&route, Some(status), 2, true)
            .await
            .unwrap();
        assert_eq!(
            world.db.gateway_alerts().await.unwrap()[0].reason,
            format!("http_{status}")
        );
        world
            .db
            .set_credential_status("v2-channel", route.credential_id, "active")
            .await
            .unwrap();
        assert!(world.db.gateway_alerts().await.unwrap().is_empty());
    }
    for status in [Some(503), None] {
        world
            .db
            .note_gateway_outcome(&route, status, 2, true)
            .await
            .unwrap();
    }
    let before: (i32,time::OffsetDateTime) = sqlx::query_as("SELECT gateway_failures,cooldown_until FROM oxsum.channel_credentials WHERE credential_id=$1").bind(route.credential_id).fetch_one(world.db.pool()).await.unwrap();
    assert_eq!(before.0, 2);
    world
        .db
        .note_gateway_outcome(&route, Some(200), 2, true)
        .await
        .unwrap();
    let after: (i32,time::OffsetDateTime) = sqlx::query_as("SELECT gateway_failures,cooldown_until FROM oxsum.channel_credentials WHERE credential_id=$1").bind(route.credential_id).fetch_one(world.db.pool()).await.unwrap();
    assert_eq!(after.0, 0);
    assert_eq!(before.1, after.1);
    assert!(world.supplier.requests.lock().unwrap().is_empty());
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn published_request_limit_refuses_without_second_supplier_dispatch() {
    let world = World::new("openai").await;
    world.fund().await;
    world
        .db
        .set_gateway_config_policy(&oxsum_core::gateway_config::GatewayConfigPolicy {
            requests_per_minute: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    world.reload().await;
    world.success("openai", false).await;
    let response = world.request("openai", false).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(!response.headers().contains_key("x-oxsum-backend"));
    assert_eq!(world.supplier.requests.lock().unwrap().len(), 1);
    world.await_closed(10).await;
}
