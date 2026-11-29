//! Promotional lots: pin, consume, grant and burn, plus legacy-grant migration.

use crate::accounting::{Action, Intent};

use crate::error::WalletError;

use super::{Receipt, Wallet, currency, description_of, idem, positive, stored_receipt};
use sqlx::Row;
use time::{Date, OffsetDateTime};
use uuid::Uuid;

impl Wallet {
    /// The promo draw-pinning [`hold`](Self::hold) and
    /// [`hold_for_key`](Self::hold_for_key) run inside the hold's transaction:
    /// walks this organization's open lots in deterministic draw order —
    /// soonest expiry first, never-expiring last — decrements each lot's
    /// `remaining_minor` by what the hold's promo share takes from it, and
    /// records each pick in `promo_draws` so the settlement debits the rows
    /// admission named (issue #609).
    ///
    /// The caller already computed `promo_minor` from the ledger's own pool
    /// availability inside this same transaction, so the lots' rows and the
    /// pool agree by construction: `FOR UPDATE` serializes the decrement
    /// against a racing hold's allocation and against the expiry pass, and the
    /// lot's `CHECK (remaining_minor >= 0)` is the last-line guard a stale read
    /// could never over-draw.
    pub(super) async fn pin_promo_draws_in(
        &self,
        tx: &mut crate::FinancialOp,
        hold_key: &str,
        promo_minor: i64,
    ) -> Result<(), WalletError> {
        let Some(organization) = self.organization_id_hint_in(tx.connection()).await? else {
            // A bare ledger schema has no oxsum rows at all: the promo pool
            // stays empty there and `pool_split` would never take from it, so
            // reaching here means the model world asked for promo money it
            // cannot name — an internal contradiction, not user error.
            return Err(WalletError::InvalidInput(
                "promo draws need an organization".into(),
            ));
        };
        let mut left = promo_minor;
        // Lock in the allocation's own order so two racing holds cannot
        // deadlock: both walk the same list in the same order. An open lot is
        // pinnable even past its `expires_at`: the ledger pool counts its
        // remainder until the expiry pass burns it, so the pin and the split
        // must agree — and pinning a due lot first is exactly the
        // most-restricted-money-first order the pools draw in. The pass closes
        // the row under the same `FOR UPDATE`; a settlement that releases into
        // the closed lot burns rather than refunds.
        let lots = sqlx::query(
            "SELECT lot_id, remaining_minor FROM oxsum.promo_lots \
             WHERE organization_id = $1 AND closed_at IS NULL AND remaining_minor > 0 \
             ORDER BY expires_at ASC NULLS LAST, lot_id FOR UPDATE",
        )
        .bind(organization)
        .fetch_all(tx.connection())
        .await?;
        for lot in &lots {
            if left <= 0 {
                break;
            }
            let lot_id: Uuid = lot.try_get("lot_id")?;
            let remaining: i64 = lot.try_get("remaining_minor")?;
            let take = left.min(remaining);
            sqlx::query(
                "UPDATE oxsum.promo_lots SET remaining_minor = remaining_minor - $2 \
                 WHERE lot_id = $1",
            )
            .bind(lot_id)
            .bind(take)
            .execute(tx.connection())
            .await?;
            sqlx::query(
                "INSERT INTO oxsum.promo_draws (hold_key, tenant_id, lot_id, amount_minor) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(hold_key)
            .bind(&self.tenant_id)
            .bind(lot_id)
            .bind(take)
            .execute(tx.connection())
            .await?;
            left -= take;
        }
        if left > 0 {
            // The ledger's pool availability and the lots' rows drifted apart —
            // the invariant tests check — so the hold cannot name the lots its
            // promo share funds. Refusing is honest; drawing unattributed
            // promo would let settlement pick a different lot than admission.
            return Err(WalletError::InsufficientFunds);
        }
        Ok(())
    }
    /// The draw-consumption [`settle`](Self::settle) and
    /// [`settle_in`](Self::settle_in) run inside the settlement's transaction
    /// *before* the entry appends: walks the hold's pinned `promo_draws` in
    /// the order admission took them, marks each row's
    /// `charged_minor`/`released_minor` (summing to its `amount_minor`
    /// exactly), and returns each released share to its lot while the lot is
    /// still open — or totals it for the caller to burn after the entry lands,
    /// because only the release's pending credits let the burn's settled debit
    /// keep `FundedReservations`. Returns the amount to burn via
    /// [`burn_promo_in`](Self::burn_promo_in); 0 when every released share
    /// went home.
    ///
    /// `promo_charged` is `min(actual, promo_held)`: the promo part of the
    /// charge the entry writes. A drawn-from closed lot burns rather than
    /// refunds — expiry and correction never turn promo into cash (issue
    /// #609).
    pub(super) async fn consume_promo_draws_in(
        &self,
        tx: &mut crate::FinancialOp,
        hold_key: &str,
        promo_held: i64,
        actual_minor: i64,
    ) -> Result<i64, WalletError> {
        if promo_held <= 0 {
            return Ok(0);
        }
        let promo_charged = actual_minor.min(promo_held);
        let mut charge_left = promo_charged;
        let draws = sqlx::query(
            "SELECT d.lot_id, d.amount_minor, l.closed_at \
             FROM oxsum.promo_draws d JOIN oxsum.promo_lots l ON l.lot_id = d.lot_id \
             WHERE d.hold_key = $1 AND d.charged_minor IS NULL \
             ORDER BY l.expires_at ASC NULLS LAST, d.lot_id \
             FOR UPDATE OF d, l",
        )
        .bind(hold_key)
        .fetch_all(tx.connection())
        .await?;
        let mut burn = 0i64;
        for draw in &draws {
            let lot_id: Uuid = draw.try_get("lot_id")?;
            let reserved: i64 = draw.try_get("amount_minor")?;
            let charged = charge_left.min(reserved);
            charge_left -= charged;
            let released = reserved - charged;
            sqlx::query(
                "UPDATE oxsum.promo_draws SET charged_minor = $2, released_minor = $3 \
                 WHERE hold_key = $1 AND lot_id = $4",
            )
            .bind(hold_key)
            .bind(charged)
            .bind(released)
            .bind(lot_id)
            .execute(tx.connection())
            .await?;
            if released > 0 {
                let closed: Option<OffsetDateTime> = draw.try_get("closed_at")?;
                if closed.is_none() {
                    // Open lot: the released share returns to the row it was
                    // pinned on — the deterministic un-draw.
                    sqlx::query(
                        "UPDATE oxsum.promo_lots SET remaining_minor = remaining_minor + $2 \
                         WHERE lot_id = $1",
                    )
                    .bind(lot_id)
                    .bind(released)
                    .execute(tx.connection())
                    .await?;
                } else {
                    // Expired or cancelled: the released share can never be
                    // spent or refunded — the caller burns it to
                    // `Equity:PromoExpiry` once the release has landed.
                    burn += released;
                }
            }
        }
        Ok(burn)
    }
    /// The promo-leg grant a bundle fulfillment or an admin grant posts:
    /// `debit Adjustments / credit Promo`, booked inside the caller's
    /// transaction beside the `promo_lots` row it belongs to. `source` and
    /// `source_ref` are the lot's provenance and idempotency anchor — the
    /// unique pair makes a replayed grant a no-op; `expires_at` of `NULL`
    /// never expires.
    ///
    /// Returns `(lot_id, receipt)`; a replay finds the standing lot and its
    /// standing entry through the anchors rather than granting twice.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn grant_promo_lot_in(
        &self,
        tx: &mut crate::FinancialOp,
        organization: Uuid,
        source: &str,
        source_ref: &str,
        ledger_key: &str,
        minor: i64,
        expires_at: Option<OffsetDateTime>,
        on: Date,
    ) -> Result<(Uuid, Receipt), WalletError> {
        let amt = positive(minor)?;
        // The grant inserts a promo_lots row; the append lock goes first so a
        // hold scanning the organization's lots cannot hold the append lock
        // while waiting on this grant's uncommitted row (issue #723).
        self.lock_append_in(tx).await?;
        // Replay first: the standing lot answers with its own id and the entry
        // id its grant landed under — the anchors make the pair a fact.
        if let Some(row) = sqlx::query(
            "SELECT lot_id FROM oxsum.promo_lots \
             WHERE organization_id = $1 AND source = $2 AND source_ref = $3",
        )
        .bind(organization)
        .bind(source)
        .bind(source_ref)
        .fetch_optional(tx.connection())
        .await?
        {
            let lot_id: Uuid = row.try_get("lot_id")?;
            let receipt = match self
                .entry_in(tx.connection(), self.event_id_for(ledger_key))
                .await?
            {
                Some(stored) => stored_receipt(&stored),
                None => {
                    return Err(WalletError::InvalidInput(
                        "the promo grant's ledger entry is missing".into(),
                    ));
                }
            };
            return Ok((lot_id, receipt));
        }
        let lot_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO oxsum.promo_lots\
             (lot_id, organization_id, source, source_ref, amount_minor, remaining_minor, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $5, $6)",
        )
        .bind(lot_id)
        .bind(organization)
        .bind(source)
        .bind(source_ref)
        .bind(amt.to_minor())
        .bind(expires_at)
        .execute(tx.connection())
        .await?;
        let receipt = self
            .append_in(
                tx,
                Intent::new(self.event_id_for(ledger_key), idem(ledger_key)?, on)
                    .for_action(Action::PromoGrant)
                    .with_description(description_of("promo lot grant")?)
                    .debit(self.adjustments, amt, currency())
                    .credit(self.promo, amt, currency()),
            )
            .await?;
        Ok((lot_id, receipt))
    }
    /// The burn posting an expiry or a cancellation writes: `debit Promo /
    /// credit PromoExpiry`, a net-zero move out of the spendable pool that can
    /// never return to refundable money (issue #609). `burn_key` names the
    /// event — `promo-expire:<lot>` or `promo-cancel:<lot>` — so a replayed
    /// pass posts the same entry once. Runs inside the caller's transaction
    /// beside the lot's own close, so the burn and the row update commit or
    /// roll back together.
    pub(crate) async fn burn_promo_in(
        &self,
        tx: &mut crate::FinancialOp,
        burn_key: &str,
        minor: i64,
        on: Date,
    ) -> Result<Receipt, WalletError> {
        let amt = positive(minor)?;
        self.append_in(
            tx,
            Intent::new(self.event_id_for(burn_key), idem(burn_key)?, on)
                .for_action(Action::PromoExpiry)
                .with_description(description_of("promo lot expired")?)
                .debit(self.promo, amt, currency())
                .credit(self.promo_expiry, amt, currency()),
        )
        .await
    }
}
