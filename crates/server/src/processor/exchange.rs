//! One admitted supplier POST and its associated incoming response.
use std::net::SocketAddr;

use tokio::sync::{mpsc, oneshot};

#[derive(Clone)]
pub(crate) struct Dispatch {
    base: String,
    pending: mpsc::Sender<Call>,
}

pub(super) struct Call {
    pub request: reqwest::Request,
    pub response: oneshot::Sender<reqwest::Response>,
}

impl Dispatch {
    pub(super) fn channel(supplier: SocketAddr) -> (Self, mpsc::Receiver<Call>) {
        let (pending, rx) = mpsc::channel(1);
        (
            Self {
                base: format!("http://{supplier}"),
                pending,
            },
            rx,
        )
    }
    pub(crate) fn matches_base(&self, base: &str) -> bool {
        base.trim_end_matches('/') == self.base
    }
    pub(crate) async fn send(
        &self,
        call: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, String> {
        let request = call.build().map_err(|e| e.without_url().to_string())?;
        if request.url().as_str() != format!("{}/chat/completions", self.base)
            || request.method() != reqwest::Method::POST
        {
            return Err("supplier request differs from pinned target".into());
        }
        let (response, answer) = oneshot::channel();
        self.pending
            .send(Call { request, response })
            .await
            .map_err(|_| "processor closed")?;
        answer.await.map_err(|_| "processor closed".into())
    }
}
