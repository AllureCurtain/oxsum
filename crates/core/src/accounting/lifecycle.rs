//! Deployment-only initialization and the process-owned Cala jobs service.

use cala_ledger::job::{JobSvcConfig, Jobs};
use sqlx::PgPool;
use sqlx::postgres::PgConnectOptions;
use std::sync::{Arc, LazyLock, Weak};
use tokio::sync::Mutex;

use super::{Accounting, runtime};
use crate::{Db, WalletError};

pub(crate) struct ProcessAccounting {
    pub(crate) accounting: Accounting,
    jobs: Mutex<Jobs>,
}
// Pool options are Arc-owned by the pool; pointer equality identifies clones
// of this exact pool without comparing or retaining connection credentials.
// Weak references permit teardown and never keep a database pool alive.
type RuntimeSlot = (Weak<PgConnectOptions>, Weak<ProcessAccounting>);
static RUNTIMES: LazyLock<Mutex<Vec<RuntimeSlot>>> = LazyLock::new(Mutex::default);

impl ProcessAccounting {
    pub(crate) async fn shared(pool: &PgPool) -> Result<Arc<Self>, WalletError> {
        let key = Arc::downgrade(&pool.connect_options());
        let mut runtimes = RUNTIMES.lock().await;
        runtimes
            .retain(|(options, runtime)| options.strong_count() > 0 && runtime.strong_count() > 0);
        if let Some(runtime) = runtimes.iter().find_map(|(options, runtime)| {
            options.ptr_eq(&key).then(|| runtime.upgrade()).flatten()
        }) {
            return Ok(runtime);
        }
        let runtime = Arc::new(Self::open(pool).await?);
        runtimes.push((key, Arc::downgrade(&runtime)));
        Ok(runtime)
    }

    /// Lookup only: callers holding SQL locks must never initialize listeners.
    pub(crate) async fn existing(pool: &PgPool) -> Result<Arc<Self>, WalletError> {
        let key = Arc::downgrade(&pool.connect_options());
        RUNTIMES
            .lock()
            .await
            .iter()
            .find_map(|(options, runtime)| {
                options.ptr_eq(&key).then(|| runtime.upgrade()).flatten()
            })
            .ok_or_else(|| {
                WalletError::Misconfigured(
                    "accounting runtime must start before a financial operation".into(),
                )
            })
    }

    pub(crate) async fn open(pool: &PgPool) -> Result<Self, WalletError> {
        let pool = pool.clone();
        tokio::task::spawn_blocking(move || {
            tokio::runtime::Handle::current().block_on(async move {
                {
                    let mut connection = pool.acquire().await?;
                    Accounting::validate_runtime_in(&mut connection).await?;
                }
                let mut jobs = Jobs::init(
                    JobSvcConfig::builder()
                        .pool(pool.clone())
                        .exec_migrations(false)
                        .build()
                        .map_err(runtime::fault)?,
                )
                .await
                .map_err(runtime::fault)?;
                let accounting = Accounting::connect(&pool, &mut jobs).await?;
                jobs.start_poll().await.map_err(runtime::fault)?;
                Ok(Self {
                    accounting,
                    jobs: Mutex::new(jobs),
                })
            })
        })
        .await
        .map_err(runtime::fault)?
    }
}
impl Db {
    /// Validate the accounting layout and start the one process-owned jobs service.
    /// Runtime startup performs no schema migration or template replacement.
    pub async fn start_accounting(&self) -> Result<(), WalletError> {
        self.accounting
            .get_or_try_init(|| ProcessAccounting::shared(self.pool()))
            .await?;
        Ok(())
    }
    /// Drain accounting jobs after HTTP and domain workers have stopped.
    pub async fn stop_accounting(&self) -> Result<(), WalletError> {
        if let Some(runtime) = self.accounting.get() {
            runtime
                .jobs
                .lock()
                .await
                .shutdown()
                .await
                .map_err(runtime::fault)?;
        }
        Ok(())
    }
}
