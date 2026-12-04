//! Commit notifications accelerate reconciliation; periodic snapshots close notification gaps.

use std::io;
use std::time::Duration;

use oxsum_core::Db;
use sqlx::postgres::PgListener;
use tokio_util::sync::CancellationToken;

use super::{GatewayConfigCompiler, GatewayConfigSync, SyncOutcome};

/// One snapshot reader and publisher for one data-plane configuration file.
pub struct GatewayConfigWorker<S> {
    db: Db,
    compiler: GatewayConfigCompiler,
    sync: S,
    listener: PgListener,
}

impl<S: GatewayConfigSync> GatewayConfigWorker<S> {
    /// Subscribe before the first snapshot, then validate and publish before reporting ready.
    pub async fn try_new(db: Db, compiler: GatewayConfigCompiler, sync: S) -> io::Result<Self> {
        let mut listener = PgListener::connect_with(db.pool())
            .await
            .map_err(io::Error::other)?;
        listener
            .listen("oxsum_gateway_config")
            .await
            .map_err(io::Error::other)?;
        let worker = Self {
            db,
            compiler,
            sync,
            listener,
        };
        worker.reconcile().await?;
        Ok(worker)
    }

    /// Re-read authoritative inputs, including cooldown expiry, without trusting payloads.
    pub async fn reconcile(&self) -> io::Result<SyncOutcome> {
        let snapshot = self
            .db
            .gateway_config_snapshot()
            .await
            .map_err(|_| io::Error::other("gateway configuration snapshot failed"))?;
        let config = self.compiler.compile(&snapshot)?;
        self.sync.sync(&config).await
    }

    /// Reconcile notifications and a two-second repair timer until shutdown.
    /// Failed candidates retain the last valid configuration and are retried on the next pass.
    pub async fn run(mut self, shutdown: CancellationToken) {
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                () = shutdown.cancelled() => break,
                _ = interval.tick() => {},
                notification = self.listener.recv() => {
                    if notification.is_err() {
                        tracing::warn!("gateway config notification connection unavailable; reconciliation will retry");
                        tokio::select! {
                            () = shutdown.cancelled() => break,
                            () = tokio::time::sleep(Duration::from_secs(1)) => {},
                        }
                    }
                }
            }
            match self.reconcile().await {
                Ok(SyncOutcome::Published) => {
                    tracing::info!("gateway configuration validated and published")
                }
                Ok(SyncOutcome::Unchanged) => {}
                Err(error) => {
                    tracing::error!(%error, "gateway configuration sync failed; retained last valid file")
                }
            }
        }
    }
}
