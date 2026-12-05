//! Shared HTTP fixture wrapper; paid requests use support's real data plane.
use axum::Router;
use oxsum_server::Config;
use tokio::net::TcpListener;

pub(super) struct Comparison {
    primary: String,
    secondary: Option<String>,
}
impl Comparison {
    pub(super) fn new(primary: &str, secondary: Option<&str>) -> Self {
        Self {
            primary: primary.into(),
            secondary: secondary.map(str::to_owned),
        }
    }
    pub(super) fn config(&self, config: Config) -> Config {
        config
    }
    pub(super) fn supplier(&self, secondary: bool) -> String {
        if secondary {
            self.secondary.clone().unwrap()
        } else {
            self.primary.clone()
        }
    }
    pub(super) async fn ingress(self, app: Router) -> Router {
        app
    }
    pub(super) async fn listen(self, app: Router) -> (String, Running) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (base, Running { server })
    }
}
pub(super) struct Running {
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Running {
    fn drop(&mut self) {
        self.server.abort();
    }
}
