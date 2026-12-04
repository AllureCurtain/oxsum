//! Synthetic ExtProc and supplier fixtures; no financial behavior is implemented here.

use std::fs;
use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use axum::{Json, Router};
use envoy_types::pb::envoy::service::ext_proc::v3 as proto;
use envoy_types::pb::envoy::service::ext_proc::v3::external_processor_server::{
    ExternalProcessor, ExternalProcessorServer,
};
use envoy_types::pb::envoy::service::ext_proc::v3::processing_request::Request as Input;
use envoy_types::pb::envoy::service::ext_proc::v3::processing_response::Response as Output;
use futures_util::StreamExt as _;
use oxsum_server::gateway_config::{FileGatewayConfigSync, GatewayConfigWorker};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{Notify, mpsc};
use tokio_stream::wrappers::{ReceiverStream, TcpListenerStream};
use tokio_util::sync::CancellationToken;
use tonic::{Request, Status, Streaming};

use super::{PrivateDirectory, TOKEN};

#[derive(Clone, Default)]
struct Probe {
    db: Option<oxsum_core::Db>,
    calls: Arc<AtomicUsize>,
    headers: Arc<Mutex<Vec<String>>>,
    bodies: Arc<Mutex<Vec<Value>>>,
}
#[tonic::async_trait]
impl ExternalProcessor for Probe {
    type ProcessStream = ReceiverStream<Result<proto::ProcessingResponse, Status>>;
    async fn process(
        &self,
        request: Request<Streaming<proto::ProcessingRequest>>,
    ) -> Result<tonic::Response<Self::ProcessStream>, Status> {
        if request
            .metadata()
            .get("x-oxsum-processor-token")
            .and_then(|v| v.to_str().ok())
            != Some(TOKEN)
        {
            return Err(Status::unauthenticated(
                "synthetic probe authentication failed",
            ));
        }
        self.calls.fetch_add(1, Ordering::SeqCst);
        let probe = self.clone();
        let mut input = request.into_inner();
        let (tx, rx) = mpsc::channel(4);
        tokio::spawn(async move {
            while let Ok(Some(frame)) = input.message().await {
                let response = match frame.request.unwrap() {
                    Input::RequestHeaders(_) => Output::RequestHeaders(proto::HeadersResponse {
                        response: Some(proto::CommonResponse {
                            header_mutation: Some(proto::HeaderMutation {
                                remove_headers: vec![
                                    "authorization".into(),
                                    "x-api-key".into(),
                                    "x-oxsum-backend".into(),
                                ],
                                ..Default::default()
                            }),
                            ..Default::default()
                        }),
                    }),
                    Input::RequestBody(body) => {
                        probe
                            .bodies
                            .lock()
                            .unwrap()
                            .push(serde_json::from_slice(&body.body).unwrap());
                        Output::RequestBody(proto::BodyResponse {
                            response: Some(proto::CommonResponse {
                                header_mutation: if let Some(db) = &probe.db {
                                    let snapshot = db.gateway_config_snapshot().await.unwrap();
                                    let config: Value = serde_json::from_slice(
                                        super::default_compiler()
                                            .compile(&snapshot)
                                            .unwrap()
                                            .as_bytes(),
                                    )
                                    .unwrap();
                                    let grants: String = config["llm"]["models"]
                                        .as_array()
                                        .unwrap()
                                        .iter()
                                        .map(|m| {
                                            m["authorization"]["rules"][0]["allow"]
                                                .as_str()
                                                .unwrap()
                                                .split('\'')
                                                .nth(3)
                                                .unwrap()
                                                .to_owned()
                                        })
                                        .collect();
                                    Some(proto::HeaderMutation { set_headers: vec![envoy_types::pb::envoy::config::core::v3::HeaderValueOption {
                                        header: Some(envoy_types::pb::envoy::config::core::v3::HeaderValue { key: "x-oxsum-admitted-routes".into(), raw_value: grants.into_bytes(), ..Default::default() }), ..Default::default()
                                    }, envoy_types::pb::envoy::config::core::v3::HeaderValueOption {
                                        header: Some(envoy_types::pb::envoy::config::core::v3::HeaderValue { key: "x-oxsum-route-seed".into(), raw_value: b"12345".to_vec(), ..Default::default() }), ..Default::default()
                                    }], ..Default::default() })
                                } else {
                                    None
                                },
                                ..Default::default()
                            }),
                        })
                    }
                    Input::ResponseHeaders(headers) => {
                        let attribution = headers
                            .headers
                            .unwrap()
                            .headers
                            .into_iter()
                            .find(|h| h.key == "x-oxsum-backend")
                            .map(|h| {
                                if h.raw_value.is_empty() {
                                    h.value
                                } else {
                                    String::from_utf8(h.raw_value).unwrap()
                                }
                            });
                        if let Some(value) = attribution {
                            probe.headers.lock().unwrap().push(value);
                        }
                        Output::ResponseHeaders(proto::HeadersResponse {
                            response: Some(proto::CommonResponse {
                                header_mutation: Some(proto::HeaderMutation {
                                    remove_headers: vec!["x-oxsum-backend".into()],
                                    ..Default::default()
                                }),
                                ..Default::default()
                            }),
                        })
                    }
                    Input::ResponseBody(body) => Output::ResponseBody(proto::BodyResponse {
                        response: Some(proto::CommonResponse {
                            body_mutation: Some(proto::BodyMutation {
                                mutation: Some(proto::body_mutation::Mutation::StreamedResponse(
                                    proto::StreamedBodyResponse {
                                        body: body.body,
                                        end_of_stream: body.end_of_stream,
                                        ..Default::default()
                                    },
                                )),
                            }),
                            ..Default::default()
                        }),
                    }),
                    Input::RequestTrailers(_) => {
                        Output::RequestTrailers(proto::TrailersResponse::default())
                    }
                    Input::ResponseTrailers(_) => {
                        Output::ResponseTrailers(proto::TrailersResponse::default())
                    }
                };
                if tx
                    .send(Ok(proto::ProcessingResponse {
                        response: Some(response),
                        ..Default::default()
                    }))
                    .await
                    .is_err()
                {
                    return;
                }
            }
            let _ = tx
                .send(Err(Status::cancelled("synthetic probe exchange ended")))
                .await;
        });
        Ok(tonic::Response::new(ReceiverStream::new(rx)))
    }
}

#[derive(Clone, Default)]
struct Supplier {
    release: Arc<Notify>,
    streams: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<(String, String)>>>,
    fail: Arc<AtomicUsize>,
    break_stream: Arc<AtomicUsize>,
}
async fn supply(
    State(state): State<Supplier>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let model = body["model"].as_str().unwrap().to_owned();
    let auth = headers
        .get("authorization")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert!(!headers.contains_key("x-oxsum-backend"));
    state.requests.lock().unwrap().push((model.clone(), auth));
    if state.fail.load(Ordering::SeqCst) > 0 {
        return Response::builder()
            .status(503)
            .body(Body::from("synthetic pre-header refusal"))
            .unwrap();
    }
    if body["stream"] == true {
        state.streams.fetch_add(1, Ordering::SeqCst);
        assert_eq!(body["stream_options"]["include_usage"], true);
        let stream = async_stream::stream! {
            let first=json!({"id":"reload-stream","object":"chat.completion.chunk","model":model,"choices":[{"index":0,"delta":{"role":"assistant","content":"first-before-reload"},"finish_reason":null}]});
            yield Ok::<_,std::io::Error>(Bytes::from(format!("data: {first}\n\n")));
            state.release.notified().await;
            if state.break_stream.load(Ordering::SeqCst)>0 {
                yield Err(std::io::Error::other("synthetic mid-stream failure"));
            } else {
                let final_content=json!({"id":"reload-stream","object":"chat.completion.chunk","model":model,"choices":[{"index":0,"delta":{"content":"last-after-reload"},"finish_reason":"stop"}]});
                let usage=json!({"id":"reload-stream","object":"chat.completion.chunk","model":model,"choices":[],"usage":{"prompt_tokens":7,"completion_tokens":3,"total_tokens":10}});
                yield Ok(Bytes::from(format!("data: {final_content}\n\ndata: {usage}\n\ndata: [DONE]\n\n")));
            }
        };
        Response::builder()
            .header("content-type", "text/event-stream")
            .header("x-oxsum-backend", "spoofed-supplier-header")
            .body(Body::from_stream(stream))
            .unwrap()
    } else {
        assert!(
            body.get("stream_options").is_none(),
            "non-streaming supplier request: {body}"
        );
        let response = json!({"id":"whole","object":"chat.completion","model":model,"choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":7,"completion_tokens":3,"total_tokens":10}});
        Response::builder()
            .header("content-type", "application/json")
            .header("x-oxsum-backend", "spoofed-supplier-header")
            .body(Body::from(response.to_string()))
            .unwrap()
    }
}
pub(super) struct Proxy(Child);
impl Drop for Proxy {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub(super) async fn proxy(directory: &PrivateDirectory) -> Proxy {
    let log = fs::File::create(directory.0.join("agentgateway.log")).unwrap();
    Proxy(
        Command::new(super::binary())
            .args(["-f", directory.config().to_str().unwrap()])
            .env_clear()
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap(),
    )
}
pub(super) async fn spare() -> SocketAddr {
    TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
}
pub(super) fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(25))
        .build()
        .unwrap()
}
pub(super) async fn ready(
    client: &reqwest::Client,
    url: &str,
    proxy: &mut Proxy,
    directory: &PrivateDirectory,
) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Some(status) = proxy.0.try_wait().unwrap() {
                panic!(
                    "proxy exited {status}: {}",
                    fs::read_to_string(directory.0.join("agentgateway.log")).unwrap()
                );
            }
            if client
                .get(format!("{url}/__unmatched"))
                .send()
                .await
                .is_ok()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
}
fn request(stream: bool) -> Value {
    let mut value = json!({"model":"public-model","messages":[{"role":"user","content":"test"}],"max_tokens":32,"stream":stream});
    if stream {
        value["stream_options"] = json!({"include_usage":true});
    }
    value
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn atomic_db_reload_preserves_inflight_sse_and_strips_attribution() {
    let db = super::database().await;
    let supplier = Supplier::default();
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    let supplier_app = Router::new()
        .route("/v1/chat/completions", post(supply))
        .with_state(supplier.clone());
    let supplier_task = tokio::spawn(async move {
        axum::serve(upstream, supplier_app).await.unwrap();
    });
    let grpc = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let processor_addr = grpc.local_addr().unwrap();
    let probe = Probe {
        db: Some(db.clone()),
        ..Probe::default()
    };
    let service = probe.clone();
    let grpc_task = tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(ExternalProcessorServer::new(service))
            .serve_with_incoming(TcpListenerStream::new(grpc))
            .await
            .unwrap();
    });
    super::channel(
        &db,
        "primary",
        &format!("http://{upstream_addr}/v1"),
        "synthetic-initial-key",
    )
    .await;
    let channel_id = db.gateway_config_snapshot().await.unwrap().routes[0].channel_id;
    let listener = spare().await;
    let directory = PrivateDirectory::new();
    let sync = FileGatewayConfigSync::try_new(&super::binary(), &directory.config())
        .await
        .unwrap();
    let worker =
        GatewayConfigWorker::try_new(db.clone(), super::compiler(listener, processor_addr), sync)
            .await
            .unwrap();
    let shutdown = CancellationToken::new();
    let worker_task = tokio::spawn(worker.run(shutdown.clone()));
    let mut gateway = proxy(&directory).await;
    let client = client();
    let url = format!("http://{listener}");
    ready(&client, &url, &mut gateway, &directory).await;
    let response = client
        .post(format!("{url}/v1/chat/completions"))
        .bearer_auth("oxs-customer-must-not-leak")
        .header("x-oxsum-backend", "spoofed-client-header")
        .json(&request(true))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(!response.headers().contains_key("x-oxsum-backend"));
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while !String::from_utf8_lossy(&bytes).contains("first-before-reload") {
        bytes.extend_from_slice(&stream.next().await.unwrap().unwrap());
    }
    assert_eq!(supplier.streams.load(Ordering::SeqCst), 1);
    db.append_price("primary", "supplier-next", super::price(), 100)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE oxsum.model_aliases SET upstream_model='supplier-next' WHERE alias='public-model'",
    )
    .execute(db.pool())
    .await
    .unwrap();
    super::until_config(&directory.config(), |v| {
        v["llm"]["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["params"]["model"] == "supplier-next")
    })
    .await;
    // Prove the running process loaded the replacement, while the old stream is paused.
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let response = client
                .post(format!("{url}/v1/chat/completions"))
                .json(&request(false))
                .send()
                .await
                .unwrap();
            assert!(!response.headers().contains_key("x-oxsum-backend"));
            if response.status() == StatusCode::FORBIDDEN {
                // Admission sees committed grants before the proxy reload acknowledges them.
                // A stale model must be denied without reaching the supplier.
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
            let body: Value = response.json().await.unwrap();
            if body["model"] == "supplier-next" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    supplier.release.notify_one();
    while let Some(chunk) = stream.next().await {
        bytes.extend_from_slice(&chunk.unwrap());
    }
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("first-before-reload"));
    assert!(text.contains("last-after-reload"));
    assert!(text.contains("\"prompt_tokens\":7"));
    assert!(text.contains("\"completion_tokens\":3"));
    assert!(text.contains("[DONE]"));
    assert_eq!(
        supplier.streams.load(Ordering::SeqCst),
        1,
        "the original stream was never retried"
    );
    assert!(
        probe
            .headers
            .lock()
            .unwrap()
            .iter()
            .all(|v| v == &channel_id.to_string())
    );
    assert!(!probe.headers.lock().unwrap().is_empty());
    assert!(
        probe
            .bodies
            .lock()
            .unwrap()
            .iter()
            .all(|b| b["model"] == "public-model"),
        "ExtProc sees the client model before translation"
    );
    assert!(
        supplier
            .requests
            .lock()
            .unwrap()
            .iter()
            .all(|(_, auth)| auth == "Bearer synthetic-initial-key")
    );
    // A failed stream has already produced client content and must never be retried.
    supplier.break_stream.store(1, Ordering::SeqCst);
    let response = client
        .post(format!("{url}/v1/chat/completions"))
        .json(&request(true))
        .send()
        .await
        .unwrap();
    let mut broken = response.bytes_stream();
    let first = broken.next().await.unwrap().unwrap();
    assert!(String::from_utf8_lossy(&first).contains("first-before-reload"));
    supplier.release.notify_one();
    let mut tail = Vec::new();
    while let Some(chunk) = broken.next().await {
        match chunk {
            Ok(chunk) => tail.extend_from_slice(&chunk),
            Err(_) => break,
        }
    }
    assert!(!String::from_utf8_lossy(&tail).contains("[DONE]"));
    assert_eq!(
        supplier.streams.load(Ordering::SeqCst),
        2,
        "mid-stream failure did not dispatch a replacement"
    );
    println!(
        "PASS: DB mutation atomically replaced valid configuration; new requests reached supplier-next; paused supplier-model SSE retained both content chunks, terminal usage 7/3, and DONE; one stream attempt; internal attribution stripped."
    );
    shutdown.cancel();
    worker_task.await.unwrap();
    drop(gateway);
    grpc_task.abort();
    supplier_task.abort();
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn unavailable_processor_refuses_before_supplier_dispatch() {
    let supplier = Supplier::default();
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = upstream.local_addr().unwrap();
    let app = Router::new()
        .route("/v1/chat/completions", post(supply))
        .with_state(supplier.clone());
    let task = tokio::spawn(async move {
        axum::serve(upstream, app).await.unwrap();
    });
    let db = super::database().await;
    super::channel(
        &db,
        "primary",
        &format!("http://{addr}/v1"),
        "synthetic-key",
    )
    .await;
    let listener = spare().await;
    let processor = spare().await;
    let directory = PrivateDirectory::new();
    let sync = FileGatewayConfigSync::try_new(&super::binary(), &directory.config())
        .await
        .unwrap();
    let _worker = GatewayConfigWorker::try_new(db, super::compiler(listener, processor), sync)
        .await
        .unwrap();
    let mut gateway = proxy(&directory).await;
    let client = client();
    let url = format!("http://{listener}");
    ready(&client, &url, &mut gateway, &directory).await;
    let response = client
        .post(format!("{url}/v1/chat/completions"))
        .json(&request(false))
        .send()
        .await
        .unwrap();
    assert!(response.status().is_server_error());
    assert!(!response.headers().contains_key("x-oxsum-backend"));
    assert!(supplier.requests.lock().unwrap().is_empty());
    drop(gateway);
    task.abort();
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn pre_header_refusal_evicts_without_replaying_paid_post() {
    let primary = Supplier::default();
    primary.fail.store(1, Ordering::SeqCst);
    let backup = Supplier::default();
    let mut tasks = Vec::new();
    let mut addresses = Vec::new();
    for state in [primary.clone(), backup.clone()] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        addresses.push(listener.local_addr().unwrap());
        let app = Router::new()
            .route("/v1/chat/completions", post(supply))
            .with_state(state);
        tasks.push(tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        }));
    }
    let db = super::database().await;
    super::channel(
        &db,
        "primary",
        &format!("http://{}/v1", addresses[0]),
        "synthetic-primary-key",
    )
    .await;
    super::channel(
        &db,
        "backup",
        &format!("http://{}/v1", addresses[1]),
        "synthetic-backup-key",
    )
    .await;
    db.delete_alias("backup", "public-model").await.unwrap();
    db.create_alias("backup", "backup-model", "supplier-model")
        .await
        .unwrap();
    db.set_fallbacks("public-model", &["backup-model".into()])
        .await
        .unwrap();
    db.set_gateway_config_policy(&oxsum_core::gateway_config::GatewayConfigPolicy {
        consecutive_failures: 1,
        ..Default::default()
    })
    .await
    .unwrap();
    let winner = db
        .channels()
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.name == "backup")
        .unwrap()
        .id;
    let grpc = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let grpc_addr = grpc.local_addr().unwrap();
    let probe = Probe {
        db: Some(db.clone()),
        ..Probe::default()
    };
    let service = probe.clone();
    let grpc_task = tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(ExternalProcessorServer::new(service))
            .serve_with_incoming(TcpListenerStream::new(grpc))
            .await
            .unwrap();
    });
    let directory = PrivateDirectory::new();
    let listener = spare().await;
    let sync = FileGatewayConfigSync::try_new(&super::binary(), &directory.config())
        .await
        .unwrap();
    let _worker = GatewayConfigWorker::try_new(db, super::compiler(listener, grpc_addr), sync)
        .await
        .unwrap();
    let mut gateway = proxy(&directory).await;
    let client = client();
    let url = format!("http://{listener}");
    ready(&client, &url, &mut gateway, &directory).await;
    let baseline_calls = probe.calls.load(Ordering::SeqCst);
    let response = client
        .post(format!("{url}/v1/chat/completions"))
        .json(&request(false))
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        503,
        "paid POSTs cannot be replayed by the proxy"
    );
    assert!(!response.headers().contains_key("x-oxsum-backend"));
    let _ = response.bytes().await.unwrap();
    assert_eq!(probe.calls.load(Ordering::SeqCst), baseline_calls + 1);
    assert_eq!(primary.requests.lock().unwrap().len(), 1);
    assert_eq!(backup.requests.lock().unwrap().len(), 0);
    tokio::time::sleep(Duration::from_millis(200)).await;
    // Passive eviction keeps the failing priority out of the next request as well.
    let response = client
        .post(format!("{url}/v1/chat/completions"))
        .json(&request(false))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let _: Value = response.json().await.unwrap();
    assert_eq!(primary.requests.lock().unwrap().len(), 1);
    assert_eq!(backup.requests.lock().unwrap().len(), 1);
    assert_eq!(
        probe.headers.lock().unwrap().last(),
        Some(&winner.to_string())
    );
    assert_eq!(probe.calls.load(Ordering::SeqCst), baseline_calls + 2);
    println!(
        "PASS: primary 503 was not replayed; the next client request reached backup 200 with winning channel attribution; one ExtProc exchange per request."
    );
    drop(gateway);
    grpc_task.abort();
    for task in tasks {
        task.abort();
    }
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn consumed_post_with_lost_response_is_not_replayed() {
    use tokio::io::AsyncReadExt as _;
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = upstream.local_addr().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let received = calls.clone();
    let supplier_task = tokio::spawn(async move {
        loop {
            let (mut socket, _) = upstream.accept().await.unwrap();
            let received = received.clone();
            tokio::spawn(async move {
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                loop {
                    let count = socket.read(&mut buffer).await.unwrap();
                    if count == 0 {
                        return;
                    }
                    bytes.extend_from_slice(&buffer[..count]);
                    let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let headers = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
                    let length: usize = headers
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    if bytes.len() >= end + 4 + length {
                        break;
                    }
                }
                received.fetch_add(1, Ordering::SeqCst);
                // The supplier consumed the paid request, then lost the connection
                // without response headers. Its execution outcome is unknowable.
                tokio::time::sleep(Duration::from_millis(50)).await;
                drop(socket);
            });
        }
    });
    let db = super::database().await;
    super::channel(
        &db,
        "primary",
        &format!("http://{addr}/v1"),
        "synthetic-key",
    )
    .await;
    let grpc = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let processor_addr = grpc.local_addr().unwrap();
    let probe = Probe {
        db: Some(db.clone()),
        ..Probe::default()
    };
    let service = probe.clone();
    let grpc_task = tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(ExternalProcessorServer::new(service))
            .serve_with_incoming(TcpListenerStream::new(grpc))
            .await
            .unwrap();
    });
    let directory = PrivateDirectory::new();
    let listener = spare().await;
    let sync = FileGatewayConfigSync::try_new(&super::binary(), &directory.config())
        .await
        .unwrap();
    let _worker = GatewayConfigWorker::try_new(db, super::compiler(listener, processor_addr), sync)
        .await
        .unwrap();
    let mut gateway = proxy(&directory).await;
    let client = client();
    let url = format!("http://{listener}");
    ready(&client, &url, &mut gateway, &directory).await;
    let baseline = probe.calls.load(Ordering::SeqCst);
    let response = client
        .post(format!("{url}/v1/chat/completions"))
        .json(&request(false))
        .send()
        .await
        .unwrap();
    assert!(response.status().is_server_error());
    let _ = response.bytes().await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(probe.calls.load(Ordering::SeqCst), baseline + 1);
    println!(
        "PASS: supplier consumed POST then disconnected before response headers; no replay, one supplier execution and one ExtProc exchange."
    );
    drop(gateway);
    grpc_task.abort();
    supplier_task.abort();
}
