//! Run the same database-backed scenarios over loopback HTTP on all evaluation profiles.
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::middleware::{self, Next};
use oxsum_server::Config;
use oxsum_server::processor::Processor;
use serde_json::{Value, json};
use tokio::net::TcpListener;

use crate::operations::agentgateway::Relay;

const CONFIG: &str = include_str!("../../../../examples/agentgateway/comparison.json");

/// Prepared endpoints for one fixture. Reserving ports also separates concurrent worlds.
pub(super) struct Comparison {
    profile: String,
    egress: Option<std::net::TcpListener>,
    primary: reqwest::Url,
    secondary: Option<reqwest::Url>,
}

impl Comparison {
    pub(super) fn new(primary: &str, secondary: Option<&str>) -> Self {
        Self::with_profile(
            primary,
            secondary,
            std::env::var("OXSUM_COMPARISON_CASE").unwrap_or_default(),
        )
    }

    pub(super) fn with_profile(primary: &str, secondary: Option<&str>, profile: String) -> Self {
        assert!(matches!(
            profile.as_str(),
            "" | "native" | "rig" | "agentgateway" | "combined"
        ));
        let egress = matches!(profile.as_str(), "agentgateway" | "combined")
            .then(|| std::net::TcpListener::bind("127.0.0.1:0").unwrap());
        Self {
            profile,
            egress,
            primary: primary.parse().unwrap(),
            secondary: secondary.map(|s| s.parse().unwrap()),
        }
    }

    pub(super) fn config(&self, config: Config) -> Config {
        if matches!(self.profile.as_str(), "rig" | "combined") {
            config.with_rig_adapter()
        } else {
            config
        }
    }

    pub(super) fn supplier(&self, secondary: bool) -> String {
        let (label, url) = if secondary {
            ("secondary", self.secondary.as_ref().unwrap())
        } else {
            ("primary", &self.primary)
        };
        if let Some(listener) = &self.egress {
            format!(
                "http://{}/{label}{}",
                listener.local_addr().unwrap(),
                url.path().trim_end_matches('/')
            )
        } else {
            url.as_str().trim_end_matches('/').to_owned()
        }
    }

    pub(super) async fn ingress(self, app: Router) -> Router {
        if self.profile.is_empty() {
            return app;
        }
        let (base, running) = self.listen(app.clone()).await;
        let running = Arc::new(running);
        Self::over_http(app, base, running)
    }

    /// Bind the test client directly to the profile's public HTTP listener.
    pub(super) async fn listen(self, app: Router) -> (String, Running) {
        self.listen_with_deadlines(app, None).await
    }

    pub(super) async fn listen_with_deadlines(
        self,
        app: Router,
        limits: Option<(Duration, Duration)>,
    ) -> (String, Running) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let origin = app.clone();
        let server = tokio::spawn(async move { axum::serve(listener, origin).await.unwrap() });
        let mut worker = None;
        let mut proxy = None;
        let mut base = format!("http://{address}");
        if let Some(egress) = self.egress {
            let relay = egress.local_addr().unwrap();
            let token = uuid::Uuid::new_v4().simple().to_string();
            let processor = Processor::try_new("127.0.0.1:0".parse().unwrap(), relay, &token)
                .unwrap()
                .with_relay_routes();
            let processor = match limits {
                Some((idle, total)) => processor.with_deadlines(idle, total).unwrap(),
                None => processor,
            };
            let listener = processor.bind().await.unwrap();
            let mut cfg: Value = serde_json::from_str(CONFIG).unwrap();
            cfg["gateways"]["egress"]["port"] = json!(relay.port());
            cfg["routes"][0]["backends"][0]["host"] = json!(relay.to_string());
            let ext = &mut cfg["routes"][0]["policies"]["extProc"];
            ext["host"] = json!(listener.local_addr().unwrap().to_string());
            ext["metadataContext"]["agentgateway.dev.grpc_initial_metadata"]["x-oxsum-processor-token"] =
                json!(format!("'{token}'"));
            cfg["routes"][1]["backends"][0]["host"] = json!(address.to_string());
            cfg["routes"][4]["backends"][0]["host"] = json!(address.to_string());
            cfg["routes"][2]["backends"][0]["host"] = json!(socket(&self.primary).to_string());
            if let Some(url) = self.secondary {
                cfg["routes"][3]["backends"][0]["host"] = json!(socket(&url).to_string());
            } else {
                cfg["routes"].as_array_mut().unwrap().remove(3);
            }
            worker = Some(tokio::spawn(processor.serve(
                listener,
                app.clone(),
                std::future::pending(),
            )));
            drop(egress);
            let relay = Relay::configured(cfg).await;
            base = relay.base_url.clone();
            proxy = Some(relay);
        }
        let running = Running {
            http_base: format!("http://{address}"),
            _proxy: proxy,
            server,
            worker,
        };
        (base, running)
    }

    fn over_http(app: Router, base: String, running: Arc<Running>) -> Router {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(25))
            .build()
            .unwrap();
        app.layer(middleware::from_fn(move |request: Request, next: Next| {
            let client = client.clone();
            let base = base.clone();
            let running = running.clone();
            async move {
                let _guard = running;
                let uri = request.uri();
                if !uri.path().starts_with("/v1/")
                    && !uri.path().starts_with("/v1beta/")
                    && uri.path() != "/api/v1/charge-receipt"
                {
                    return next.run(request).await;
                }
                let path = uri.path_and_query().unwrap().as_str().to_owned();
                let (head, body) = request.into_parts();
                let mut call = client
                    .request(head.method, format!("{base}{path}"))
                    .headers(head.headers);
                let bytes = axum::body::to_bytes(body, 32 * 1024 * 1024).await.unwrap();
                if !bytes.is_empty() {
                    call = call.body(bytes);
                }
                let response = call.send().await.unwrap();
                let response: axum::http::Response<reqwest::Body> = response.into();
                response.map(Body::new)
            }
        }))
    }
}

fn socket(url: &reqwest::Url) -> SocketAddr {
    SocketAddr::new(
        url.host_str().unwrap().parse().unwrap(),
        url.port_or_known_default().unwrap(),
    )
}

pub(super) struct Running {
    pub(super) http_base: String,
    _proxy: Option<Relay>,
    server: tokio::task::JoinHandle<()>,
    worker: Option<tokio::task::JoinHandle<Result<(), tonic::transport::Error>>>,
}
impl Drop for Running {
    fn drop(&mut self) {
        self.server.abort();
        if let Some(worker) = &self.worker {
            worker.abort();
        }
    }
}
