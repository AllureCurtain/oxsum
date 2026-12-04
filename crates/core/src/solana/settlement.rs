//! Settlement for solana.
use super::chain::ScreenVerdict;
use super::pricing::RAIL_SOLANA;
use super::records::{SolanaCredit, SolanaVerification, status};
use super::terms::SolanaRailVerifier;
use crate::db::Db;
use crate::error::WalletError;
use crate::wallet::Wallet;
use crate::webhooks::DEPOSIT_CREDITED;
use crate::x402::RailVerifier;
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

// SECTION settlement
impl Db {
    /// Verifies and credits a `pending` solana deposit — or an `expired` one
    /// the expiry sweep may have flipped ahead of an on-time payment it never
    /// verified (issue #1174): an `expired` row still runs the verify, and a
    /// payment whose `blockTime` precedes `expiresAt` rescues `expired →
    /// pending` inside the credit's own `FOR UPDATE` transaction — atomically
    /// covering both a row read `expired` and one the sweep flipped while the
    /// verify was in flight — while a still-unpaid row keeps `expired` and a
    /// late one re-marks `late`. The poll pass and the confirm route share
    /// this walk. The deposit row is read unlocked, the `reference` in `meta`
    /// drives `verifier.verify_locked`, and the verdict writes inside a short
    /// transaction that re-claims the row `FOR UPDATE`:
    ///
    /// - **Honoring** — the located transaction's signature is recorded in
    ///   `facilitator_tx_hash`, the ledger credit runs under
    ///   `solana:<signature>`, and the row lands `credited` — or `overpaid`
    ///   when `delivered > expected`, the exception marker that keeps the
    ///   surplus visible in the queue while `entry_id` still proves the
    ///   credit (issue #1142). A replayed poll or a raced confirm replays the
    ///   standing receipt, never a second credit.
    /// - **Short** — a paying transfer was located but delivered under the
    ///   asked amount in the locked asset's base units: the row marks
    ///   `underpaid` with the delivered figures, no credit runs, and the
    ///   deposit waits for the exception queue's pull-payment refund instead
    ///   of polling forever.
    /// - **Late** — the located transfer's on-chain `blockTime` is at/after
    ///   the intent's `expiresAt`: the row marks `late` the same way — the
    ///   refusal that used to loop `pending` every pass now has a name.
    ///
    /// `received_minor` records the asset units the chain delivered converted
    /// back at the locked rate; on `underpaid`/`late` it is the shortfall or
    /// the refused figure for a human, never auto-patched.
    ///
    /// A verification failure (no matching transfer yet, or a dishonoring
    /// one) is `Err(Forbidden)` — the poll surfaces it as "not paid yet" and
    /// the confirm route refuses the submission.
    pub async fn credit_solana_deposit(
        &self,
        wallet: &Wallet,
        deposit_id: Uuid,
        verifier: &SolanaRailVerifier,
        on: time::Date,
    ) -> Result<SolanaCredit, WalletError> {
        // Read the intent without a lock first — the chain round-trips the
        // verify needs (findReference + getTransaction) must not run inside a
        // `FOR UPDATE` window, where they would hold the deposit row's lock
        // across two network calls (issue #1128). The verify is pure read; the
        // state is re-checked under a short transaction before anything writes.
        let row = sqlx::query(
            "SELECT organization_id, amount_minor, status, payment_ref, meta \
             FROM oxsum.deposits \
             WHERE deposit_id = $1 AND rail = $2",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .fetch_optional(self.pool())
        .await?;
        let Some(row) = row else {
            return Ok(SolanaCredit::Settled);
        };
        let organization_id: Uuid = row.try_get("organization_id")?;
        let amount_minor: i64 = row.try_get("amount_minor")?;
        let status: String = row.try_get("status")?;
        let payment_ref: String = row.try_get("payment_ref")?;
        let meta: serde_json::Value = row.try_get("meta")?;
        // `pending` and `expired` proceed — `confirmed`/`credited` is done and
        // the exception statuses are terminal queue markers. `expired` still
        // verifies because the sweep may have flipped the row ahead of an
        // on-time payment it never saw — the 257th intent past a pass's
        // `LIMIT 256`, a row a second unleadered instance expired mid-verify,
        // or the same gap inside this walk between the unlocked read and the
        // `FOR UPDATE` re-check below (issue #1174). The expiry verdict is the
        // paying transaction's own `blockTime`, judged after verify: a payment
        // on-chain before `expiresAt` credits even from `expired`, a late one
        // re-marks `late`, and a still-unpaid row keeps its `expired` — the
        // sweep's original verdict stands. A `flagged` row names its own
        // verdict rather than folding into `Settled`: the confirm route turns
        // it into a named conflict, never the 404 a caller would read as
        // still-settling (issue #1184).
        if status == status::FLAGGED {
            return Ok(SolanaCredit::Flagged);
        }
        if status != "pending" && status != "expired" {
            return Ok(SolanaCredit::Settled);
        }
        // Verify under the terms this intent locked in `meta` — its own
        // promise, not the deployment's live config, so a mid-flight
        // OXSUM_SOLANA_* change cannot reprice or re-target it (issue #1127).
        let payment = match verifier
            .verify_locked(payment_ref.as_bytes(), Some(amount_minor), &meta)
            .await
        {
            SolanaVerification::Honoring(payment) | SolanaVerification::Short(payment) => payment,
            // The chain provably has no honoring transfer — the only verdict
            // the expiry sweep may act on (issue #1174).
            SolanaVerification::Unpaid => return Ok(SolanaCredit::Unpaid),
            // The walk could not reach a verdict (a lookup failure or an
            // unconfirmable candidate) — defer, never expire (issue #1174).
            SolanaVerification::Deferred => {
                self.record_solana_defer(deposit_id).await;
                return Ok(SolanaCredit::Deferred);
            }
        };
        // The under/over verdict is in the locked asset's base units —
        // lamports for `sol`, the mint's units for SPL (issue #1142).
        let short = payment.context["delivered"].as_i64() < payment.context["expected"].as_i64();
        // Expiry is the chain's clock, not the server's (issue #1128): a
        // payment is late only when its `blockTime` is at/after the intent's
        // `expiresAt`. A `blockTime` the chain did not report is treated as
        // unverifiable timing and refused — never silently accepted. The
        // `late` mark precedes the `underpaid` one: a late transfer is
        // refundable whatever it delivered, and `meta` still records the
        // shortfall for the queue.
        let expires_at = meta["expiresAt"].as_str().and_then(|s| {
            time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()
        });
        let block_time = payment.context["blockTime"].as_i64();
        let late = match (expires_at, block_time) {
            (Some(expiry), Some(bt)) => time::OffsetDateTime::from_unix_timestamp(bt)
                .map(|b| b >= expiry)
                .unwrap_or(true),
            (Some(_), None) => {
                // Missing blockTime = unverifiable timing — defer, never
                // unpaid (issue #1174). The confirm route still reads a
                // refusal through its Deferred arm.
                tracing::warn!(
                    %deposit_id,
                    "the chain did not report a blockTime; the verify defers"
                );
                self.record_solana_defer(deposit_id).await;
                return Ok(SolanaCredit::Deferred);
            }
            _ => false,
        };
        if late {
            self.mark_solana_exception(deposit_id, status::LATE, &payment.payer, &payment.context)
                .await?;
            return Ok(SolanaCredit::Late);
        }
        if short {
            self.mark_solana_exception(
                deposit_id,
                status::UNDERPAID,
                &payment.payer,
                &payment.context,
            )
            .await?;
            return Ok(SolanaCredit::Underpaid);
        }
        // Pre-credit sanctions screening on every debited funding party
        // (issues #1144, #1178): each address the transfer debited — the
        // funding source(s) and the fee payer, or every debited token
        // account's owner — is checked once the payment is otherwise
        // creditable, so a sanctioned source cannot launder through a clean
        // relayer's fee-only debit. A late or mistimed transfer is refused
        // above before the screen ever runs, so the review queue only ever
        // parks payments that *would* have credited. `Flagged` parks the row
        // at `flagged` — never credited, never auto-refunded — with
        // `meta.screening` recording the verdict. `TemporarilyUnavailable`
        // leaves the row `pending`: a screening service that cannot answer
        // is not a clear, and deny-until-cleared refuses to book unscreened
        // money, so the next pass retries. The screen runs outside any row
        // lock, the same read-only footing the chain RPCs already take.
        match verifier.screen_payer(&payment).await {
            ScreenVerdict::Clear => {}
            ScreenVerdict::Flagged {
                source,
                reason,
                address,
            } => {
                self.flag_solana_deposit(deposit_id, &meta, &payment, &source, &reason, &address)
                    .await?;
                // The flag is a named verdict, not "nothing settled": the
                // confirm route answers a `flagged` conflict the customer's
                // status line maps onto the held-for-review copy, and the
                // operator's queue is where the review happens (issue
                // #1184).
                return Ok(SolanaCredit::Flagged);
            }
            ScreenVerdict::TemporarilyUnavailable => {
                // A screening non-answer is NOT unpaid — defer so the row
                // stays pending for the next pass and never feeds the expiry
                // sweep (issue #1174).
                self.record_solana_defer(deposit_id).await;
                return Ok(SolanaCredit::Deferred);
            }
        }
        // Record the located signature before the credit runs — the chain's
        // own idempotency anchor, durable whether the credit lands this pass.
        let settlement = match verifier.settle(&payment).await {
            Ok(settlement) => settlement,
            // A settle refusal is NOT unpaid — defer, never expire (issue
            // #1174). The confirm route still reads a refusal via Deferred.
            Err(refusal) => {
                tracing::warn!(
                    %deposit_id,
                    reason = %refusal.reason,
                    "the settle refused; the deposit stays pending"
                );
                self.record_solana_defer(deposit_id).await;
                return Ok(SolanaCredit::Deferred);
            }
        };
        // The write half: a short transaction re-claims the row FOR UPDATE
        // and re-checks where it landed while the RPC ran. `pending` proceeds;
        // `expired` rescues to `pending` — a sweep may have flipped the row
        // between this walk's unlocked read and now, and the verdict already
        // computed above proved the payment on-time, honoring and screened,
        // so the rescue and the credit are one atomic step (issue #1174);
        // anything else means a raced pass settled or walked it — `Settled`.
        let mut tx = wallet.begin_financial().await?;
        wallet.lock_append_in(&mut tx).await?;
        let current: String = sqlx::query_scalar(
            "SELECT status FROM oxsum.deposits \
             WHERE deposit_id = $1 FOR UPDATE",
        )
        .bind(deposit_id)
        .fetch_one(tx.connection())
        .await?;
        match current.as_str() {
            "pending" => {}
            "expired" => {
                sqlx::query(
                    "UPDATE oxsum.deposits SET status = 'pending', updated_at = now() \
                     WHERE deposit_id = $1 AND status = 'expired'",
                )
                .bind(deposit_id)
                .execute(tx.connection())
                .await?;
            }
            _ => {
                tx.commit().await?;
                return Ok(SolanaCredit::Settled);
            }
        }
        // One signature credits one deposit ever: a transaction carrying two
        // references pays once, so a second intent naming an already-used
        // signature must be refused, not credited in a second organization's
        // ledger (issue #1124). The pre-check gives a clean refusal; the
        // `deposits_solana_tx_hash` partial unique index is the backstop for
        // the race where two intents claim the same signature at once.
        // `SELECT EXISTS` answers bool — a bare `SELECT 1` decodes as INT4 and
        // the i64 scalar read it under would 500 the refusal.
        let already_used: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM oxsum.deposits \
             WHERE rail = $1 AND facilitator_tx_hash = $2 AND deposit_id <> $3)",
        )
        .bind(RAIL_SOLANA)
        .bind(&settlement.tx_hash)
        .bind(deposit_id)
        .fetch_one(tx.connection())
        .await?;
        if already_used {
            return Err(WalletError::Forbidden(
                "the paying transaction already credited another deposit".into(),
            ));
        }
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = 'confirmed', facilitator_tx_hash = $1, \
                 received_minor = $2, updated_at = now() \
             WHERE deposit_id = $3 AND status = 'pending'",
        )
        .bind(&settlement.tx_hash)
        .bind(payment.context["receivedCredits"].as_i64())
        .bind(deposit_id)
        .execute(tx.connection())
        .await
        .map_err(|e| {
            // A unique violation on deposits_solana_tx_hash means a concurrent
            // intent claimed this signature first — a double-spend refusal,
            // not a storage fault.
            if let sqlx::Error::Database(ref db) = e
                && db.code().as_deref() == Some("23505")
            {
                return WalletError::Forbidden(
                    "the paying transaction already credited another deposit".into(),
                );
            }
            WalletError::from(e)
        })?;
        // The credit replays under the signature-derived key: a retried or
        // raced call answers the standing receipt (`is_new: false`), never a
        // second credit.
        let credit_key = format!("solana:{}", settlement.tx_hash);
        let receipt = wallet
            .top_up_in(&mut tx, &credit_key, payment.amount_minor, on)
            .await?;
        // An over-delivery credits the opened amount — never the surplus —
        // and the row lands `overpaid`: the exception marker the queue reads
        // while `entry_id` still proves the credit ran (issue #1142).
        let overpaid = payment.context["delivered"].as_i64() > payment.context["expected"].as_i64();
        let landing = if overpaid {
            status::OVERPAID
        } else {
            "credited"
        };
        // Merge the attributed payer beside the verification figures so every
        // terminal `meta` reads the same (issue #1186): the queue row and the
        // CSV's `payer` column take `meta.payerAddress` from here.
        let flipped = sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = $4, entry_id = $1, \
                 meta = meta || jsonb_build_object( \
                     'signature', $2::text, \
                     'delivered', $5::bigint, \
                     'expected', $6::bigint, \
                     'receivedCredits', $7::bigint, \
                     'payerAddress', $8::text, \
                     'overpaid', $9::boolean), \
                 updated_at = now() \
             WHERE deposit_id = $3 AND status <> 'credited'",
        )
        .bind(*receipt.entry_id.as_uuid())
        .bind(&settlement.tx_hash)
        .bind(deposit_id)
        .bind(landing)
        .bind(payment.context["delivered"].as_i64())
        .bind(payment.context["expected"].as_i64())
        .bind(payment.context["receivedCredits"].as_i64())
        .bind(payment.context["payerAddress"].as_str())
        .bind(overpaid)
        .execute(tx.connection())
        .await?
        .rows_affected();
        if flipped > 0 {
            Self::enqueue_event(
                &mut tx,
                organization_id,
                DEPOSIT_CREDITED,
                json!({
                    "rail": RAIL_SOLANA,
                    "paymentRef": payment_ref,
                    "amountMinor": payment.amount_minor,
                    "signature": settlement.tx_hash,
                    "entryId": receipt.entry_id.as_uuid(),
                }),
            )
            .await?;
            if let Ok(available) = wallet.available_in(tx.connection()).await {
                Self::clear_balance_low(&mut tx, organization_id, available).await?;
            }
        }
        tx.commit().await?;
        Ok(SolanaCredit::Credited(receipt))
    }

    /// Marks a `pending` deposit's terminal exception (`underpaid` or
    /// `late`): records the located signature as spent — the same
    /// `deposits_solana_tx_hash` dedup the credit path relies on, so the
    /// paying transaction cannot be claimed by a second intent — and merges
    /// the verification facts into `meta` for the queue row. An `expired` row
    /// accepts the mark too: the sweep may have flipped the row before this
    /// pass's verify located the transfer, and a late or short payment that
    /// *did* land belongs on the queue, not silently dropped (issue #1174).
    /// The write is status-guarded so a raced pass that already settled the
    /// row simply no-ops, and a signature already claimed elsewhere is the
    /// same `Forbidden` double-spend refusal the credit path answers.
    pub(super) async fn mark_solana_exception(
        &self,
        deposit_id: Uuid,
        marker: &'static str,
        signature: &str,
        context: &serde_json::Value,
    ) -> Result<(), WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let still_open: bool = sqlx::query_scalar(
            "SELECT status IN ('pending', 'expired') FROM oxsum.deposits \
             WHERE deposit_id = $1 FOR UPDATE",
        )
        .bind(deposit_id)
        .fetch_one(tx.connection())
        .await?;
        if !still_open {
            // A raced pass already walked the row — the mark is a no-op, the
            // deposit is where the other verdict left it.
            tx.commit().await?;
            return Ok(());
        }
        let already_used: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM oxsum.deposits \
             WHERE rail = $1 AND facilitator_tx_hash = $2 AND deposit_id <> $3)",
        )
        .bind(RAIL_SOLANA)
        .bind(signature)
        .bind(deposit_id)
        .fetch_one(tx.connection())
        .await?;
        if already_used {
            return Err(WalletError::Forbidden(
                "the paying transaction already credited another deposit".into(),
            ));
        }
        // The same terminal record the credit path merges (issue #1186):
        // `payerAddress` rides beside the figures so the queue row and the
        // CSV's `payer` column attribute the payer the screen or a refund
        // decision needs.
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = $1, facilitator_tx_hash = $2, received_minor = $3, \
                 meta = meta || jsonb_build_object( \
                     'signature', $2::text, \
                     'delivered', $4::bigint, \
                     'expected', $5::bigint, \
                     'receivedCredits', $6::bigint, \
                     'payerAddress', $9::text, \
                     'blockTime', $7::bigint, \
                     'exception', $1::text), \
                 updated_at = now() \
             WHERE deposit_id = $8 AND status IN ('pending', 'expired')",
        )
        .bind(marker)
        .bind(signature)
        .bind(context["receivedCredits"].as_i64())
        .bind(context["delivered"].as_i64())
        .bind(context["expected"].as_i64())
        .bind(context["receivedCredits"].as_i64())
        .bind(context["blockTime"].as_i64())
        .bind(deposit_id)
        .bind(context["payerAddress"].as_str())
        .execute(tx.connection())
        .await
        .map_err(|e| {
            // The signature-claimed race's backstop — see the credit path.
            if let sqlx::Error::Database(ref db) = e
                && db.code().as_deref() == Some("23505")
            {
                return WalletError::Forbidden(
                    "the paying transaction already credited another deposit".into(),
                );
            }
            WalletError::from(e)
        })?;
        tx.commit().await?;
        Ok(())
    }

    /// Parks a verified-but-flagged deposit at `flagged` (issue #1144): the
    /// transfer honored the intent's terms but the payer hit a sanctions
    /// screen, so the money is held for the operator queue — never credited,
    /// never auto-refunded. `meta.screening` records what the screen answered
    /// (`verdict`, `source`, `reason`, the flagged `address`, the screened
    /// `addresses` and `at`, plus the located `signature`) so a reviewer reads
    /// why the row is parked without re-deriving it; `facilitator_tx_hash`
    /// takes the signature too, so the flag and the double-spend index agree
    /// on which transaction is held. The verified figures
    /// (`delivered`/`expected`/`receivedCredits`/`blockTime`) merge alongside
    /// so a later screening-clear credits under the recorded terms without a
    /// second chain round-trip (issue #1184).
    /// The row is re-claimed `FOR UPDATE` inside a short transaction —
    /// a raced credit that already landed or a second flagging pass is a
    /// no-op — and an `expired` row whose payment verified on-time rescues
    /// into the flag the same way (the sweep's unpaid verdict went stale,
    /// issue #1174).
    pub(super) async fn flag_solana_deposit(
        &self,
        deposit_id: Uuid,
        meta: &serde_json::Value,
        payment: &crate::x402::VerifiedPayment,
        source: &str,
        reason: &str,
        flagged_address: &str,
    ) -> Result<(), WalletError> {
        let signature = payment.context["signature"].as_str().unwrap_or_default();
        let payer = payment.context["payerAddress"].as_str().unwrap_or_default();
        // `address` records the party the screen actually flagged — which may
        // be a debited funding source, not the representative `payerAddress`
        // (issue #1204). `addresses` keeps the whole screened set so the walk
        // still reads which wallets it covered (issue #1178); `payerAddress`
        // remains the representative the queue row shows.
        let payers = payment.context["payerAddresses"].clone();
        let at = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default();
        let mut flag_meta = meta.clone();
        flag_meta["screening"] = json!({
            "verdict": "flagged",
            "source": source,
            "reason": reason,
            // The address that actually hit the screen — the record the
            // operator reviews — not the representative `payerAddress`
            // (issue #1204). `addresses` below still lists every party the
            // walk screened; `payerAddress` (recorded beside it) stays the
            // queue's representative.
            "address": flagged_address,
            "payerAddress": payer,
            "addresses": payers,
            "at": at,
        });
        flag_meta["signature"] = json!(signature);
        // The same terminal record the other marks merge (issue #1186): the
        // flagged row records what the chain delivered against the intent's
        // demand — `payerAddress`, `delivered`, `expected`, `receivedCredits`
        // — so the queue row and the CSV's `payer`/`delivered`/`expected`
        // columns read the parked deposit like any other terminal state, and
        // the refund lifecycle can freeze `delivered` as the owed amount
        // (issue #1175).
        flag_meta["payerAddress"] = payment.context["payerAddress"].clone();
        flag_meta["delivered"] = payment.context["delivered"].clone();
        flag_meta["expected"] = payment.context["expected"].clone();
        flag_meta["receivedCredits"] = payment.context["receivedCredits"].clone();
        flag_meta["blockTime"] = payment.context["blockTime"].clone();
        flag_meta["exception"] = json!(status::FLAGGED);
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let still_open: bool = sqlx::query_scalar(
            "SELECT status IN ('pending', 'expired') FROM oxsum.deposits \
             WHERE deposit_id = $1 FOR UPDATE",
        )
        .bind(deposit_id)
        .fetch_one(tx.connection())
        .await?;
        if !still_open {
            // A raced pass already walked the row — the flag is a no-op, the
            // deposit is where the other verdict left it.
            tx.commit().await?;
            return Ok(());
        }
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = 'flagged', facilitator_tx_hash = $1, meta = $2, \
                 received_minor = $5, updated_at = now() \
             WHERE deposit_id = $3 AND rail = $4 AND status IN ('pending', 'expired')",
        )
        .bind(signature)
        .bind(&flag_meta)
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .bind(payment.context["receivedCredits"].as_i64())
        .execute(tx.connection())
        .await
        .map_err(|e| {
            // The signature may already sit on another deposit — flagged or
            // credited: one on-chain transaction still pays at most one
            // deposit (issue #1124's rule holds under screening), and a
            // `deposits_solana_tx_hash` violation is the same Forbidden the
            // credit arm raises, never a storage 500.
            if let sqlx::Error::Database(ref db) = e
                && db.code().as_deref() == Some("23505")
            {
                return WalletError::Forbidden(
                    "the paying transaction already settled another deposit".into(),
                );
            }
            WalletError::from(e)
        })?;
        tx.commit().await?;
        Ok(())
    }
}
