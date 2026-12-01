//! Scoped customer evidence access behind the existing Wallet facade.

use doubleentry::{ConsistencyProof, Cursor, EntryId, Hash, InclusionProof, LogIndex, TreeHead};
use oxsum_verify::accounting::EventView;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::{Accounting, AccountingScope, runtime};
use crate::{WalletError, financial_evidence};

/// A fully verified event at its immutable dense customer-stream position.
#[derive(Clone, Debug)]
pub(crate) struct StoredEvent {
    pub(crate) entry: EventView,
    pub(crate) index: Option<LogIndex>,
    pub(crate) content_hash: Hash,
}
impl StoredEvent {
    pub(crate) fn try_new(
        event: oxsum_verify::accounting::EvidenceEvent,
    ) -> Result<Self, WalletError> {
        let index = LogIndex::new(event.record.context.position);
        let entry = EventView::try_new(event).map_err(runtime::fault)?;
        Ok(Self {
            content_hash: entry.content_hash(),
            entry,
            index: Some(index),
        })
    }
    pub(crate) fn require_index(&self) -> Result<LogIndex, WalletError> {
        self.index
            .ok_or_else(|| runtime::fault("evidence position is absent"))
    }
}

/// Shared rows and one immutable scope; no schema bootstrap or legacy writer.
pub(crate) struct CustomerStore {
    pub(crate) accounting: Accounting,
    pub(crate) scope: AccountingScope,
}
impl CustomerStore {
    pub(crate) fn pool(&self) -> &PgPool {
        &self.accounting.pool
    }
    pub(crate) async fn get(&self, id: EntryId) -> Result<Option<StoredEvent>, WalletError> {
        let mut connection = self.pool().acquire().await?;
        self.get_in(&mut connection, id).await
    }
    pub(crate) async fn get_in(
        &self,
        connection: &mut PgConnection,
        id: EntryId,
    ) -> Result<Option<StoredEvent>, WalletError> {
        Accounting::event_in(connection, self.scope, *id.as_uuid())
            .await?
            .map(StoredEvent::try_new)
            .transpose()
    }
    pub(crate) async fn head(&self) -> Result<TreeHead, WalletError> {
        financial_evidence::head_on(&mut *self.pool().acquire().await?, self.scope).await
    }
    pub(crate) async fn head_at(&self, size: u64) -> Result<TreeHead, WalletError> {
        financial_evidence::head_at_on(&mut *self.pool().acquire().await?, self.scope, size).await
    }
    pub(crate) async fn prove_inclusion_at(
        &self,
        index: LogIndex,
        size: u64,
    ) -> Result<InclusionProof, WalletError> {
        financial_evidence::inclusion_on(
            &mut *self.pool().acquire().await?,
            self.scope,
            index.get(),
            size,
        )
        .await
    }
    pub(crate) async fn prove_consistency_between(
        &self,
        from: u64,
        to: u64,
    ) -> Result<ConsistencyProof, WalletError> {
        financial_evidence::consistency_on(&mut *self.pool().acquire().await?, self.scope, from, to)
            .await
    }
    pub(crate) async fn page(&self, cursor: Cursor) -> Result<EventPage, WalletError> {
        let mut connection = self.pool().acquire().await?;
        let start = match cursor.after {
            None => 0,
            Some(index) => index
                .get()
                .checked_add(1)
                .ok_or_else(|| runtime::fault("cursor overflow"))?,
        };
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT event_id FROM oxsum.financial_evidence_records WHERE business_id=$1 AND customer_id=$2 AND position >= $3 ORDER BY position LIMIT $4",
        ).bind(self.scope.business).bind(self.scope.customer).bind(i64::try_from(start).map_err(runtime::fault)?)
            .bind(i64::try_from(cursor.effective_limit()).map_err(runtime::fault)?).fetch_all(&mut *connection).await?;
        let mut events = Vec::with_capacity(ids.len());
        for id in ids {
            events.push(
                self.get_in(&mut connection, EntryId::from_uuid(id))
                    .await?
                    .ok_or_else(|| runtime::fault("event disappeared"))?,
            );
        }
        Ok(EventPage { records: events })
    }
}

/// Verified forward page from one customer evidence stream.
pub(crate) struct EventPage {
    pub(crate) records: Vec<StoredEvent>,
}
