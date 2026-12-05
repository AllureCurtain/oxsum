//! Exceptions for solana.
use super::pricing::{
    RAIL_SOLANA, SOLANA_DEFER_COUNT_WINDOW_SECS, SOLANA_LONG_DEFER_AGE_HOURS,
    SOLANA_LONG_DEFER_WINDOWS,
};
use super::records;
use super::records::{SolanaExceptionDeposit, status};
use crate::db::Db;
use crate::error::WalletError;
use sqlx::Row;
use uuid::Uuid;

// SECTION exceptions
impl Db {
    /// The operator's screening queue (issue #1144): every `flagged` solana
    /// deposit, newest first — the deposits a payer hit parked before credit.
    /// The row shape is the same [`AdminDeposit`] the money-in view lists;
    /// `meta.screening` carries the verdict detail a reviewer reads. #1142's
    /// broader exception queue lands on this same `flagged` status — this is
    /// the deposit-level half, shipped ahead of the queue's filters.
    pub async fn admin_flagged_solana_deposits(
        &self,
        limit: i64,
    ) -> Result<Vec<crate::AdminDeposit>, WalletError> {
        let rows = sqlx::query(
            "SELECT d.deposit_id, d.organization_id, o.name AS organization, d.rail, \
                    d.payment_ref, d.amount_minor, d.received_minor, d.status, \
                    d.entry_id, d.reversal_entry_id, d.reversed_at, d.created_at, \
                    d.meta->>'refundStatus' AS refund_status, \
                    (d.meta->>'disputedAt')::timestamptz AS disputed_at, \
                    d.meta->'screening' AS screening \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.rail = $1 AND d.status = 'flagged' \
             ORDER BY d.created_at DESC, d.deposit_id DESC \
             LIMIT $2",
        )
        .bind(RAIL_SOLANA)
        .bind(limit)
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|row| {
                Ok(crate::AdminDeposit {
                    deposit_id: row.try_get("deposit_id")?,
                    organization_id: row.try_get("organization_id")?,
                    organization: row.try_get("organization")?,
                    rail: row.try_get("rail")?,
                    payment_ref: row.try_get("payment_ref")?,
                    amount_minor: row.try_get("amount_minor")?,
                    received_minor: row.try_get("received_minor")?,
                    status: row.try_get("status")?,
                    entry_id: row.try_get("entry_id")?,
                    reversal_entry_id: row.try_get("reversal_entry_id")?,
                    reversed_at: row.try_get("reversed_at")?,
                    refund_status: row.try_get("refund_status")?,
                    disputed_at: row.try_get("disputed_at")?,
                    screening: row.try_get("screening")?,
                    created_at: row.try_get("created_at")?,
                })
            })
            .collect()
    }

    /// The rail's operator-health snapshot (issue #1145): the per-status
    /// deposit counts the `solana_exception_queue_depth{status}` gauge emits,
    /// plus the paid-but-uncredited figure — deposits whose `confirmed` state
    /// means the chain validated a paying transaction yet the ledger credit
    /// never landed (a crash between the `confirmed` and `credited` writes).
    /// The poll emits this every pass so a scrape reads the same view the
    /// pass worked from, not a point-in-time query of its own.
    ///
    /// `(status_counts, paid_uncredited, paid_uncredited_oldest_secs)` —
    /// `paid_uncredited` is the number of `confirmed` rows (the only
    /// "verified on-chain, not credited" state the walk produces),
    /// `paid_uncredited_oldest_secs` the age in seconds since the oldest
    /// one's `updated_at` — the row's own clock, the closest durable figure
    /// to the chain's `blockTime` the table records — `None` when there is
    /// none. `long_deferred` is the `pending` rows whose defer signal crossed
    /// the concern line: a `deferCount` of at least
    /// [`SOLANA_LONG_DEFER_WINDOWS`] distinct counting windows, or a
    /// `firstDeferredAt` older than [`SOLANA_LONG_DEFER_AGE_HOURS`] (issues
    /// #1209, #1212) — a deferred verdict is a signal, not a status, so the
    /// count is the only place a stuck verify surfaces.
    pub async fn solana_deposit_health(
        &self,
    ) -> Result<(Vec<(String, i64)>, i64, Option<i64>, i64), WalletError> {
        let status_counts: Vec<(String, i64)> = sqlx::query_as(
            "SELECT status, count(*) FROM oxsum.deposits \
             WHERE rail = $1 GROUP BY status",
        )
        .bind(RAIL_SOLANA)
        .fetch_all(self.pool())
        .await?;
        let (paid_uncredited, oldest): (i64, Option<i64>) = sqlx::query_as(
            "SELECT count(*), \
                    max(EXTRACT(EPOCH FROM (now() - updated_at)))::bigint \
             FROM oxsum.deposits \
             WHERE rail = $1 AND status = 'confirmed'",
        )
        .bind(RAIL_SOLANA)
        .fetch_one(self.pool())
        .await?;
        let long_deferred: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM oxsum.deposits \
             WHERE rail = $1 AND status = 'pending' \
               AND (COALESCE((meta->>'deferCount')::int, 0) >= $2 \
                    OR (meta->>'firstDeferredAt')::timestamptz \
                       <= now() - make_interval(hours => $3::int))",
        )
        .bind(RAIL_SOLANA)
        .bind(SOLANA_LONG_DEFER_WINDOWS)
        .bind(SOLANA_LONG_DEFER_AGE_HOURS)
        .fetch_one(self.pool())
        .await?;
        Ok((status_counts, paid_uncredited, oldest, long_deferred))
    }

    /// Records a deferred verify against a still-`pending` row. Every defer
    /// stamps `meta.lastDeferredAt` (and `firstDeferredAt` once), but
    /// `meta.deferCount` grows at most once per
    /// [`SOLANA_DEFER_COUNT_WINDOW_SECS`]: a bump stamps `meta.deferCountedAt`
    /// and the next one waits until that stamp is a window old (issue #1212).
    /// The 15 s poll and a customer re-pressing confirm defer the same row
    /// many times a minute; counting each verdict made a short outage read as
    /// a stuck deposit. A row counted before the window existed (no
    /// `deferCountedAt`) restarts at 1 so its per-verdict legacy figure does
    /// not trip the alert. A long-deferred intent is a signal, not a verdict —
    /// [`solana_deposit_health`](Self::solana_deposit_health) surfaces it
    /// without the sweep ever touching it. No status, and no `updated_at`,
    /// changes here (issue #1209 follow-up).
    pub(super) async fn record_solana_defer(&self, deposit_id: Uuid) {
        if let Err(error) = sqlx::query(
            "UPDATE oxsum.deposits \
             SET meta = meta || jsonb_build_object( \
                     'lastDeferredAt', now(), \
                     'firstDeferredAt', COALESCE(meta->>'firstDeferredAt', \
                                                to_char(now(), 'YYYY-MM-DD\"T\"HH24:MI:SSZ'))) \
                 || CASE \
                      WHEN meta->>'deferCountedAt' IS NULL THEN \
                        jsonb_build_object('deferCount', 1, 'deferCountedAt', now()) \
                      WHEN (meta->>'deferCountedAt')::timestamptz \
                           <= now() - make_interval(secs => $3::double precision) THEN \
                        jsonb_build_object( \
                          'deferCount', COALESCE((meta->>'deferCount')::int, 0) + 1, \
                          'deferCountedAt', now()) \
                      ELSE '{}'::jsonb \
                    END \
             WHERE deposit_id = $1 AND rail = $2 AND status = 'pending'",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .bind(SOLANA_DEFER_COUNT_WINDOW_SECS as f64)
        .execute(self.pool())
        .await
        {
            // The signal must never break the credit walk — a failed stamp is
            // noise in the log, not a changed verdict.
            tracing::warn!(%deposit_id, error = %error, "could not stamp the solana defer");
        }
    }

    /// Moves a Solana deposit to `expired` — the poll's outcome once
    /// `meta.expiresAt` has passed without a matching transfer, a no-op on a
    /// deposit that already ended its walk. Only a `pending` row expires:
    /// `confirmed` means the chain validated a paying transaction whose
    /// credit has not landed yet — expiring it would bury real money the
    /// exception surface exists to recover (issue #1174).
    pub async fn expire_solana_deposit(&self, deposit_id: Uuid) -> Result<(), WalletError> {
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = 'expired', updated_at = now(), \
                 meta = meta || jsonb_build_object('expiredAt', now()) \
             WHERE deposit_id = $1 AND rail = $2 AND status = 'pending'",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// The operator exception queue (issue #1142): solana deposits in the
    /// exception statuses, newest first. `status` narrows to one of
    /// [`status::EXCEPTIONS`]; `after` resumes the keyset walk at the cursor
    /// the previous page answered.
    ///
    /// Read-only: the queue is what the rail marked and the refund lifecycle
    /// walked; nothing here moves money — the multisig payout is out-of-band
    /// by design.
    pub async fn solana_exception_deposits(
        &self,
        status: Option<&str>,
        limit: i64,
        after: Option<(time::OffsetDateTime, Uuid)>,
    ) -> Result<Vec<SolanaExceptionDeposit>, WalletError> {
        let rows = sqlx::query(
            "SELECT d.deposit_id, d.organization_id, o.name AS organization, \
                    d.status, d.payment_ref, d.amount_minor, d.received_minor, \
                    d.entry_id, d.facilitator_tx_hash, d.meta, \
                    d.created_at, d.updated_at \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.rail = $1 \
               AND ($2::text IS NULL AND d.status = ANY($3) OR d.status = $2) \
               AND ($4::timestamptz IS NULL \
                    OR (d.created_at, d.deposit_id) < ($4, $5)) \
             ORDER BY d.created_at DESC, d.deposit_id DESC \
             LIMIT $6",
        )
        .bind(RAIL_SOLANA)
        .bind(status)
        .bind(status::EXCEPTIONS)
        .bind(after.map(|(at, _)| at))
        .bind(after.map(|(_, id)| id))
        .bind(limit)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(records::exception_from_row).collect()
    }

    /// The reconciliation export's row set (issue #1149): every solana
    /// deposit whose `created_at` falls inside `[from, to)` — all statuses,
    /// not only the exception ones, because a line-by-line vault
    /// reconciliation wants the credited rows too. Ordered oldest first so
    /// the CSV reads chronologically; bounded at `limit` — the route layers
    /// the truncation marker on top.
    pub async fn solana_deposits_window(
        &self,
        from: time::OffsetDateTime,
        to: time::OffsetDateTime,
        limit: i64,
    ) -> Result<Vec<SolanaExceptionDeposit>, WalletError> {
        let rows = sqlx::query(
            "SELECT d.deposit_id, d.organization_id, o.name AS organization, \
                    d.status, d.payment_ref, d.amount_minor, d.received_minor, \
                    d.entry_id, d.facilitator_tx_hash, d.meta, \
                    d.created_at, d.updated_at \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.rail = $1 AND d.created_at >= $2 AND d.created_at < $3 \
             ORDER BY d.created_at, d.deposit_id \
             LIMIT $4",
        )
        .bind(RAIL_SOLANA)
        .bind(from)
        .bind(to)
        .bind(limit)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(records::exception_from_row).collect()
    }

    /// Which of `signatures` already name a recorded solana deposit — the
    /// scan's match set (issue #1149): an on-chain signature that paid
    /// `payTo` but appears nowhere in `facilitator_tx_hash` is money that
    /// arrived with no intent. The comparison is exact-string over the whole
    /// rail — the `deposits_solana_tx_hash` index makes it cheap.
    pub async fn solana_recorded_signatures(
        &self,
        signatures: &[String],
    ) -> Result<std::collections::HashSet<String>, WalletError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT facilitator_tx_hash FROM oxsum.deposits \
             WHERE rail = $1 AND facilitator_tx_hash = ANY($2)",
        )
        .bind(RAIL_SOLANA)
        .bind(signatures)
        .fetch_all(self.pool())
        .await?;
        Ok(rows.into_iter().collect())
    }

    /// One solana deposit as its own organization sees it — the customer side
    /// of the exception surface: a `refund_pending` row is where their
    /// refund-address form writes. `None` when the deposit is not the
    /// organization's to read.
    pub async fn solana_deposit_for(
        &self,
        organization_id: Uuid,
        deposit_id: Uuid,
    ) -> Result<Option<SolanaExceptionDeposit>, WalletError> {
        let row = sqlx::query(
            "SELECT d.deposit_id, d.organization_id, o.name AS organization, \
                    d.status, d.payment_ref, d.amount_minor, d.received_minor, \
                    d.entry_id, d.facilitator_tx_hash, d.meta, \
                    d.created_at, d.updated_at \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.rail = $1 AND d.deposit_id = $2 AND d.organization_id = $3",
        )
        .bind(RAIL_SOLANA)
        .bind(deposit_id)
        .bind(organization_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(|row| records::exception_from_row(&row)).transpose()
    }

    /// The organization's own solana deposits in the exception statuses —
    /// the customer Topup surface's "your deposit needs attention" list,
    /// newest first.
    pub async fn solana_exception_deposits_for(
        &self,
        organization_id: Uuid,
        limit: i64,
    ) -> Result<Vec<SolanaExceptionDeposit>, WalletError> {
        let rows = sqlx::query(
            "SELECT d.deposit_id, d.organization_id, o.name AS organization, \
                    d.status, d.payment_ref, d.amount_minor, d.received_minor, \
                    d.entry_id, d.facilitator_tx_hash, d.meta, \
                    d.created_at, d.updated_at \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.rail = $1 AND d.organization_id = $2 \
               AND d.status = ANY($3) \
             ORDER BY d.created_at DESC, d.deposit_id DESC \
             LIMIT $4",
        )
        .bind(RAIL_SOLANA)
        .bind(organization_id)
        .bind(status::EXCEPTIONS)
        .bind(limit)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(records::exception_from_row).collect()
    }
}
