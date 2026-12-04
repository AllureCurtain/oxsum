//! Direct-client conformance with the real pinned proxy and production financial route.
use std::net::SocketAddr;
use std::time::Duration;

#[allow(deprecated)]
use oxsum_server::legacy_processor::Processor;
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use super::super::{self as operations, StreamAnswer, StreamEnd, World};
use super::{Relay, calls, request_id, whole_body};

const CONFIG: &str = include_str!("../../../../examples/agentgateway/processor.json");

struct External {
    relay: Relay,
    worker: JoinHandle<Result<(), tonic::transport::Error>>,
    client: reqwest::Client,
    address: SocketAddr,
}

impl External {
    async fn start(world: &World, valid_auth: bool) -> Self {
        let secret = uuid::Uuid::new_v4().simple().to_string();
        let upstream: SocketAddr = world
            .upstream_base
            .strip_prefix("http://")
            .unwrap()
            .parse()
            .unwrap();
        let processor =
            Processor::try_new("127.0.0.1:0".parse().unwrap(), upstream, &secret).unwrap();
        let listener = processor.bind().await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut config: Value = serde_json::from_str(CONFIG).unwrap();
        let ext = &mut config["routes"][0]["policies"]["extProc"];
        ext["host"] = json!(address.to_string());
        if valid_auth {
            ext["metadataContext"]["agentgateway.dev.grpc_initial_metadata"]["x-oxsum-processor-token"] =
                json!(format!("'{secret}'"));
        }
        let worker =
            tokio::spawn(processor.serve(listener, world.app.clone(), std::future::pending()));
        let relay = Relay::start(world, config).await;
        *world.script.admission_probe.lock().unwrap() =
            Some((world.pool.clone(), world.organization_id));
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap();
        Self {
            relay,
            worker,
            address,
            client,
        }
    }
    fn post(&self, key: &str, id: &str) -> reqwest::RequestBuilder {
        self.client
            .post(format!("{}/v1/chat/completions", self.relay.base_url))
            .bearer_auth(key)
            .header("idempotency-key", id)
    }
}
impl Drop for External {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

async fn world(funding: i64) -> World {
    let url = oxsum_testkit::suite_db_url("external_chat")
        .expect("processor conformance needs PostgreSQL");
    let world = operations::world(&url, funding).await;
    operations::enable_provider_stream_policy(&world).await;
    world
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn whole_replay_and_stream_confirm_actual_charges() {
    let world = world(10000).await;
    let external = External::start(&world, true).await;
    let call = || external.post(&world.key, "whole").json(&whole_body());
    let response = call().send().await.unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "{} {:?}",
        external.relay.log(),
        response.text().await
    );
    let id = request_id(response.headers());
    assert_eq!(response.headers()["x-oxsum-charged-minor"], "18");
    assert_eq!(
        response.json::<Value>().await.unwrap()["usage"]["total_tokens"],
        18
    );
    operations::closed_stream_receipt(&world, id, 18).await;
    assert_eq!(request_id(call().send().await.unwrap().headers()), id);
    let mut conflict = whole_body();
    conflict["max_tokens"] = json!(33);
    assert_eq!(
        external
            .post(&world.key, "whole")
            .json(&conflict)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    {
        let seen = world.script.chat_headers.lock().unwrap();
        assert_eq!(seen[0]["authorization"], "Bearer upstream-secret");
        assert!(!seen[0].contains_key("idempotency-key"));
    }
    *world.script.chat_stream.lock().unwrap() = Some(StreamAnswer {
        chunks: operations::provider_sse_frames(Some(operations::provider_final_usage()), true)
            .concat()
            .chunks(11)
            .map(<[u8]>::to_vec)
            .collect(),
        end: StreamEnd::Pending,
    });
    let mut body = whole_body();
    body["stream"] = json!(true);
    let response = external
        .post(&world.key, "stream")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let id = request_id(response.headers());
    let text = response.text().await.unwrap();
    assert!(text.contains("你好"), "{text}");
    assert_eq!(text.matches("[DONE]").count(), 1, "{text}");
    operations::closed_stream_receipt(&world, id, 18).await;
    assert_eq!(calls(&world), 2);
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn refused_calls_and_processor_loss_leave_supplier_idle() {
    let world = world(0).await;
    let external = External::start(&world, true).await;
    assert_eq!(
        external
            .post(&world.key, "unfunded")
            .json(&whole_body())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::PAYMENT_REQUIRED
    );
    assert_eq!(
        external
            .post("invalid", "invalid")
            .json(&whole_body())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        external
            .post(&world.key, "large")
            .body(vec![0; 2 * 1024 * 1024 + 1])
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    // Aborting the accept loop leaves existing HTTP/2 connections alive.
    // Start a fresh proxy after the listener closes to model an unavailable processor.
    let address = external.address;
    external.worker.abort();
    tokio::time::timeout(Duration::from_secs(5), async {
        while tokio::net::TcpStream::connect(address).await.is_ok() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let mut config: Value = serde_json::from_str(CONFIG).unwrap();
    config["routes"][0]["policies"]["extProc"]["host"] = json!(address.to_string());
    let stopped = Relay::start(&world, config).await;
    let response = external
        .client
        .post(format!("{}/v1/chat/completions", stopped.base_url))
        .bearer_auth(&world.key)
        .json(&whole_body())
        .send()
        .await
        .unwrap();
    assert!(
        response.status().is_server_error(),
        "{:?} {}",
        response.status(),
        stopped.log()
    );
    let denied = External::start(&world, false).await;
    let response = denied
        .post(&world.key, "auth")
        .json(&whole_body())
        .send()
        .await
        .unwrap();
    assert!(
        response.status().is_server_error(),
        "{:?} {}",
        response.status(),
        denied.relay.log()
    );
    assert_eq!(calls(&world), 0);
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn whole_failures_and_unknown_usage_preserve_charge_facts() {
    let world = world(10_000).await;
    let external = External::start(&world, true).await;
    *world.script.chat.lock().unwrap() = Some((
        200,
        json!({"id":"chatcmpl-test","object":"chat.completion","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}]}),
    ));
    let response = external
        .post(&world.key, "unknown")
        .json(&whole_body())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let receipt =
        operations::closed_stream_receipt(&world, request_id(response.headers()), 0).await;
    assert!(receipt["recovery"]["observed"]["input"].is_null());
    *world.script.chat.lock().unwrap() = Some((503, json!({"error":{"message":"unavailable"}})));
    let response = external
        .post(&world.key, "503")
        .json(&whole_body())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    operations::closed_stream_receipt(&world, request_id(response.headers()), 0).await;
    assert_eq!(calls(&world), 2);
}

async fn combined(
    world: &World,
    limits: Option<(Duration, Duration)>,
) -> (String, crate::comparison::Running) {
    use oxsum_core::{ProviderDestinationPolicy, ProviderNetwork, SecretKey};
    use oxsum_server::{Config, Signup};
    let comparison = crate::comparison::Comparison::with_profile(
        &world.upstream_base,
        None,
        "combined".to_owned(),
    );
    let secret = SecretKey::from_bytes([7; 32]);
    world
        .db
        .set_channel_pool_policy(
            &world.chat_channel,
            &comparison.supplier(false),
            Some(&["upstream-secret".to_owned()]),
            "openai",
            &secret,
            Some(&ProviderDestinationPolicy {
                network: ProviderNetwork::Internal,
                allowed_ips: vec![std::net::Ipv4Addr::LOCALHOST.into()],
            }),
        )
        .await
        .unwrap();
    *world.script.admission_probe.lock().unwrap() =
        Some((world.pool.clone(), world.organization_id));
    let config = comparison.config(Config::new(Signup::Open, None).with_secret(secret));
    comparison
        .listen_with_deadlines(oxsum_server::app(world.db.clone(), config), limits)
        .await
}

async fn deadline_stream(
    frames: usize,
    gap: Duration,
    limits: Option<(Duration, Duration)>,
    success: bool,
) {
    let world = world(10_000).await;
    let (base, _guard) = combined(&world, limits).await;
    let mut chunks = vec![operations::provider_sse_frames(None, false)[0].clone(); frames];
    chunks.extend(operations::provider_sse_frames(
        Some(operations::provider_final_usage()),
        true,
    ));
    world
        .script
        .frame_delay_ms
        .store(gap.as_millis() as u64, std::sync::atomic::Ordering::Relaxed);
    *world.script.chat_stream.lock().unwrap() = Some(StreamAnswer {
        chunks,
        end: StreamEnd::Pending,
    });
    let start = std::time::Instant::now();
    let mut response = reqwest::Client::new()
        .post(format!("{base}/v1/chat/completions"))
        .bearer_auth(&world.key)
        .header("idempotency-key", "deadlines")
        .timeout(if success {
            Duration::from_secs(350)
        } else {
            Duration::from_secs(10)
        })
        .json(&operations::provider_stream_body())
        .send()
        .await
        .unwrap();
    let id = request_id(response.headers());
    assert_eq!(response.status(), StatusCode::OK);
    let mut text = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(data)) => text.extend_from_slice(&data),
            Ok(None) => break,
            Err(error) => {
                assert!(!success && !error.is_timeout(), "{error}");
                break;
            }
        }
    }
    let text = String::from_utf8(text).unwrap();
    let elapsed = start.elapsed();
    if success {
        assert!(elapsed > Duration::from_secs(300));
        assert_eq!(text.matches("你好").count(), frames + 1);
        assert_eq!(text.matches("[DONE]").count(), 1);
    } else {
        let (idle, total) = limits.unwrap();
        let expected = if gap > idle { idle } else { total };
        assert!(
            elapsed >= expected && elapsed < expected + Duration::from_secs(2),
            "{elapsed:?}"
        );
        assert!(
            text.contains("你好")
                && !text.contains("[DONE]")
                && !text.contains("\"finish_reason\":\"stop\""),
            "{text}"
        );
        if gap < idle {
            assert!(text.matches("你好").count() >= 3);
        }
    }
    operations::closed_stream_receipt(&world, id, if success { 18 } else { 0 }).await;
    assert_eq!(calls(&world), 1);
}

#[tokio::test]
#[ignore = "real-time regression for the former 300-second limit, requires pinned Agentgateway"]
async fn an_active_stream_crosses_five_minutes() {
    deadline_stream(59, Duration::from_secs(5), None, true).await;
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway"]
async fn stalled_supplier_hits_idle_before_total() {
    deadline_stream(
        10,
        Duration::from_secs(5),
        Some((Duration::from_secs(1), Duration::from_secs(6))),
        false,
    )
    .await;
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway"]
async fn active_supplier_stops_at_total_deadline() {
    deadline_stream(
        100,
        Duration::from_millis(150),
        Some((Duration::from_secs(1), Duration::from_secs(3))),
        false,
    )
    .await;
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway"]
async fn paced_whole_retry_extends_idle_under_one_hold() {
    let url = oxsum_testkit::suite_db_url("paced_retry").unwrap();
    let world = operations::world(&url, 10_000).await;
    let (base, _guard) = combined(
        &world,
        Some((Duration::from_secs(1), Duration::from_secs(10))),
    )
    .await;
    world
        .script
        .refuse_next
        .store(true, std::sync::atomic::Ordering::Relaxed);
    world
        .script
        .frame_delay_ms
        .store(150, std::sync::atomic::Ordering::Relaxed);
    let whole = json!({"choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":11,"completion_tokens":7,"total_tokens":18}});
    *world.script.chat_stream.lock().unwrap() = Some(StreamAnswer {
        chunks: whole
            .to_string()
            .as_bytes()
            .chunks(12)
            .map(<[u8]>::to_vec)
            .collect(),
        end: StreamEnd::Eof,
    });
    let start = std::time::Instant::now();
    let response = reqwest::Client::new()
        .post(format!("{base}/v1/chat/completions"))
        .bearer_auth(&world.key)
        .timeout(Duration::from_secs(12))
        .json(&whole_body())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-oxsum-charged-minor"], "18");
    let id = request_id(response.headers());
    assert_eq!(
        response.json::<Value>().await.unwrap()["usage"]["total_tokens"],
        18
    );
    assert!(start.elapsed() > Duration::from_secs(1));
    assert_eq!(calls(&world), 2);
    let attempts: i64 =
        sqlx::query_scalar("SELECT count(*) FROM oxsum.request_attempts WHERE operation_id=$1")
            .bind(id)
            .fetch_one(&world.pool)
            .await
            .unwrap();
    assert_eq!(attempts, 2);
    let (rows, charged): (i64, i64) = sqlx::query_as(
        "SELECT count(*), sum(charged_minor)::bigint FROM oxsum.usage_records WHERE request_id=$1",
    )
    .bind(id.to_string())
    .fetch_one(&world.pool)
    .await
    .unwrap();
    assert_eq!((rows, charged), (1, 18));
    assert_eq!(world.db.open_hold_count().await.unwrap(), 0);
}

#[tokio::test]
#[ignore = "waits through a real operation lease with pinned Agentgateway"]
async fn slow_retry_keeps_its_hold_during_a_recovery_pass() {
    let url = oxsum_testkit::suite_db_url("leased_retry").unwrap();
    let world = operations::world(&url, 10_000).await;
    let (base, _guard) = combined(&world, None).await;
    world
        .script
        .refuse_next
        .store(true, std::sync::atomic::Ordering::Relaxed);
    world
        .script
        .chat_delay_ms
        .store(38_000, std::sync::atomic::Ordering::Relaxed);
    let request = reqwest::Client::new()
        .post(format!("{base}/v1/chat/completions"))
        .bearer_auth(&world.key)
        .timeout(Duration::from_secs(100))
        .json(&whole_body());
    let pending = tokio::spawn(request.send());
    tokio::time::timeout(Duration::from_secs(10), async {
        while calls(&world) == 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_secs(62)).await;
    assert_eq!(calls(&world), 2);
    let now = time::OffsetDateTime::now_utc();
    let pass = oxsum_core::sweep_stale_holds(
        &world.db,
        &oxsum_core::Tenants::new(world.pool.clone()),
        now - time::Duration::minutes(30),
        now.date(),
    )
    .await
    .unwrap();
    assert_eq!(
        pass.resolved, 0,
        "the live retry still owns the original hold"
    );
    assert_eq!(world.db.open_hold_count().await.unwrap(), 1);
    let response = pending.await.unwrap().unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-oxsum-charged-minor"], "18");
    assert_eq!(
        response.json::<Value>().await.unwrap()["usage"]["total_tokens"],
        18
    );
    assert_eq!(calls(&world), 2);
    assert_eq!(world.db.open_hold_count().await.unwrap(), 0);
}

async fn closure_fault(stream: bool) {
    let world = operations::settlement_fault_world(
        if stream {
            "ext_stream_fault"
        } else {
            "ext_whole_fault"
        },
        stream,
        false,
    )
    .await;
    let external = External::start(&world, true).await;
    let mut body = whole_body();
    if stream {
        body["stream"] = json!(true);
        *world.script.chat_stream.lock().unwrap() = Some(StreamAnswer {
            chunks: operations::provider_sse_frames(Some(operations::provider_final_usage()), true),
            end: StreamEnd::Pending,
        });
    }
    let response = external
        .post(&world.key, "closure")
        .json(&body)
        .send()
        .await
        .unwrap();
    let id = request_id(response.headers());
    assert_eq!(
        response.status(),
        if stream {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        }
    );
    let body = response.text().await.unwrap();
    assert!(body.contains("SETTLEMENT_UNCONFIRMED"), "{body}");
    assert!(!body.contains("[DONE]") && !body.contains("\"finish_reason\":\"stop\""));
    operations::finish_fault_recovery(&world, id, 18).await;
    assert_eq!(calls(&world), 1);
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn failed_whole_settlement_recovers() {
    closure_fault(false).await;
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn failed_stream_settlement_recovers() {
    closure_fault(true).await;
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn client_drop_after_durable_usage_closes_once() {
    let world = world(10_000).await;
    let external = External::start(&world, true).await;
    *world.script.chat_stream.lock().unwrap() = Some(StreamAnswer {
        chunks: operations::provider_sse_frames(Some(operations::provider_final_usage()), false),
        end: StreamEnd::Pending,
    });
    let mut body = whole_body();
    body["stream"] = json!(true);
    let mut response = external
        .post(&world.key, "cancel")
        .json(&body)
        .send()
        .await
        .unwrap();
    let id = request_id(response.headers());
    assert!(!String::from_utf8_lossy(&response.chunk().await.unwrap().unwrap()).contains("[DONE]"));
    tokio::time::timeout(Duration::from_secs(10),async {
        loop {
            let ready:bool=sqlx::query_scalar("SELECT (observed->>'input') IS NOT NULL FROM oxsum.usage_recovery WHERE operation_id=$1").bind(id).fetch_one(&world.pool).await.unwrap();
            if ready { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    drop(response);
    operations::closed_stream_receipt(&world, id, 18).await;
    assert_eq!(calls(&world), 1);
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test"]
async fn documented_python_supplier_serves_whole_and_streamed_requests() {
    use oxsum_core::{ProviderDestinationPolicy, ProviderNetwork, SecretKey};
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    let mut world = world(10_000).await;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/agentgateway/mock-provider.py");
    let mut child = Command::new("python3")
        .arg(path)
        .args(["--port", "0"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut address = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    // Reuse the fixture's child guard even when an assertion unwinds.
    let _guard = FixtureChild(child);
    world.upstream_base = address.trim().to_owned();
    world
        .db
        .set_channel_pool_policy(
            &world.chat_channel,
            &world.upstream_base,
            Some(&["fixture-key".to_owned()]),
            "openai",
            &SecretKey::from_bytes([7; 32]),
            Some(&ProviderDestinationPolicy {
                network: ProviderNetwork::Internal,
                allowed_ips: vec![std::net::Ipv4Addr::LOCALHOST.into()],
            }),
        )
        .await
        .unwrap();
    let external = External::start(&world, true).await;
    for stream in [false, true] {
        let mut body = whole_body();
        body["stream"] = json!(stream);
        let response = external
            .post(&world.key, &format!("python-{stream}"))
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let text = response.text().await.unwrap();
        assert_eq!(status, StatusCode::OK, "{text}");
        assert!(text.contains("Hello from the fixture."), "{text}");
        assert_eq!(text.contains("[DONE]"), stream, "{text}");
        operations::closed_stream_receipt(&world, request_id(&headers), 18).await;
    }
}

struct FixtureChild(std::process::Child);

impl Drop for FixtureChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Exercise the same Rig client assertions through the actual external proxy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the pinned proxy, built Rig client and PostgreSQL"]
async fn rig_client_through_external_processor() {
    let world = world(10_000).await;
    let external = External::start(&world, true).await;
    let endpoint = format!("{}/v1", external.relay.base_url);
    operations::assert_rig_billed_calls(&world, &endpoint).await;
}
