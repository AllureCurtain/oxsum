//! Authentication, deadlines and the private gRPC transport.
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use crate::{AppState, Config};
use envoy_types::pb::envoy::service::ext_proc::v3::external_processor_server::{
    ExternalProcessor, ExternalProcessorServer,
};
use envoy_types::pb::envoy::service::ext_proc::v3::{ProcessingRequest, ProcessingResponse};
use futures_core::Stream;
use oxsum_core::Db;
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{Request, Response, Status, Streaming};

use super::limits::{Activity, Limits};
use super::session;

/// Authenticated loopback listener for direct financial admission.
#[derive(Clone)]
pub struct Processor {
    listener: SocketAddr,
    token: Arc<str>,
    limits: Limits,
}

impl Processor {
    /// Configure a private listener and a dedicated proxy secret.
    pub fn try_new(listener: SocketAddr, token: &str) -> io::Result<Self> {
        if !listener.ip().is_loopback()
            || token.len() < 32
            || !token.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Err(io::Error::other(
                "processor requires loopback sockets and a dedicated alphanumeric token of at least 32 characters",
            ));
        }
        Ok(Self {
            listener,
            token: Arc::from(token),
            limits: Limits::default(),
        })
    }

    /// Set inactivity and absolute limits for an authenticated exchange.
    pub fn with_deadlines(mut self, idle: Duration, total: Duration) -> io::Result<Self> {
        self.limits = Limits::try_new(idle, total)?;
        Ok(self)
    }

    /// Read the processor settings together.
    pub fn from_env() -> io::Result<Option<Self>> {
        let addr = std::env::var("OXSUM_GATEWAY_CONFIG_PROCESSOR_ADDR");
        let token = std::env::var("OXSUM_GATEWAY_CONFIG_PROCESSOR_TOKEN");
        if matches!(addr, Err(std::env::VarError::NotPresent))
            && matches!(token, Err(std::env::VarError::NotPresent))
        {
            return Ok(None);
        }
        let listener = addr
            .map_err(|_| io::Error::other("missing OXSUM_GATEWAY_CONFIG_PROCESSOR_ADDR"))?
            .parse()
            .map_err(|_| io::Error::other("invalid processor address"))?;
        let token =
            token.map_err(|_| io::Error::other("missing OXSUM_GATEWAY_CONFIG_PROCESSOR_TOKEN"))?;
        let mut processor = Self::try_new(listener, &token)?;
        processor.limits = Limits::from_env()?;
        Ok(Some(processor))
    }

    /// Bind the configured gRPC listener.
    pub async fn bind(&self) -> io::Result<TcpListener> {
        TcpListener::bind(self.listener).await
    }

    /// Serve processing streams directly against core financial state.
    pub async fn serve(
        self,
        listener: TcpListener,
        db: Db,
        config: Config,
        shutdown: impl Future<Output = ()>,
    ) -> Result<(), tonic::transport::Error> {
        self.serve_with_runtime(listener, crate::FinancialRuntime::new(db, config), shutdown)
            .await
    }

    /// Serve with shared HTTP metrics, event delivery and customer rate limits.
    pub async fn serve_with_runtime(
        self,
        listener: TcpListener,
        runtime: crate::FinancialRuntime,
        shutdown: impl Future<Output = ()>,
    ) -> Result<(), tonic::transport::Error> {
        let state = runtime.0;
        let service = Service {
            config: self,
            state,
        };
        tonic::transport::Server::builder()
            .add_service(
                ExternalProcessorServer::new(service)
                    .max_decoding_message_size(20 * 1024 * 1024)
                    .max_encoding_message_size(20 * 1024 * 1024),
            )
            .serve_with_incoming_shutdown(TcpListenerStream::new(listener), shutdown)
            .await
    }
}

struct Service {
    config: Processor,
    state: AppState,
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
        let state = self.state.clone();
        let limits = self.config.limits;
        let mut worker = tokio::spawn(async move {
            let activity = Activity::new();
            tokio::select! {
                biased;
                () = tx.closed() => Err(Status::cancelled("proxy disconnected")),
                () = tokio::time::sleep(limits.total) => Err(Status::deadline_exceeded("processing total deadline")),
                () = activity.idle(limits.idle) => Err(Status::deadline_exceeded("processing idle deadline")),
                result = session::run(state, request.into_inner(), &tx, &activity) => result,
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
