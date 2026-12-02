//! Opt-in conformance for the real, pinned Agentgateway HTTP relay process.
//! Run through scripts/agentgateway.py; missing prerequisites are failures.

use std::fs;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response;
use http_body_util::BodyExt;
use oxsum_core::{ProviderDestinationPolicy, ProviderNetwork, SecretKey};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{StreamAnswer, StreamEnd, World};

const CONFIG: &str = include_str!("../../../../examples/agentgateway/config.json");

pub(crate) struct Relay {
    child: Child,
    directory: PathBuf,
    pub(crate) base_url: String,
}

impl Relay {
    async fn attach(world: &World) -> Self {
        let relay = Self::start(world, serde_json::from_str(CONFIG).unwrap()).await;
        world
            .db
            .set_channel_pool_policy(
                &world.chat_channel,
                &relay.base_url,
                Some(&["upstream-secret".to_owned()]),
                "openai",
                &SecretKey::from_bytes([7; 32]),
                Some(&ProviderDestinationPolicy {
                    network: ProviderNetwork::Internal,
                    allowed_ips: vec![std::net::Ipv4Addr::LOCALHOST.into()],
                }),
            )
            .await
            .unwrap();
        *world.script.admission_probe.lock().unwrap() =
            Some((world.pool.clone(), world.organization_id));
        relay
    }

    async fn start(world: &World, mut config: Value) -> Self {
        config["routes"][0]["backends"][0]["host"] =
            json!(world.upstream_base.strip_prefix("http://").unwrap());
        Self::configured(config).await
    }

    pub(crate) async fn configured(mut config: Value) -> Self {
        let binary = std::env::var_os("OXSUM_AGENTGATEWAY_BIN")
            .expect("run python3 scripts/agentgateway.py test with DATABASE_URL set");
        let directory = std::env::temp_dir().join(format!("oxsum-agentgateway-{}", Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        config["gateways"]["default"]["port"] = json!(port);
        for name in ["adminAddr", "statsAddr", "readinessAddr"] {
            config["config"][name] = json!("127.0.0.1:0");
        }
        let config_path = directory.join("config.json");
        fs::write(&config_path, serde_json::to_vec_pretty(&config).unwrap()).unwrap();
        let log = fs::File::create(directory.join("agentgateway.log")).unwrap();
        drop(listener);
        let child = Command::new(binary)
            .arg("-f")
            .arg(config_path)
            .env_clear()
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .expect("the verified Agentgateway binary starts");
        let mut relay = Self {
            child,
            directory,
            base_url: format!("http://127.0.0.1:{port}"),
        };
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(1))
            .build()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if let Some(status) = relay.child.try_wait().unwrap() {
                    panic!("Agentgateway exited {status}: {}", relay.log());
                }
                if let Ok(response) = client
                    .get(format!("{}/__unmatched", relay.base_url))
                    .send()
                    .await
                {
                    assert_eq!(
                        response.status(),
                        StatusCode::NOT_FOUND,
                        "unexpected catch-all route"
                    );
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("Agentgateway did not start: {}", relay.log()));
        relay
    }

    fn log(&self) -> String {
        fs::read_to_string(self.directory.join("agentgateway.log")).unwrap_or_default()
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.kill();
        let _ = fs::remove_dir_all(&self.directory);
    }
}

async fn world(funding: i64) -> (World, Relay) {
    let _ = dotenvy::dotenv();
    let url = oxsum_testkit::suite_db_url("agentgateway_relay")
        .expect("Agentgateway conformance requires DATABASE_URL");
    let world = super::world(&url, funding).await;
    let relay = Relay::attach(&world).await;
    super::enable_provider_stream_policy(&world).await;
    (world, relay)
}

fn whole_body() -> Value {
    json!({"model":"chat-model","messages":[{"role":"user","content":"hello"}],"max_tokens":32})
}

fn calls(world: &World) -> usize {
    world.script.chat_calls.load(Ordering::SeqCst)
}

fn request_id(headers: &axum::http::HeaderMap) -> Uuid {
    Uuid::parse_str(headers["x-oxsum-request-id"].to_str().unwrap()).unwrap()
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn whole_preserves_wire_identity_and_replays_without_another_paid_post() {
    let (world, relay) = world(10000).await;
    let answer = json!({"id":"chatcmpl-relay-raw","object":"chat.completion","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":11,"completion_tokens":7,"total_tokens":18,"provider_extension":{"absentIsNotZero":true}},"provider_extension":"preserved"});
    *world.script.chat.lock().unwrap() = Some((200, answer.clone()));
    let mut body = whole_body();
    body["thinking"] = json!({"type":"disabled"});
    let (status, headers, result) = super::policy_call(&world, body.clone(), "relay-whole").await;
    assert_eq!(status, StatusCode::OK, "{result}; {}", relay.log());
    assert_eq!(
        result, answer,
        "the opaque relay cannot normalize billing evidence"
    );
    assert_eq!(headers["x-oxsum-charged-minor"], "18");
    let id = request_id(&headers);
    let receipt = super::closed_stream_receipt(&world, id, 18).await;
    assert_eq!(receipt["operationState"], "succeeded");
    let (status2, headers2, replay) = super::policy_call(&world, body.clone(), "relay-whole").await;
    assert_eq!(status2, status);
    assert_eq!(replay, result);
    assert_eq!(request_id(&headers2), id);
    body["messages"][0]["content"] = json!("different");
    assert_eq!(
        super::policy_call(&world, body, "relay-whole").await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(calls(&world), 1);
    let requests = world.script.chat_requests.lock().unwrap();
    assert_eq!(requests[0]["model"], "chat-model");
    assert_eq!(requests[0]["thinking"], json!({"type":"disabled"}));
    let headers = world.script.chat_headers.lock().unwrap();
    assert_eq!(headers[0]["authorization"], "Bearer upstream-secret");
    assert!(!headers[0].values().any(|v| {
        v.as_bytes()
            .windows(world.key.len())
            .any(|w| w == world.key.as_bytes())
    }));
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn refused_admission_and_unmatched_routes_never_execute_provider() {
    let (world, relay) = world(0).await;
    let (status, _, _) = super::policy_call(&world, whole_body(), "relay-no-funds").await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
    assert_eq!(
        super::call(
            &world.app,
            "POST",
            "/v1/chat/completions",
            Some(whole_body()),
            None
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for path in ["/tasks", "/v1/chat/completions", "/chat/completions/extra"] {
        assert_eq!(
            client
                .post(format!("{}{path}", relay.base_url))
                .json(&whole_body())
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        client
            .get(format!("{}/chat/completions", relay.base_url))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(calls(&world), 0);
    let holds: i64 =
        sqlx::query_scalar("SELECT count(*) FROM oxsum.open_holds h JOIN oxsum.organizations o USING(tenant_id) WHERE o.organization_id=$1")
            .bind(world.organization_id)
            .fetch_one(&world.pool)
            .await
            .unwrap();
    assert_eq!(holds, 0);
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn fragmented_sse_duplicate_usage_and_done_close_once_before_provider_eof() {
    let (world, _relay) = world(10000).await;
    let mut frames = super::provider_sse_frames(Some(super::provider_final_usage()), false);
    frames.push(super::provider_sse_frame(
        super::STREAM_COMPLETION_ID,
        json!([]),
        super::provider_final_usage(),
    ));
    frames.push(b"data: [DONE]\r\n\r\n".to_vec());
    *world.script.chat_stream.lock().unwrap() = Some(StreamAnswer {
        chunks: frames.concat().chunks(7).map(<[u8]>::to_vec).collect(),
        end: StreamEnd::Pending,
    });
    let response = super::provider_stream_call(&world, "relay-stream").await;
    let id = super::stream_request_id(&response);
    let (text, trailers) = super::collect_provider_stream(response).await;
    assert!(text.contains("你好"));
    assert_eq!(text.matches("[DONE]").count(), 1);
    assert_eq!(trailers.unwrap()["x-oxsum-charged-minor"], "18");
    let succeeded: bool = sqlx::query_scalar("SELECT state='succeeded' AND completed_at IS NOT NULL FROM oxsum.request_operations WHERE operation_id=$1").bind(id).fetch_one(&world.pool).await.unwrap();
    assert!(
        succeeded,
        "normal completion requires committed financial closure"
    );
    super::closed_stream_receipt(&world, id, 18).await;
    super::assert_stream_replay(&world, "relay-stream", id, 18).await;
    assert_eq!(calls(&world), 1);
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn missing_usage_is_unknown_and_provider_refusals_are_never_retried() {
    let (world, _relay) = world(10000).await;
    *world.script.chat.lock().unwrap() = Some((
        200,
        json!({"id":"chatcmpl-no-usage","object":"chat.completion","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}]}),
    ));
    let (status, headers, _) = super::policy_call(&world, whole_body(), "relay-unknown").await;
    assert_eq!(status, StatusCode::OK);
    let receipt = super::closed_stream_receipt(&world, request_id(&headers), 0).await;
    assert!(receipt["recovery"]["observed"]["input"].is_null());
    assert_eq!(receipt["recovery"]["supplierCostKnown"], false);
    for code in [429, 503] {
        // Isolate the next refusal from oxsum's intentional credential cooldown.
        // Each case must actually reach the supplier to test proxy retry behavior.
        sqlx::query("UPDATE oxsum.channel_credentials cr SET cooldown_until=NULL, last_error=NULL FROM oxsum.channels c WHERE c.channel_id=cr.channel_id AND c.name=$1")
            .bind(&world.chat_channel).execute(&world.pool).await.unwrap();
        let before = calls(&world);
        *world.script.chat.lock().unwrap() =
            Some((code, json!({"error":{"message":"synthetic refusal"}})));
        let key = format!("relay-refusal-{code}");
        let (status, headers, result) = super::policy_call(&world, whole_body(), &key).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{result}");
        super::closed_stream_receipt(&world, request_id(&headers), 0).await;
        assert_eq!(calls(&world), before + 1);
        assert_eq!(
            super::policy_call(&world, whole_body(), &key).await.0,
            status
        );
    }
    assert_eq!(calls(&world), 3);
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn upstream_disconnect_preserves_only_observed_usage_and_never_done() {
    let (world, _relay) = world(10000).await;
    for reported in [false, true] {
        let key = format!("relay-disconnect-{reported}");
        *world.script.chat_stream.lock().unwrap() = Some(StreamAnswer {
            chunks: super::provider_sse_frames(reported.then(super::provider_final_usage), false),
            end: StreamEnd::Disconnect,
        });
        let response = super::provider_stream_call(&world, &key).await;
        let id = super::stream_request_id(&response);
        let (text, _) = super::collect_provider_stream(response).await;
        assert!(!text.contains("[DONE]"));
        assert!(!text.contains("\"finish_reason\":\"stop\""));
        let charge = if reported { 18 } else { 0 };
        let receipt = super::closed_stream_receipt(&world, id, charge).await;
        assert_eq!(receipt["operationState"], "failed");
        super::assert_stream_replay(&world, &key, id, charge).await;
    }
    assert_eq!(calls(&world), 2);
}

async fn drive_until_checkpoint(world: &World, response: Response, reported: bool) -> (Uuid, Body) {
    let id = super::stream_request_id(&response);
    let mut body = response.into_body();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            tokio::select! {
                frame = body.frame() => {
                    let frame = frame.unwrap().unwrap();
                    if let Some(bytes) = frame.data_ref() {
                        let text = String::from_utf8_lossy(bytes);
                        assert!(!text.contains("[DONE]"));
                        assert!(!text.contains("\"finish_reason\":\"stop\""));
                        if !reported { break; }
                    }
                }
                () = tokio::time::sleep(Duration::from_millis(10)) => {
                    let ready: bool = sqlx::query_scalar("SELECT (observed->>'input') IS NOT NULL FROM oxsum.usage_recovery WHERE operation_id=$1").bind(id).fetch_one(&world.pool).await.unwrap();
                    if reported && ready { break; }
                }
            }
        }
    }).await.unwrap();
    (id, body)
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn client_cancel_after_checkpoint_closes_once_without_success() {
    let (world, _relay) = world(10000).await;
    *world.script.chat_stream.lock().unwrap() = Some(StreamAnswer {
        chunks: super::provider_sse_frames(Some(super::provider_final_usage()), false),
        end: StreamEnd::Pending,
    });
    let response = super::provider_stream_call(&world, "relay-cancel").await;
    let (id, body) = drive_until_checkpoint(&world, response, true).await;
    drop(body);
    let receipt = super::closed_stream_receipt(&world, id, 18).await;
    assert_eq!(receipt["operationState"], "cancelled");
    super::assert_stream_replay(&world, "relay-cancel", id, 18).await;
    assert_eq!(calls(&world), 1);
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn killed_proxy_cannot_reissue_inference_or_leave_a_reservation() {
    let (world, mut relay) = world(10000).await;
    *world.script.chat_stream.lock().unwrap() = Some(StreamAnswer {
        chunks: super::provider_sse_frames(None, false),
        end: StreamEnd::Pending,
    });
    let response = super::provider_stream_call(&world, "relay-killed").await;
    let (id, body) = drive_until_checkpoint(&world, response, false).await;
    relay.kill();
    let bytes = tokio::time::timeout(Duration::from_secs(15), body.collect())
        .await
        .unwrap()
        .unwrap()
        .to_bytes();
    assert!(!String::from_utf8_lossy(&bytes).contains("[DONE]"));
    let receipt = super::closed_stream_receipt(&world, id, 0).await;
    assert_eq!(receipt["operationState"], "failed");
    super::assert_stream_replay(&world, "relay-killed", id, 0).await;
    assert_eq!(calls(&world), 1);
}

async fn settlement_failure(stream: bool) {
    let world = super::settlement_fault_world(
        if stream {
            "ag_stream_fault"
        } else {
            "ag_whole_fault"
        },
        stream,
        false,
    )
    .await;
    let _relay = Relay::attach(&world).await;
    let id = if stream {
        *world.script.chat_stream.lock().unwrap() = Some(StreamAnswer {
            chunks: super::provider_sse_frames(Some(super::provider_final_usage()), true),
            end: StreamEnd::Pending,
        });
        let response = super::provider_stream_call(&world, "relay-fault").await;
        let id = super::stream_request_id(&response);
        let (text, trailers) = super::collect_provider_stream(response).await;
        assert!(text.contains("你好"));
        assert!(text.contains("SETTLEMENT_UNCONFIRMED"));
        assert!(!text.contains("[DONE]"));
        assert!(!text.contains("\"finish_reason\":\"stop\""));
        assert!(trailers.is_none_or(|h| !h.contains_key("x-oxsum-charged-minor")));
        id
    } else {
        let (status, headers, result) =
            super::policy_call(&world, whole_body(), "relay-fault").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(result["error"]["code"], "SETTLEMENT_UNCONFIRMED");
        assert!(!headers.contains_key("x-oxsum-charged-minor"));
        request_id(&headers)
    };
    super::finish_fault_recovery(&world, id, 18).await;
    if stream {
        super::assert_stream_replay(&world, "relay-fault", id, 18).await;
    } else {
        assert_eq!(
            super::policy_call(&world, whole_body(), "relay-fault")
                .await
                .0,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
    assert_eq!(calls(&world), 1);
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn whole_success_waits_for_settlement_and_failed_closure_recovers() {
    settlement_failure(false).await;
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn sse_success_waits_for_settlement_and_failed_closure_recovers() {
    settlement_failure(true).await;
}

#[path = "operations_processor.rs"]
mod processor;
