//! Bind the first admitted supplier POST to the client exchange. Follow-up
//! attempts in the relay profile use the same reviewed egress listener.
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::Activity;
use http_body_util::BodyExt;
use tokio::sync::{mpsc, oneshot};

#[derive(Clone)]
pub(crate) struct Dispatch {
    base: String,
    pending: mpsc::Sender<Call>,
    pub(crate) relay_routes: bool,
    first: Arc<AtomicBool>,
    activity: Activity,
}

pub(super) struct Call {
    pub request: reqwest::Request,
    pub response: oneshot::Sender<reqwest::Response>,
}

impl Dispatch {
    pub(super) fn channel(
        supplier: SocketAddr,
        relay_routes: bool,
        activity: Activity,
    ) -> (Self, mpsc::Receiver<Call>) {
        let (pending, rx) = mpsc::channel(1);
        (
            Self {
                base: format!("http://{supplier}"),
                pending,
                relay_routes,
                activity,
                first: Arc::new(AtomicBool::new(true)),
            },
            rx,
        )
    }
    pub(crate) fn matches_base(&self, base: &str) -> bool {
        if self.relay_routes {
            reqwest::Url::parse(base)
                .is_ok_and(|url| url.origin().ascii_serialization() == self.base)
        } else {
            base.trim_end_matches('/') == self.base
        }
    }
    pub(crate) async fn send(
        &self,
        call: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, String> {
        let (client, request) = call.build_split();
        let request = request.map_err(|e| e.without_url().to_string())?;
        let permitted = if self.relay_routes {
            request.url().origin().ascii_serialization() == self.base
        } else {
            request.url().as_str() == format!("{}/chat/completions", self.base)
        };
        if !permitted || request.method() != reqwest::Method::POST {
            return Err("supplier request differs from pinned target".into());
        }
        // ExtProc supplies one downstream HTTP exchange. Each further admitted
        // attempt uses the same pinned relay via its already checked client.
        if self.relay_routes && !self.first.swap(false, Ordering::AcqRel) {
            let response = client
                .execute(request)
                .await
                .map_err(|error| error.without_url().to_string())?;
            self.activity.touch();
            let response: axum::http::Response<reqwest::Body> = response.into();
            let activity = self.activity.clone();
            return Ok(response
                .map(|body| {
                    reqwest::Body::wrap(body.map_frame(move |frame| {
                        if frame.data_ref().is_some_and(|data| !data.is_empty()) {
                            activity.touch();
                        }
                        frame
                    }))
                })
                .into());
        }
        let (response, answer) = oneshot::channel();
        self.pending
            .send(Call { request, response })
            .await
            .map_err(|_| "processor closed")?;
        answer.await.map_err(|_| "processor closed".into())
    }
}
