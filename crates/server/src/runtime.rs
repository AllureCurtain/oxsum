//! Shared financial services for control-plane HTTP and private ExtProc requests.

use std::sync::Arc;

use oxsum_core::{Db, RateLimiter};
use tokio::sync::broadcast;

use crate::{AppState, BillingEvent, Config, Metrics};

/// One serving instance's accounting clients, limits, event bus and metrics.
#[derive(Clone)]
pub struct FinancialRuntime(pub(crate) AppState);

impl FinancialRuntime {
    /// Construct a shared runtime after database preparation.
    pub fn new(db: Db, config: Config) -> Self {
        let (billing, _) = broadcast::channel(128);
        let limiter: Arc<dyn RateLimiter> = match config.rate_limit_backend() {
            crate::config::RateLimitBackend::Memory => {
                Arc::new(oxsum_core::SlidingWindow::default())
            }
            crate::config::RateLimitBackend::Postgres => {
                Arc::new(oxsum_core::PostgresRateLimiter::new(db.pool().clone()))
            }
        };
        Self(crate::financial_state(
            db,
            config,
            billing,
            Metrics::new(),
            limiter,
        ))
    }

    /// Run bounded catalog probes until shutdown; inference is never generated.
    pub async fn run_gateway_probes(self, shutdown: tokio_util::sync::CancellationToken) {
        crate::gateway_ops::run(self.0, shutdown).await;
    }

    /// Subscribe to financial events emitted by either ingress.
    pub fn billing(&self) -> broadcast::Sender<BillingEvent> {
        self.0.billing.clone()
    }

    /// The registry exposed by the management HTTP listener.
    pub fn metrics(&self) -> Metrics {
        self.0.metrics.clone()
    }
}
