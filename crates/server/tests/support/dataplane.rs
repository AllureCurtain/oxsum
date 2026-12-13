//! Test-only HTTP entry adapter to the real pinned data plane and production ExtProc.
//! Financial tests retain their in-process control-plane API while paid POSTs cross
//! the same compiler, proxy and processor as deployment. No billing is implemented here.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::Response;
use futures_util::StreamExt;
use oxsum_core::{Db, SecretKey};
use oxsum_server::gateway_config::{
    FileGatewayConfigSync, GatewayConfigCompiler, GatewayConfigSync, SyncOutcome,
};
use oxsum_server::processor::Processor;
use oxsum_server::{Config, FinancialRuntime};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "IntegrationFixtureProcessorSecret1234567890";

struct Shared {
    db: Db,
    config: Config,
    runtime: FinancialRuntime,
    running: Mutex<Option<Arc<Running>>>,
}
/// Owned real gateway process and processor for a separate inference listener.
pub struct Running {
    child: std::sync::Mutex<Child>,
    directory: PathBuf,
    compiler: GatewayConfigCompiler,
    sync: Mutex<FileGatewayConfigSync>,
    base: String,
    shutdown: CancellationToken,
    task: tokio::task::JoinHandle<Result<(), tonic::transport::Error>>,
}
impl Running {
    /// Public inference origin, separate from the management router.
    pub fn base(&self) -> &str {
        &self.base
    }
}

/// Start the actual data plane without attaching a forwarding middleware.
pub async fn start(db: Db, config: Config, runtime: FinancialRuntime) -> Arc<Running> {
    Shared {
        db,
        config,
        runtime,
        running: Mutex::new(None),
    }
    .running()
    .await
}

impl Drop for Running {
    fn drop(&mut self) {
        self.shutdown.cancel();
        self.task.abort();
        let child = self.child.get_mut().unwrap();
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}
impl Shared {
    async fn running(&self) -> Arc<Running> {
        let mut slot = self.running.lock().await;
        if let Some(running) = slot.as_ref() {
            let config = running
                .compiler
                .compile(&self.db.gateway_config_snapshot().await.unwrap())
                .unwrap();
            let outcome = running.sync.lock().await.sync(&config).await.unwrap();
            if outcome == SyncOutcome::Published {
                tokio::time::sleep(Duration::from_millis(350)).await;
            }
            return running.clone();
        }
        let binary = std::env::var_os("OXSUM_AGENTGATEWAY_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../../agentgateway-tools/agentgateway")
            });
        assert!(
            binary.is_file(),
            "install the pinned Agentgateway for integration tests: python3 scripts/agentgateway.py install"
        );
        let directory =
            std::env::temp_dir().join(format!("oxsum-financial-fixture-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let processor_address = listener.local_addr().unwrap();
        let listeners = [
            TcpListener::bind("127.0.0.1:0").await.unwrap(),
            TcpListener::bind("127.0.0.1:0").await.unwrap(),
            TcpListener::bind("127.0.0.1:0").await.unwrap(),
        ];
        let public = listeners[0].local_addr().unwrap();
        let internal = listeners[1].local_addr().unwrap();
        let stats = listeners[2].local_addr().unwrap();
        let compiler = GatewayConfigCompiler::try_new(
            public,
            processor_address,
            TOKEN,
            self.config
                .secret()
                .cloned()
                .unwrap_or_else(|| SecretKey::from_bytes([0; 32])),
        )
        .unwrap()
        .with_internal_listener(internal)
        .unwrap()
        .with_stats_listener(stats)
        .unwrap();
        let path = directory.join("config.json");
        let sync = FileGatewayConfigSync::try_new(&binary, &path)
            .await
            .unwrap();
        sync.sync(
            &compiler
                .compile(&self.db.gateway_config_snapshot().await.unwrap())
                .unwrap(),
        )
        .await
        .unwrap();
        let shutdown = CancellationToken::new();
        let task = tokio::spawn(
            Processor::try_new(processor_address, TOKEN)
                .unwrap()
                .serve_with_runtime(
                    listener,
                    self.runtime.clone(),
                    shutdown.clone().cancelled_owned(),
                ),
        );
        let log = std::fs::File::create(directory.join("proxy.log")).unwrap();
        drop(listeners);
        let child = Command::new(binary)
            .arg("-f")
            .arg(&path)
            .env_clear()
            .env("RUST_LOG", "error")
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap();
        let running = Arc::new(Running {
            child: std::sync::Mutex::new(child),
            directory,
            compiler,
            sync: Mutex::new(sync),
            base: format!("http://{public}"),
            shutdown,
            task,
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if tokio::net::TcpStream::connect(public).await.is_ok() {
                    break;
                }
                assert!(
                    running.child.lock().unwrap().try_wait().unwrap().is_none(),
                    "Agentgateway fixture exited"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        *slot = Some(running.clone());
        running
    }
}
pub(super) fn attach(router: Router, db: Db, config: Config, runtime: FinancialRuntime) -> Router {
    router.layer(middleware::from_fn_with_state(
        Arc::new(Shared {
            db,
            config,
            runtime,
            running: Mutex::new(None),
        }),
        forward,
    ))
}
async fn forward(State(state): State<Arc<Shared>>, request: Request, next: Next) -> Response {
    if request.uri().path().starts_with("/v1/tasks")
        || request.method() != axum::http::Method::POST
        || !(request.uri().path().starts_with("/v1/")
            || request.uri().path().starts_with("/v1beta/"))
    {
        return next.run(request).await;
    }
    let running = state.running().await;
    let (head, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, 20 * 1024 * 1024).await.unwrap();
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .request(
            head.method,
            format!("{}{}", running.base, head.uri.path_and_query().unwrap()),
        )
        .headers(head.headers)
        .body(bytes)
        .send()
        .await
        .unwrap();
    let mut builder = Response::builder().status(response.status());
    *builder.headers_mut().unwrap() = response.headers().clone();
    builder
        .body(Body::from_stream(async_stream::stream! {
            let _guard=running;
            let mut stream=response.bytes_stream();
            while let Some(bytes)=stream.next().await {yield bytes;}
        }))
        .unwrap()
}
