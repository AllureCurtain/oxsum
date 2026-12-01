//! One customer guard, typed Cala posting and actual-effect receipt projection.

use super::{Receipt, Wallet};
use crate::WalletError;
use crate::accounting::{FinancialOp, Intent};

impl Wallet {
    /// Check the immutable customer binding before a source workflow posts.
    pub(crate) fn require_customer(&self, customer: uuid::Uuid) -> Result<(), WalletError> {
        if self.store.scope.customer != customer {
            return Err(WalletError::Forbidden(
                "financial source belongs to another customer".into(),
            ));
        }
        Ok(())
    }

    pub(super) async fn append(&self, intent: Intent) -> Result<Receipt, WalletError> {
        let mut op =
            FinancialOp::for_customer(self.store.pool(), self.store.scope.customer).await?;
        let receipt = self.append_in(&mut op, intent).await?;
        op.commit().await?;
        Ok(receipt)
    }

    /// Rank 2, before subscription, source-document and lot row locks.
    pub(crate) async fn lock_append_in(&self, op: &mut FinancialOp) -> Result<(), WalletError> {
        op.lock_customer(self.store.scope).await?;
        Ok(())
    }

    /// Refuse a contended source before source rows can occupy the pool.
    pub(crate) async fn try_lock_append_in(&self, op: &mut FinancialOp) -> Result<(), WalletError> {
        if op.try_lock_customer(self.store.scope).await? {
            Ok(())
        } else {
            Err(WalletError::PoolBusy)
        }
    }

    pub(super) async fn append_in(
        &self,
        op: &mut FinancialOp,
        intent: Intent,
    ) -> Result<Receipt, WalletError> {
        let effect = Box::pin(
            self.store
                .accounting
                .post_intent_in(op, self.store.scope, intent),
        )
        .await?;
        Ok(Receipt {
            entry_id: doubleentry::EntryId::from_uuid(effect.record.context.event_id),
            log_index: Some(effect.record.context.position),
            content_hash: effect
                .record
                .content_hash()
                .map_err(crate::error::invalid)?,
            is_new: effect.is_new,
        })
    }
}
