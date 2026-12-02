//! Authenticated, loopback-only external billing processor for Agentgateway supplier routes.
mod exchange;
mod limits;
mod session;
mod wire;

use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use envoy_types::pb::envoy::service::ext_proc::v3::external_processor_server::{
    ExternalProcessor, ExternalProcessorServer,
};
use envoy_types::pb::envoy::service::ext_proc::v3::{ProcessingRequest, ProcessingResponse};
use futures_core::Stream;
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{Request, Response, Status, Streaming};

pub(crate) use exchange::Dispatch;
use limits::Activity;
pub(crate) use limits::Limits;

/// Startup configuration for the optional supplier processor.
#[derive(Clone)]
pub struct Processor {
    listener: SocketAddr,
    supplier: SocketAddr,
    token: Arc<str>,
    limits: Limits,
    relay_routes: bool,
}

impl Processor {
    /// Configure an explicit pair of loopback sockets and a dedicated proxy secret.
    pub fn try_new(listener: SocketAddr, supplier: SocketAddr, token: &str) -> io::Result<Self> {
        if !listener.ip().is_loopback()
            || !supplier.ip().is_loopback()
            || supplier.port() == 0
            || token.len() < 32
            || !token.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Err(io::Error::other(
                "processor requires loopback sockets and a dedicated alphanumeric token of at least 32 characters",
            ));
        }
        Ok(Self {
            listener,
            supplier,
            token: Arc::from(token),
            relay_routes: false,
            limits: Limits::default(),
        })
    }

    /// Use the complete public route profile with an operator-pinned supplier relay.
    #[must_use]
    pub fn with_relay_routes(mut self) -> Self {
        self.relay_routes = true;
        self
    }

    /// Set inactivity and absolute limits for an authenticated exchange.
    pub fn with_deadlines(mut self, idle: Duration, total: Duration) -> io::Result<Self> {
        self.limits = Limits::try_new(idle, total)?;
        Ok(self)
    }

    /// Read the processor settings together.
    pub fn from_env() -> io::Result<Option<Self>> {
        let names = [
            "OXSUM_PROCESSOR_ADDR",
            "OXSUM_PROCESSOR_SUPPLIER",
            "OXSUM_PROCESSOR_TOKEN",
        ];
        if names.iter().all(|name| std::env::var_os(name).is_none())
            && std::env::var_os("OXSUM_PROCESSOR_PROFILE").is_none()
        {
            return Ok(None);
        }
        let get =
            |name| std::env::var(name).map_err(|_| io::Error::other(format!("missing {name}")));
        let address = |name| {
            get(name)?
                .parse()
                .map_err(|_| io::Error::other(format!("invalid {name}")))
        };
        let mut config = Self::try_new(address(names[0])?, address(names[1])?, &get(names[2])?)?;
        config.limits = Limits::from_env()?;
        match std::env::var("OXSUM_PROCESSOR_PROFILE").as_deref() {
            Err(std::env::VarError::NotPresent) | Ok("fixed-chat") => Ok(Some(config)),
            Ok("relay-routes") => Ok(Some(config.with_relay_routes())),
            _ => Err(io::Error::other("invalid OXSUM_PROCESSOR_PROFILE")),
        }
    }

    /// Bind the configured gRPC listener.
    pub async fn bind(&self) -> io::Result<TcpListener> {
        TcpListener::bind(self.listener).await
    }

    /// Serve processing streams against the same router and financial state as ordinary HTTP calls.
    pub async fn serve(
        self,
        listener: TcpListener,
        app: Router,
        shutdown: impl Future<Output = ()>,
    ) -> Result<(), tonic::transport::Error> {
        let service = Service { config: self, app };
        tonic::transport::Server::builder()
            .add_service(ExternalProcessorServer::new(service))
            .serve_with_incoming_shutdown(TcpListenerStream::new(listener), shutdown)
            .await
    }
}

struct Service {
    config: Processor,
    app: Router,
}

#[tonic::async_trait]
impl ExternalProcessor for Service {
    type ProcessStream = Pin<Box<dyn Stream<Item = Result<ProcessingResponse, Status>> + Send>>;
    async fn process(
        &self,
        request: Request<Streaming<ProcessingRequest>>,
    ) -> Result<Response<Self::ProcessStream>, Status> {
        let supplied = request
            .metadata()
            .get("x-oxsum-processor-token")
            .map(|v| v.as_bytes())
            .unwrap_or_default();
        if !bool::from(supplied.ct_eq(self.config.token.as_bytes())) {
            return Err(Status::unauthenticated("invalid proxy credential"));
        }
        let (tx, mut rx) = mpsc::channel(1);
        let app = self.app.clone();
        let supplier = self.config.supplier;
        let relay_routes = self.config.relay_routes;
        let limits = self.config.limits;
        let mut worker = tokio::spawn(async move {
            let activity = Activity::new();
            tokio::select! {
                biased;
                () = tx.closed() => Err(Status::cancelled("proxy disconnected")),
                () = tokio::time::sleep(limits.total) => Err(Status::deadline_exceeded("processing total deadline")),
                () = activity.idle(limits.idle) => Err(Status::deadline_exceeded("processing idle deadline")),
                result = session::run(app, supplier, relay_routes, request.into_inner(), &tx, &activity) => result,
            }
        });
        let stream = async_stream::stream! {
            while let Some(message) = rx.recv().await { yield Ok(message); }
            // An OK EOF means processing may be skipped in the pinned proxy.
            let error = match (&mut worker).await {
                Ok(Err(error)) => error,
                _ => Status::cancelled("processing stream ended"),
            };
            yield Err(error);
        };
        Ok(Response::new(Box::pin(stream)))
    }
}
