//! Verified evidence reads through the caller's financial snapshot.

use doubleentry::{Direction, EntryId, Layer};
use oxsum_verify::accounting::EventView;
use sqlx::PgConnection;
use time::Date;
use uuid::Uuid;

use super::{Receipt, Wallet};
use crate::WalletError;
use crate::accounting::StoredEvent;

pub(super) type HoldParts = (i64, i64, i64, i64, Option<String>, Option<String>);

impl Wallet {
    pub(crate) fn receipt_charge_matches(&self, entry: &EventView, charged: i64) -> bool {
        entry
            .postings()
            .iter()
            .filter(|p| p.layer == Layer::Settled && p.account == self.revenue)
            .map(|p| {
                if p.direction == Direction::Credit {
                    i128::from(p.amount.to_minor())
                } else {
                    -i128::from(p.amount.to_minor())
                }
            })
            .sum::<i128>()
            == i128::from(charged)
    }
    pub(super) async fn entry_in(
        &self,
        connection: &mut PgConnection,
        id: EntryId,
    ) -> Result<Option<StoredEvent>, WalletError> {
        self.store.get_in(connection, id).await
    }
    pub(super) async fn receipt_in(
        &self,
        connection: &mut PgConnection,
        id: EntryId,
    ) -> Result<Option<Receipt>, WalletError> {
        Ok(self
            .entry_in(connection, id)
            .await?
            .as_ref()
            .map(super::stored_receipt))
    }
    pub(crate) async fn verified_source_hash_in(
        &self,
        connection: &mut PgConnection,
        id: Uuid,
    ) -> Result<Option<String>, WalletError> {
        match crate::ledger_source::entry_in(connection, &self.tenant_id, EntryId::from_uuid(id))
            .await
        {
            Ok(event) => Ok(event.map(|event| event.content_hash.to_hex())),
            Err(
                crate::error::StorageError::Integrity(_) | crate::error::StorageError::Malformed(_),
            ) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
    pub(super) async fn organization_id_hint_in(
        &self,
        _connection: &mut PgConnection,
    ) -> Result<Option<Uuid>, WalletError> {
        Ok(Some(self.store.scope.customer))
    }
    pub(super) async fn day_is_anchored_in(
        &self,
        connection: &mut PgConnection,
        day: Date,
    ) -> Result<bool, WalletError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM oxsum.usage_anchors WHERE organization_id=$1 AND day=$2)",
        )
        .bind(self.store.scope.customer)
        .bind(day)
        .fetch_one(connection)
        .await?)
    }
    pub(super) async fn outstanding_hold_in(
        &self,
        connection: &mut PgConnection,
        hold_key: &str,
    ) -> Result<HoldParts, WalletError> {
        let stored = self
            .entry_in(connection, self.event_id_for(hold_key))
            .await?
            .ok_or_else(|| WalletError::HoldNotFound("original reservation not found".into()))?;
        self.hold_parts(&stored, hold_key)
    }
    pub(super) fn hold_parts(
        &self,
        stored: &StoredEvent,
        hold_key: &str,
    ) -> Result<HoldParts, WalletError> {
        if stored.entry.idempotency_key().as_bytes() != hold_key.as_bytes()
            || stored.entry.event().record.source.action != "reserve"
        {
            return Err(WalletError::HoldNotFound(
                "source is not an original reservation".into(),
            ));
        }
        let mut amounts = [0i64; 4];
        for posting in stored.entry.postings() {
            if posting.layer != Layer::Pending || posting.direction != Direction::Debit {
                continue;
            }
            for (index, account) in [self.promo, self.bonus, self.wallet, self.credit_line]
                .into_iter()
                .enumerate()
            {
                if posting.account == account {
                    amounts[index] = amounts[index]
                        .checked_add(posting.amount.to_minor())
                        .ok_or_else(|| crate::error::invalid("hold overflow"))?;
                }
            }
        }
        let p = stored.entry.provenance();
        Ok((
            amounts[0],
            amounts[1],
            amounts[2],
            amounts[3],
            p.actor.as_ref().map(|s| s.as_str().into()),
            p.correlation.as_ref().map(|s| s.as_str().into()),
        ))
    }
}
