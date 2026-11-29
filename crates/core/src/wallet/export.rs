//! Bounded exports of complete customer accounting prefixes and period closure.

use oxsum_verify::accounting::{EventInclusion, EventPage, PeriodExport, PeriodSeal};
use uuid::Uuid;

use super::Wallet;
use crate::{EntryId, WalletError, financial_evidence};

impl Wallet {
    /// Export one frozen seal with its closure marker at the current committed head.
    /// The caller must enforce account-wide customer evidence authority.
    pub async fn period_export(&self, period: &str) -> Result<Option<PeriodExport>, WalletError> {
        let mut tx = self.read_snapshot().await?;
        let row: Option<(Vec<u8>, Uuid)> = sqlx::query_as(
            "SELECT checkpoint,event_id FROM oxsum.financial_period_seals WHERE business_id=$1 AND customer_id=$2 AND to_char(starts_on,'YYYY-MM')=$3",
        ).bind(self.store.scope.business).bind(self.store.scope.customer).bind(period)
            .fetch_optional(tx.connection()).await?;
        let Some((bytes, id)) = row else {
            return Ok(None);
        };
        let seal: PeriodSeal = serde_json::from_slice(&bytes).map_err(crate::error::invalid)?;
        let head = financial_evidence::head_on(tx.connection(), self.store.scope).await?;
        let marker = self
            .entry_in(tx.connection(), EntryId::from_uuid(id))
            .await?
            .ok_or_else(|| WalletError::Misconfigured("period marker is missing".into()))?;
        let proof = financial_evidence::inclusion_on(
            tx.connection(),
            self.store.scope,
            seal.tree_head.size,
            head.size,
        )
        .await?;
        let marker = EventInclusion::try_new(marker.entry.event().clone(), proof, &head)
            .map_err(crate::error::invalid)?;
        let prefix = if seal.tree_head.size == 0 {
            None
        } else {
            Some(
                financial_evidence::consistency_on(
                    tx.connection(),
                    self.store.scope,
                    seal.tree_head.size,
                    head.size,
                )
                .await?,
            )
        };
        PeriodExport::try_new(seal, marker, prefix, head)
            .map(Some)
            .map_err(crate::error::invalid)
    }

    /// Read a dense page of the complete evidence prefix, including funding and
    /// evidence-only markers. `size` fixes the snapshot across subsequent pages.
    /// The caller must enforce account-wide customer evidence authority.
    pub async fn accounting_event_page(
        &self,
        size: u64,
        start: u64,
        limit: u32,
    ) -> Result<EventPage, WalletError> {
        if start > size || !(1..=256).contains(&limit) {
            return Err(crate::error::invalid(
                "invalid accounting evidence page bounds",
            ));
        }
        let mut tx = self.read_snapshot().await?;
        let scope = self.store.scope;
        let head = financial_evidence::head_at_on(tx.connection(), scope, size).await?;
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT event_id FROM oxsum.financial_evidence_records WHERE business_id=$1 AND customer_id=$2 AND position >= $3 AND position < $4 ORDER BY position LIMIT $5",
        ).bind(scope.business).bind(scope.customer).bind(i64::try_from(start).map_err(crate::error::invalid)?)
            .bind(i64::try_from(size).map_err(crate::error::invalid)?).bind(i64::from(limit)).fetch_all(tx.connection()).await?;
        let mut events = Vec::with_capacity(ids.len());
        for id in ids {
            let event = self
                .entry_in(tx.connection(), EntryId::from_uuid(id))
                .await?
                .ok_or_else(|| WalletError::Misconfigured("accounting event disappeared".into()))?;
            let proof = financial_evidence::inclusion_on(
                tx.connection(),
                scope,
                event.entry.event().record.context.position,
                size,
            )
            .await?;
            events.push(
                EventInclusion::try_new(event.entry.event().clone(), proof, &head)
                    .map_err(crate::error::invalid)?,
            );
        }
        EventPage::try_new(scope.origin(), head, start, events).map_err(crate::error::invalid)
    }
}
