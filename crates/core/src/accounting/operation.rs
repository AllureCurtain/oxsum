//! One connection and final commit, including Cala's buffered outbox hooks.

use cala_ledger::es_entity::operation::SavepointOp;
use cala_ledger::es_entity::{AtomicOperation, DbOp};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};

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
}

impl FinancialOp {
    /// Begin before acquiring authority guards and source rows. Pool admission
    /// queues are acquired by the domain before this connection is checked out.
    pub async fn begin(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let mut inner = DbOp::init(pool).await?;
        // Fixed trusted schema, bounded acquisition. Every application table is
        // qualified; Cala/job/obix use the one engine schema (public).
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
        })
    }

    /// Borrow the single operation connection for domain SQL.
    pub fn connection(&mut self) -> &mut PgConnection {
        self.inner.connection()
    }

    /// Borrow the transaction for existing domain SQL helpers without transferring
    /// final commit ownership. Engine calls must use the coordinator's hook buffer.
    #[doc(hidden)]
    pub fn domain_transaction(&mut self) -> &mut sqlx::Transaction<'static, sqlx::Postgres> {
        self.inner.tx_mut()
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
        if let Some(held) = self.scope {
            return if held == scope {
                Ok(())
            } else {
                Err(sqlx::Error::Protocol(
                    "mixed customer financial operation".into(),
                ))
            };
        }
        let mut hash = Sha256::new();
        hash.update(b"oxsum/customer-financial-lock/v1");
        hash.update(scope.business.as_bytes());
        hash.update(scope.customer.as_bytes());
        let bytes: [u8; 32] = hash.finalize().into();
        let mut key = [0; 8];
        key.copy_from_slice(&bytes[..8]);
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(i64::from_le_bytes(key))
            .execute(self.inner.as_executor())
            .await?;
        self.scope = Some(scope);
        Ok(())
    }

    /// Savepoint rollback discards staged hooks as well as SQL writes.
    pub(crate) async fn begin_savepoint(&mut self) -> Result<SavepointOp<'_>, sqlx::Error> {
        self.inner.begin_savepoint().await
    }

    /// Abandon the owned operation and its unexecuted hooks. SQLx rolls the
    /// transaction back when the owner is dropped, before the connection is reused.
    pub async fn rollback(self) -> Result<(), sqlx::Error> {
        drop(self);
        Ok(())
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
