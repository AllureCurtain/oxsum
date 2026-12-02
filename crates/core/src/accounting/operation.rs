//! One connection and final commit, including Cala's buffered outbox hooks.

#[cfg(test)]
use cala_ledger::es_entity::operation::SavepointOp;
use cala_ledger::es_entity::{AtomicOperation, DbOp};
use sha2::{Digest, Sha256};
use sqlx::postgres::PgTransactionManager;
use sqlx::{PgConnection, PgPool};
use sqlx_core::transaction::TransactionManager;

use super::AccountingScope;

/// Financial coordinator. Only the owner can consume it to commit.
///
/// Engine helpers borrow `engine_op`; domain helpers borrow `connection`.
/// Neither interface transfers commit ownership. Never use a raw SQL savepoint
/// or `DbOp::begin`, which would separate buffered hooks from this coordinator.
pub struct FinancialOp {
    inner: DbOp<'static>,
    scope: Option<AccountingScope>,
    failed: bool,
    _customer_permit: Option<super::queue::CustomerPermit>,
}

impl FinancialOp {
    /// Begin before acquiring authority guards and source rows. Pool admission
    /// queues are acquired by the domain before this connection is checked out.
    pub async fn begin(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let mut inner = DbOp::init(pool).await?;
        // Fixed trusted schema, bounded acquisition. Every application table is
        // qualified; Cala/job/obix use the one engine schema (public). These
        // must stay SET LOCAL statements rather than a set_config SELECT: the
        // engine issues SET TRANSACTION later in the transaction's life, which
        // PostgreSQL forbids after any query — and a SELECT counts, a SET does
        // not.
        sqlx::query("SET LOCAL search_path = public, pg_catalog")
            .execute(inner.as_executor())
            .await?;
        sqlx::query("SET LOCAL lock_timeout = '2s'")
            .execute(inner.as_executor())
            .await?;
        Ok(Self {
            inner,
            scope: None,
            failed: false,
            _customer_permit: None,
        })
    }

    /// Queue a known customer before checking out SQL. The permit spans hooks
    /// and COMMIT; database guards still establish cross-process correctness.
    pub(crate) async fn for_customer(
        pool: &PgPool,
        customer: uuid::Uuid,
    ) -> Result<Self, sqlx::Error> {
        let permit = super::queue::acquire(pool, customer).await?;
        Self::begin_queued(pool, permit).await
    }

    pub(crate) async fn begin_queued(
        pool: &PgPool,
        permit: super::queue::CustomerPermit,
    ) -> Result<Self, sqlx::Error> {
        let mut operation = Self::begin(pool).await?;
        operation._customer_permit = Some(permit);
        Ok(operation)
    }

    /// Workers skip a locally busy customer before checking out a connection.
    pub(crate) async fn try_for_customer(
        pool: &PgPool,
        customer: uuid::Uuid,
    ) -> Result<Option<Self>, sqlx::Error> {
        let Some(permit) = super::queue::try_acquire(pool, customer) else {
            return Ok(None);
        };
        Self::begin_queued(pool, permit).await.map(Some)
    }

    /// Workers skip a financial guard held by another process before source rows.
    pub(crate) async fn try_lock_organization(
        &mut self,
        customer: uuid::Uuid,
    ) -> Result<bool, crate::WalletError> {
        let business: uuid::Uuid = sqlx::query_scalar(
            "SELECT business_id FROM oxsum.customer_profiles WHERE organization_id=$1",
        )
        .bind(customer)
        .fetch_one(self.connection())
        .await?;
        let scope = AccountingScope::resolve_in(self.connection(), business, customer).await?;
        Ok(self.try_lock_customer(scope).await?)
    }

    /// Borrow the single operation connection for domain SQL.
    pub fn connection(&mut self) -> &mut PgConnection {
        self.inner.connection()
    }

    pub(crate) fn engine_op(&mut self) -> &mut DbOp<'static> {
        &mut self.inner
    }

    /// A rejected post must not be committed by a caller that handles its error.
    pub(crate) fn poison(&mut self) {
        self.failed = true;
    }

    /// Rank 2, after existing authority guards and before every source row lock.
    /// A transaction cannot switch customers or acquire two financial guards.
    pub(crate) async fn lock_customer(
        &mut self,
        scope: AccountingScope,
    ) -> Result<(), sqlx::Error> {
        if self
            ._customer_permit
            .as_ref()
            .is_some_and(|permit| permit.customer != scope.customer)
        {
            self.poison();
            return Err(sqlx::Error::Protocol(
                "financial queue customer differs".into(),
            ));
        }
        if let Some(held) = self.scope {
            return if held == scope {
                Ok(())
            } else {
                self.poison();
                Err(sqlx::Error::Protocol(
                    "mixed customer financial operation".into(),
                ))
            };
        }
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(customer_lock_key(scope))
            .execute(self.inner.as_executor())
            .await?;
        self.scope = Some(scope);
        Ok(())
    }

    /// Resolve the immutable owner after domain authority, before source locks.
    pub(crate) async fn lock_organization(
        &mut self,
        customer: uuid::Uuid,
    ) -> Result<(), crate::WalletError> {
        let business: uuid::Uuid = sqlx::query_scalar(
            "SELECT business_id FROM oxsum.customer_profiles WHERE organization_id=$1",
        )
        .bind(customer)
        .fetch_one(self.connection())
        .await?;
        let scope = AccountingScope::resolve_in(self.connection(), business, customer).await?;
        self.lock_customer(scope).await?;
        Ok(())
    }

    pub(crate) async fn try_lock_customer(
        &mut self,
        scope: AccountingScope,
    ) -> Result<bool, sqlx::Error> {
        if self
            ._customer_permit
            .as_ref()
            .is_some_and(|permit| permit.customer != scope.customer)
        {
            self.poison();
            return Err(sqlx::Error::Protocol(
                "financial queue customer differs".into(),
            ));
        }
        if self.scope.is_some() {
            self.lock_customer(scope).await?;
            return Ok(true);
        }
        let held: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
            .bind(customer_lock_key(scope))
            .fetch_one(self.connection())
            .await?;
        if held {
            self.scope = Some(scope);
        }
        Ok(held)
    }

    /// Savepoint rollback discards staged hooks as well as SQL writes.
    #[cfg(test)]
    pub(crate) async fn begin_savepoint(&mut self) -> Result<SavepointOp<'_>, sqlx::Error> {
        self.inner.begin_savepoint().await
    }

    /// Await SQL rollback before discarding the operation's unexecuted hooks.
    /// A following operation on another connection can immediately take its locks.
    pub async fn rollback(mut self) -> Result<(), sqlx::Error> {
        // DbOp exposes its connection but no consuming rollback. Use SQLx's
        // manager so its transaction depth is updated as well as PostgreSQL's;
        // dropping DbOp afterward discards hooks without queuing another rollback.
        PgTransactionManager::rollback(self.inner.connection()).await
    }

    /// An error may be an uncertain COMMIT. Confirm the original durable source
    /// on a new connection; never infer rollback or issue compensation here.
    pub async fn commit(self) -> Result<(), sqlx::Error> {
        if self.failed {
            return Err(sqlx::Error::Protocol(
                "rejected financial operation cannot commit".into(),
            ));
        }
        self.inner.commit().await
    }
}

fn customer_lock_key(scope: AccountingScope) -> i64 {
    let mut hash = Sha256::new();
    hash.update(b"oxsum/customer-financial-lock/v1");
    hash.update(scope.business.as_bytes());
    hash.update(scope.customer.as_bytes());
    let bytes: [u8; 32] = hash.finalize().into();
    let mut key = [0; 8];
    key.copy_from_slice(&bytes[..8]);
    i64::from_le_bytes(key)
}
