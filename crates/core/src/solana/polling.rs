//! Polling for solana.
use super::pricing::{RAIL_SOLANA, SOLANA_EXPIRY_GRACE_SECS};
use super::records;
use super::records::{SolanaCredit, SolanaExceptionDeposit};
use super::terms::SolanaRailVerifier;
use crate::db::Db;
use crate::error::WalletError;
use uuid::Uuid;

// SECTION polling
impl Db {
    /// One exception-queue row by deposit id — the shape the admin surface
    /// and the refund lifecycle answer. `None` when the deposit does not
    /// exist (whatever its status).
    pub async fn solana_exception_deposit(
        &self,
        deposit_id: Uuid,
    ) -> Result<SolanaExceptionDeposit, WalletError> {
        let row = sqlx::query(
            "SELECT d.deposit_id, d.organization_id, o.name AS organization, \
                    d.status, d.payment_ref, d.amount_minor, d.received_minor, \
                    d.entry_id, d.facilitator_tx_hash, d.meta, \
                    d.created_at, d.updated_at \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.rail = $1 AND d.deposit_id = $2",
        )
        .bind(RAIL_SOLANA)
        .bind(deposit_id)
        .fetch_optional(self.pool())
        .await?;
        row.map(|row| records::exception_from_row(&row))
            .transpose()?
            .ok_or_else(|| WalletError::NotFound("the deposit is not known".into()))
    }

    /// The periodic pass: walks up to 256 `pending` solana deposits, oldest
    /// first, runs `credit_solana_deposit` — whose verdict marks
    /// `underpaid`/`late`/`overpaid` exceptions instead of silently refusing
    /// (issue #1142) — and expires the intents this pass verified unpaid past
    /// their `expiresAt`. Unleadered — each row serializes on its own lock
    /// and the `solana:<signature>` credit key makes a raced pass a replay,
    /// never a double credit.
    ///
    /// The sweep expires *only the rows this pass verified `Unpaid`*, keyed
    /// per row — never a `pending` row it did not verify (issue #1174). Two
    /// unverified-pending shapes exist: the intents a `LIMIT 256` work list
    /// left behind, and the rows a second unleadered instance is mid-verify
    /// on — the old blanket `UPDATE ... expiresAt <= now()` expired both,
    /// burying a payment that had already landed on-chain. Even a wrongly
    /// expired row is not lost: `credit_solana_deposit` re-verifies `expired`
    /// rows and rescues an on-time payment through the ordinary walk, so the
    /// invariant "a payment on-chain before `expiresAt` still credits" holds
    /// whichever side of a race the row lands on.
    ///
    /// Returns `(checked, credited, expired, queued)` counts for the job's
    /// log line — `queued` is the deposits this pass moved onto the exception
    /// queue. The `tenants` map resolves each deposit's organization to its
    /// wallet — the same pattern `recover_x402_credits` uses.
    pub async fn poll_solana_deposits(
        &self,
        verifier: &SolanaRailVerifier,
        tenants: &crate::Tenants,
        on: time::Date,
    ) -> Result<(u64, u64, u64, u64), WalletError> {
        // Fetch the work list first: pending intents, oldest first so a
        // backlog drains in order — every one a candidate, including those
        // past their meta.expiresAt, because the expiry verdict belongs to
        // the paying transaction's blockTime inside credit_solana_deposit.
        // The list is deliberately unlocked: the verify's chain RPCs must
        // never run under row locks (issue #1128), and holding a claim across
        // the whole walk would also deadlock — the credit path re-locks each
        // row on a *different* pooled connection. Multi-instance safety comes
        // from the keyed sweep below plus the `expired`-rescue in
        // credit_solana_deposit, not from exclusion (issue #1174).
        let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT d.deposit_id, d.organization_id \
             FROM oxsum.deposits d \
             WHERE d.rail = $1 AND d.status = 'pending' \
             ORDER BY d.created_at \
             LIMIT 256",
        )
        .bind(RAIL_SOLANA)
        .fetch_all(self.pool())
        .await?;

        let mut credited: u64 = 0;
        let mut queued: u64 = 0;
        // Rows this pass *proved* unpaid — the only ones its expiry sweep may
        // touch (issue #1174). `Deferred` and every Err never land here: a
        // lookup failure, a screening non-answer, an unconfirmable candidate
        // or a settle refusal all defer the row to the next pass, never to
        // the sweep.
        let mut unpaid: Vec<Uuid> = Vec::new();
        // This pass's verify start timestamp — the clock the expiry grace is
        // judged against (issue #1174): a payment that landed just before
        // `expiresAt` may not be finalized-visible yet, so an Unpaid verdict
        // only expires once the verify began at/after `expiresAt + GRACE`.
        let verify_started = time::OffsetDateTime::now_utc();
        for (deposit_id, organization_id) in &rows {
            // Resolve the organization to its wallet — same lookup the route
            // layer runs per request.
            let tenant_id: String = sqlx::query_scalar(
                "SELECT tenant_id FROM oxsum.organizations WHERE organization_id = $1",
            )
            .bind(organization_id)
            .fetch_one(self.pool())
            .await?;
            let wallet = tenants.get(&tenant_id).await?;
            match self
                .credit_solana_deposit(&wallet, *deposit_id, verifier, on)
                .await
            {
                Ok(SolanaCredit::Credited(_)) => credited += 1,
                Ok(SolanaCredit::Underpaid | SolanaCredit::Late | SolanaCredit::Flagged) => {
                    queued += 1;
                }
                Ok(SolanaCredit::Settled) => {}
                // The chain provably has no honoring transfer — the only
                // outcome the sweep may act on.
                Ok(SolanaCredit::Unpaid) => unpaid.push(*deposit_id),
                // Could not reach a verdict — defer to the next pass, never
                // the sweep.
                Ok(SolanaCredit::Deferred) => {}
                // A hard refusal raced the row into another state or is a
                // programming error — log and skip; an unverified row is
                // never expired.
                Err(error) => {
                    tracing::warn!(
                        deposit_id = %deposit_id,
                        error = %error,
                        "the solana deposit credit failed; the row stays pending"
                    );
                }
            }
        }
        // Expire only the intents this pass itself verified unpaid, keyed per
        // row — never a `pending` row it did not walk (issue #1174). The
        // grace guard covers finality lag: a payment that landed just before
        // `expiresAt` may not be finalized-visible yet when the verify runs,
        // so an Unpaid verdict only expires the row when the pass's verify
        // itself began at/after `expiresAt + SOLANA_EXPIRY_GRACE_SECS`.
        let expire_after = verify_started - time::Duration::seconds(SOLANA_EXPIRY_GRACE_SECS);
        let expired_count = if unpaid.is_empty() {
            0
        } else {
            sqlx::query(
                "UPDATE oxsum.deposits \
                 SET status = 'expired', updated_at = now(), \
                     meta = meta || jsonb_build_object('expiredAt', now()) \
                 WHERE rail = $1 AND status = 'pending' AND deposit_id = ANY($2) \
                   AND (meta->>'expiresAt')::timestamptz <= $3",
            )
            .bind(RAIL_SOLANA)
            .bind(&unpaid)
            .bind(expire_after)
            .execute(self.pool())
            .await?
            .rows_affected()
        };
        // Rescue pass (issues #1174, #1209): rows already `expired` whose
        // `expiresAt` fell within the last 24h get re-verified through the
        // same walk — an on-time payment credits, a late one marks `late`,
        // still-unpaid or deferred keeps `expired`. Bounded separately so the
        // rescue cannot starve the live work list. The window is on
        // `expiresAt`, not the row's write time: an intent can only rescue a
        // payment that landed before its own deadline, so anything older is
        // genuinely done.
        //
        // Fairness (issue #1209): every checked row records
        // `meta.rescueCheckedAt` and an attempt count, and the due filter
        // paces checks on a backoff — the first one only a minute after the
        // row was *written* `expired` (`meta.expiredAt`, falling back to
        // `expiresAt` for rows predating the stamp), a just-lapsed payment may
        // still be finalizing, then ~5m, 30m, 2h, 6h, then every 24h for the
        // window's remainder. The `NOT ... ANY($2)` guard keeps the rows this
        // pass itself just expired out of the same pass's rescue — expiring
        // and immediately re-verifying a row is a wasted look. Never-checked
        // rows sort first (`NULLS FIRST`), then the freshest deadline wins.
        let rescue_rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT d.deposit_id, d.organization_id \
             FROM oxsum.deposits d \
             WHERE d.rail = $1 AND d.status = 'expired' \
               AND (d.meta->>'expiresAt')::timestamptz >= now() - interval '24 hours' \
               AND NOT (d.deposit_id = ANY($2)) \
               AND ( \
                   (d.meta->>'rescueCheckedAt' IS NULL \
                    AND COALESCE((d.meta->>'expiredAt')::timestamptz, \
                                 (d.meta->>'expiresAt')::timestamptz) \
                        <= now() - interval '1 minute') \
                   OR (d.meta->>'rescueCheckedAt')::timestamptz <= now() - ( \
                       CASE COALESCE((d.meta->>'rescueAttempts')::int, 0) \
                           WHEN 1 THEN interval '5 minutes' \
                           WHEN 2 THEN interval '30 minutes' \
                           WHEN 3 THEN interval '2 hours' \
                           WHEN 4 THEN interval '6 hours' \
                           ELSE interval '24 hours' \
                       END \
                   ) \
               ) \
             ORDER BY (d.meta->>'rescueCheckedAt')::timestamptz NULLS FIRST, \
                      (d.meta->>'expiresAt')::timestamptz DESC \
             LIMIT 64",
        )
        .bind(RAIL_SOLANA)
        .bind(&unpaid)
        .fetch_all(self.pool())
        .await?;
        let mut rescued: u64 = 0;
        for (deposit_id, organization_id) in &rescue_rows {
            let tenant_id: String = sqlx::query_scalar(
                "SELECT tenant_id FROM oxsum.organizations WHERE organization_id = $1",
            )
            .bind(organization_id)
            .fetch_one(self.pool())
            .await?;
            let wallet = tenants.get(&tenant_id).await?;
            match self
                .credit_solana_deposit(&wallet, *deposit_id, verifier, on)
                .await
            {
                Ok(SolanaCredit::Credited(_)) => {
                    credited += 1;
                    rescued += 1;
                }
                Ok(SolanaCredit::Underpaid | SolanaCredit::Late | SolanaCredit::Flagged) => {
                    queued += 1;
                }
                // Still-unpaid stays expired; deferred/settled leave the row
                // where the verdict left it.
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(
                        deposit_id = %deposit_id,
                        error = %error,
                        "the solana expired-deposit rescue failed; the row stays expired"
                    );
                }
            }
            // Stamp the check regardless of outcome — the attempt consumed
            // the row's slot, so the backoff paces its next turn. A failed
            // stamp only means the row may re-check early, never that a
            // payment is lost.
            sqlx::query(
                "UPDATE oxsum.deposits \
                 SET meta = meta || jsonb_build_object( \
                         'rescueCheckedAt', now()::text, \
                         'rescueAttempts', COALESCE((meta->>'rescueAttempts')::int, 0) + 1), \
                     updated_at = now() \
                 WHERE deposit_id = $1 AND status = 'expired'",
            )
            .bind(deposit_id)
            .execute(self.pool())
            .await?;
        }
        if rescue_rows.len() as u64 > 0 || rescued > 0 {
            tracing::info!(
                checked = rescue_rows.len() as u64,
                rescued,
                "the solana expired-deposit rescue pass ran"
            );
        }
        // `checked` counts the live work list only — the rescue's own figures
        // ride the log line above, not the tuple (issue #1209).
        Ok((rows.len() as u64, credited, expired_count, queued))
    }
}
