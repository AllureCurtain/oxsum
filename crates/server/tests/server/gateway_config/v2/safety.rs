//! Financial and authorization failures through the pinned data plane.

use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use axum::routing::post;
use oxsum_core::gateway_config::GatewayConfigPolicy;
use oxsum_server::gateway_config::{FileGatewayConfigSync, GatewayConfigSync};
use tokio::net::TcpListener;
use uuid::Uuid;

use super::{Supplier, World, supply};

impl World {
    pub(super) async fn reload(&self) {
        let sync =
            FileGatewayConfigSync::try_new(&super::super::binary(), &self.directory.config())
                .await
                .unwrap();
        sync.sync(
            &self
                .compiler
                .compile(&self.db.gateway_config_snapshot().await.unwrap())
                .unwrap(),
        )
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(350)).await;
    }
    pub(super) async fn await_closed(&self, charge: i64) {
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let holds: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.open_holds")
                    .fetch_one(self.db.pool())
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
        self.closed(charge).await;
    }
    async fn accepted_policy(&self) {
        let owner = self
            .db
            .register(oxsum_core::NewUser {
                email: format!("owner-{}@example.com", Uuid::new_v4()),
                password: "receipt staff password".into(),
                organization_name: None,
            })
            .await
            .unwrap();
        sqlx::query("INSERT INTO oxsum.business_staff (business_id,user_id,role) SELECT business_id,$1,'owner' FROM oxsum.businesses WHERE singleton").bind(owner.user.id).execute(self.db.pool()).await.unwrap();
        let session = self
            .db
            .login(&owner.user.email, "receipt staff password")
            .await
            .unwrap()
            .into_session();
        self.db
            .switch_session_context(
                &session.token,
                &oxsum_core::SessionContextRequest {
                    idempotency_key: Uuid::new_v4().to_string(),
                    context: oxsum_core::SessionContext::Business,
                    organization_id: None,
                },
            )
            .await
            .unwrap();
        let versions = self
            .db
            .business_billing_policies(&session.token)
            .await
            .unwrap();
        let policy = self
            .db
            .publish_billing_policy(
                &session.token,
                &oxsum_core::BillingPolicyPublish {
                    idempotency_key: Uuid::new_v4().to_string(),
                    expected_version: versions.first().map_or(0, |v| v.version),
                    implementation: "provider-reported-text-v2".into(),
                    evidence_window_secs: 900,
                    reason: "Real data-plane acceptance fixture".into(),
                },
            )
            .await
            .unwrap();
        let (organization, _) = self.db.authenticate(&self.key).await.unwrap().unwrap();
        let current = self
            .db
            .customer_billing_policy(&self.session)
            .await
            .unwrap();
        self.db
            .accept_billing_policy(
                &self.session,
                &oxsum_core::BillingPolicyAccept {
                    expected_organization_id: organization.id,
                    idempotency_key: Uuid::new_v4().to_string(),
                    version: policy.version,
                    digest: policy.digest,
                    expected_acceptance_id: current.acceptance.map(|a| a.id),
                },
            )
            .await
            .unwrap();
    }
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn stale_config_cannot_spend_with_replaced_or_revoked_credentials() {
    let world = World::new("openai").await;
    world.fund().await;
    sqlx::query("UPDATE oxsum.channel_credentials SET api_key_sealed=$1")
        .bind(super::super::secret().seal("replacement-key").unwrap())
        .execute(world.db.pool())
        .await
        .unwrap();
    let response = world.request("openai", false).send().await.unwrap();
    assert!(!response.status().is_success());
    assert!(!response.headers().contains_key("x-oxsum-backend"));
    assert!(world.supplier.requests.lock().unwrap().is_empty());
    world.await_closed(0).await;
    sqlx::query("UPDATE oxsum.channel_credentials SET status='disabled'")
        .execute(world.db.pool())
        .await
        .unwrap();
    let response = world.request("openai", false).send().await.unwrap();
    assert!(!response.status().is_success());
    assert!(world.supplier.requests.lock().unwrap().is_empty());
    world.await_closed(0).await;
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn paid_503_is_not_replayed_and_later_request_uses_attributed_fallback() {
    let world = World::new("openai").await;
    world.fund().await;
    let supplier = Supplier {
        requests: Default::default(),
        status: std::sync::Arc::new(200.into()),
        ..world.supplier.clone()
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let router = Router::new()
        .fallback(post(supply))
        .with_state(supplier.clone());
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    world
        .db
        .set_channel_pool_policy(
            "fallback-channel",
            &base,
            Some(&["synthetic-upstream-key".into()]),
            "openai",
            &super::super::secret(),
            Some(&oxsum_core::ProviderDestinationPolicy {
                network: oxsum_core::ProviderNetwork::Internal,
                allowed_ips: vec!["127.0.0.1".parse().unwrap()],
            }),
        )
        .await
        .unwrap();
    let price = serde_json::from_value(serde_json::json!({"inputPricePerMillion":1_000_000,"outputPricePerMillion":1_000_000,"maxOutputTokens":32})).unwrap();
    world
        .db
        .append_price("fallback-channel", "fallback-model", price, 100)
        .await
        .unwrap();
    world
        .db
        .set_fallbacks("public-model", &["fallback-model".into()])
        .await
        .unwrap();
    world
        .db
        .set_gateway_config_policy(&GatewayConfigPolicy {
            consecutive_failures: 1,
            eviction_seconds: 60,
            requests_per_minute: None,
            tokens_per_minute: None,
        })
        .await
        .unwrap();
    world.reload().await;
    world.supplier.status.store(503, Ordering::SeqCst);
    let response = world.request("openai", false).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(!response.headers().contains_key("x-oxsum-backend"));
    assert_eq!(world.supplier.requests.lock().unwrap().len(), 1);
    assert!(supplier.requests.lock().unwrap().is_empty());
    world.await_closed(0).await;
    world.success("openai", false).await;
    world.closed(10).await;
    assert_eq!(world.supplier.requests.lock().unwrap().len(), 1);
    assert_eq!(supplier.requests.lock().unwrap().len(), 1);
    let channel: String =
        sqlx::query_scalar("SELECT channel FROM oxsum.usage_records WHERE charged_minor=10")
            .fetch_one(world.db.pool())
            .await
            .unwrap();
    assert_eq!(channel, "fallback-channel");
    let attempts: i64 = sqlx::query_scalar("SELECT count(*) FROM oxsum.request_attempts")
        .fetch_one(world.db.pool())
        .await
        .unwrap();
    assert_eq!(attempts, 2);
    task.abort();
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn accepted_provider_policy_settles_before_done_and_replays_without_dispatch() {
    let world = World::new("openai").await;
    world.fund().await;
    world.accepted_policy().await;
    world.success("openai", false).await;
    world.closed(10).await;
    let response = world
        .request("openai", true)
        .header("idempotency-key", "accepted-sse")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.bytes_stream();
    let mut body = String::new();
    while let Some(chunk) = futures_util::StreamExt::next(&mut stream).await {
        body.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
        if body.contains("[DONE]") {
            world.closed(20).await;
            break;
        }
    }
    assert!(body.contains("[DONE]"), "{body}");
    let replay = world
        .request("openai", true)
        .header("idempotency-key", "accepted-sse")
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::OK);
    assert!(replay.headers().contains_key("x-oxsum-replayed"));
    assert_eq!(world.supplier.requests.lock().unwrap().len(), 2);
    world.closed(20).await;
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn whole_response_guardrail_withholds_content_and_releases_hold() {
    let world = World::new("openai").await;
    world.fund().await;
    world
        .db
        .upsert_guardrail_policy(
            "response-block",
            "keyword",
            &serde_json::json!({"patterns":[{"re":"^ok$","action":"block"}]}),
            None,
        )
        .await
        .unwrap();
    world
        .db
        .set_guardrail_binding("channel", "v2-channel", &["response-block".into()])
        .await
        .unwrap();
    let response = world.request("openai", false).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(!response.headers().contains_key("x-oxsum-backend"));
    let body = response.text().await.unwrap();
    assert!(!body.contains("chat-v2"));
    world.closed(0).await;
    assert_eq!(world.supplier.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn idle_deadline_and_client_disconnect_close_without_success_or_replay() {
    let world =
        World::with_deadlines("openai", Duration::from_secs(1), Duration::from_secs(4)).await;
    world.fund().await;
    world.supplier.pause.store(2000, Ordering::SeqCst);
    let response = world.request("openai", true).send().await.unwrap();
    let mut stream = response.bytes_stream();
    let first = futures_util::StreamExt::next(&mut stream)
        .await
        .unwrap()
        .unwrap();
    assert!(!String::from_utf8_lossy(&first).contains("[DONE]"));
    drop(stream);
    world.await_closed(0).await;
    let response = world.request("openai", true).send().await.unwrap();
    let result = response.text().await;
    assert!(result.is_err() || !result.unwrap().contains("[DONE]"));
    world.await_closed(0).await;
    assert_eq!(world.supplier.requests.lock().unwrap().len(), 2);
}
