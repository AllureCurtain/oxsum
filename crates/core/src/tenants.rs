//! Tenant registry: one shared pool and one ledger facade per tenant.

use std::collections::HashMap;
use std::sync::Arc;

use sqlx::PgPool;
use tokio::sync::{OnceCell, RwLock};

use crate::error::WalletError;
use crate::wallet::Wallet;

type WalletCells = HashMap<String, Arc<OnceCell<Arc<Wallet>>>>;

/// Tenant registry: one shared pool, one ledger facade per tenant, opened on first use.
///
/// The pool is the whole database's, created once by the process and handed to every
/// tenant. A tenant therefore costs a cached [`Wallet`] and nothing else: connection
/// count is the pool's size, not a multiple of the tenant count. Immutable
/// customer mappings scope every shared-table operation. A per-customer cell
/// coalesces cold opens without blocking another customer's registry lookup.
#[derive(Clone)]
pub struct Tenants {
    pool: PgPool,
    accounting: Arc<tokio::sync::OnceCell<Arc<crate::accounting::ProcessAccounting>>>,
    open: Arc<RwLock<WalletCells>>,
}

impl Tenants {
    /// Builds a registry over a shared pool; no tenant is opened until first
    /// use.
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            accounting: Arc::default(),
            open: Arc::default(),
        }
    }

    /// Reuse the database's process-owned accounting runtime and jobs service.
    pub fn for_database(db: &crate::Db) -> Self {
        Self {
            pool: db.pool().clone(),
            accounting: db.accounting.clone(),
            open: Arc::default(),
        }
    }

    /// Returns the cached ledger facade for a tenant, opening and caching it
    /// on first use. Concurrent first calls converge on one wallet.
    ///
    /// # Errors
    ///
    /// Resolving the customer's accounting mappings surfaces as [`WalletError`].
    pub async fn get(&self, tenant_id: &str) -> Result<Arc<Wallet>, WalletError> {
        let existing = self.open.read().await.get(tenant_id).cloned();
        let cell = match existing {
            Some(cell) => cell,
            None => self
                .open
                .write()
                .await
                .entry(tenant_id.to_owned())
                .or_insert_with(|| Arc::new(OnceCell::new()))
                .clone(),
        };
        cell.get_or_try_init(|| async {
            let runtime = self
                .accounting
                .get_or_try_init(|| crate::accounting::ProcessAccounting::shared(&self.pool))
                .await?;
            Ok(Arc::new(
                Wallet::open_runtime(runtime.clone(), tenant_id, true).await?,
            ))
        })
        .await
        .cloned()
    }
}
