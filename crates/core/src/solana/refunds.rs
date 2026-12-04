//! Refunds for solana.
use super::chain::ExpectedPayout;
use super::pricing::RAIL_SOLANA;
use super::records;
use super::records::{SolanaExceptionDeposit, status};
use super::terms::SolanaRailVerifier;
use crate::db::Db;
use crate::error::WalletError;
use crate::webhooks::DEPOSIT_CREDITED;
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

// SECTION refunds
impl Db {
    /// Opens a pull-payment refund on an exception deposit (issue #1142):
    /// `underpaid`/`overpaid`/`late`/`flagged` → `refund_pending`, with
    /// `meta.refund` recording who asked, when and why — and, since issue
    /// #1175, *what*: the frozen `amount`/`asset`/`mint` the payout must
    /// honor. The figure is the exception's own arithmetic, computed from the
    /// meta the marking path recorded: `overpaid` owes only the surplus
    /// (`delivered − expected` — the opened amount already credited, so
    /// refunding the whole `delivered` would hand the customer both credit
    /// and principal); `underpaid`/`late`/`flagged` owe the whole
    /// `delivered`. A row that cannot name an honest amount — no `delivered`
    /// recorded, or a non-positive surplus — refuses the open: the operator
    /// reconciles that row by hand rather than opening a refund the complete
    /// path could never verify.
    ///
    /// Re-requesting an open refund replays the standing row — the same
    /// idempotent answer a double click expects — while a `refunded` deposit
    /// and every non-refundable status is a `Conflict`, and an unknown one a
    /// `NotFound`.
    ///
    /// Nothing moves on-chain: the multisig pays out-of-band by design, and
    /// the row only records that a refund was *opened*.
    pub async fn solana_request_refund(
        &self,
        deposit_id: Uuid,
        requested_by: &str,
        reason: &str,
    ) -> Result<SolanaExceptionDeposit, WalletError> {
        if reason.trim().is_empty() {
            return Err(WalletError::InvalidInput(
                "a refund request needs a reason".into(),
            ));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let row = sqlx::query(
            "SELECT status, meta FROM oxsum.deposits \
             WHERE deposit_id = $1 AND rail = $2 FOR UPDATE",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .fetch_optional(tx.connection())
        .await?;
        let Some(row) = row else {
            return Err(WalletError::NotFound("the deposit is not known".into()));
        };
        let current: String = row.try_get("status")?;
        let meta: serde_json::Value = row.try_get("meta")?;
        if current == status::REFUND_PENDING {
            // A replayed request answers the standing refund.
            tx.commit().await?;
            return self.solana_exception_deposit(deposit_id).await;
        }
        if !status::REFUNDABLE.contains(&current.as_str()) {
            return Err(WalletError::Conflict(format!(
                "a {current} deposit is not refundable"
            )));
        }
        // Freeze the payout's terms at open — the figure the multisig signs
        // and the complete path verifies against. `records::refund_amount_for`
        // returns `None` only when `meta.delivered` was never recorded.
        let amount = records::refund_amount_for(&meta)
            .filter(|amount| *amount > 0)
            .ok_or_else(|| {
                WalletError::Conflict(
                    "the deposit records no refundable amount to open a refund on".into(),
                )
            })?;
        // The asset the refund repays is the one the intent locked — read it
        // off `meta` exactly the way the queue row does.
        let asset = meta["asset"].as_str().map(str::to_owned);
        let mint = meta["splToken"].as_str().map(str::to_owned);
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = 'refund_pending', \
                 meta = meta || jsonb_build_object('refund', \
                     jsonb_build_object( \
                         'requestedBy', $2::text, \
                         'requestedAt', now()::text, \
                         'reason', $3::text, \
                         'amount', $5::bigint, \
                         'asset', $6::text, \
                         'mint', $7::text)), \
                 updated_at = now() \
             WHERE deposit_id = $1 AND status = ANY($4)",
        )
        .bind(deposit_id)
        .bind(requested_by)
        .bind(reason)
        .bind(status::REFUNDABLE)
        .bind(amount)
        .bind(asset)
        .bind(mint)
        .execute(tx.connection())
        .await?;
        tx.commit().await?;
        self.solana_exception_deposit(deposit_id).await
    }

    /// Records the customer's pull-payment refund address on a
    /// `refund_pending` deposit (issue #1142): the rail never derives the
    /// payer — the customer names where the refund goes, validated as a
    /// base58-encoded 32-byte Solana public key. Once an operator approves
    /// the refund the address is frozen — a post-approval edit could redirect
    /// the payout the multisig is about to sign.
    pub async fn solana_set_refund_address(
        &self,
        organization_id: Uuid,
        deposit_id: Uuid,
        address: &str,
    ) -> Result<SolanaExceptionDeposit, WalletError> {
        if records::solana_pubkey(address).is_none() {
            return Err(WalletError::InvalidInput(
                "the refund address is not a base58 Solana public key".into(),
            ));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let row = sqlx::query(
            "SELECT status, meta FROM oxsum.deposits \
             WHERE deposit_id = $1 AND rail = $2 AND organization_id = $3 \
             FOR UPDATE",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .bind(organization_id)
        .fetch_optional(tx.connection())
        .await?;
        // One answer for "never existed" and "not yours" — the org scope is
        // part of the lookup itself.
        let Some(row) = row else {
            return Err(WalletError::NotFound("the deposit is not known".into()));
        };
        let current: String = row.try_get("status")?;
        if current != status::REFUND_PENDING {
            return Err(WalletError::Conflict(format!(
                "a {current} deposit is not awaiting a refund address"
            )));
        }
        let meta: serde_json::Value = row.try_get("meta")?;
        if meta["refund"]["approvedAt"].is_string() {
            return Err(WalletError::Conflict(
                "the refund is already approved; its address is frozen".into(),
            ));
        }
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET meta = meta || jsonb_build_object( \
                     'refundAddress', $2::text, \
                     'refund', COALESCE(meta->'refund', '{}'::jsonb) || \
                         jsonb_build_object('addressedAt', now()::text)), \
                 updated_at = now() \
             WHERE deposit_id = $1 AND status = 'refund_pending'",
        )
        .bind(deposit_id)
        .bind(address.trim())
        .execute(tx.connection())
        .await?;
        tx.commit().await?;
        self.solana_exception_deposit(deposit_id).await
    }

    /// Approves an opened refund (issue #1142): records the approval in
    /// `meta.refund` so the multisig operator knows this refund cleared
    /// review and the payout may be signed. The customer must have named
    /// their refund address first — an approval with nowhere to pay is a
    /// `Conflict`. Approving an already-approved refund replays.
    ///
    /// `screened_address` is the refund address the caller just screened
    /// clear (issue #1184): the approval binds to *that* address, so a
    /// customer edit that lands between the screen and the approval — the
    /// pre-freeze window — is a `Conflict` that makes the caller re-screen
    /// rather than approving an unscreened destination. `None` means the
    /// deployment has no screening gate configured; the standing address is
    /// approved unchanged, exactly as before.
    pub async fn solana_approve_refund(
        &self,
        deposit_id: Uuid,
        approved_by: &str,
        screened_address: Option<&str>,
    ) -> Result<SolanaExceptionDeposit, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let row = sqlx::query(
            "SELECT status, meta FROM oxsum.deposits \
             WHERE deposit_id = $1 AND rail = $2 FOR UPDATE",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .fetch_optional(tx.connection())
        .await?;
        let Some(row) = row else {
            return Err(WalletError::NotFound("the deposit is not known".into()));
        };
        let current: String = row.try_get("status")?;
        if current != status::REFUND_PENDING {
            return Err(WalletError::Conflict(format!(
                "a {current} deposit has no refund to approve"
            )));
        }
        let meta: serde_json::Value = row.try_get("meta")?;
        if !meta["refundAddress"].is_string() {
            return Err(WalletError::Conflict(
                "the customer has not supplied a refund address".into(),
            ));
        }
        if let Some(screened) = screened_address
            && meta["refundAddress"].as_str() != Some(screened)
        {
            // The address changed after the caller screened it — an approval
            // bound to the stale read could pay an unscreened destination.
            // Refuse: the caller reads the standing address, re-screens and
            // approves again.
            return Err(WalletError::Conflict(
                "the refund address changed after it was screened; re-screen and approve again"
                    .into(),
            ));
        }
        if meta["refund"]["approvedAt"].is_string() {
            // The approval stands — a replayed approve answers it.
            tx.commit().await?;
            return self.solana_exception_deposit(deposit_id).await;
        }
        let address_screening = screened_address.map(|address| {
            json!({
                "address": address,
                "verdict": "clear",
                "at": time::OffsetDateTime::now_utc()
                    .format(&time::format_description::well_known::Rfc3339)
                    .unwrap_or_default(),
            })
        });
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET meta = meta || jsonb_build_object('refund', \
                     COALESCE(meta->'refund', '{}'::jsonb) || \
                         jsonb_build_object( \
                             'approvedBy', $2::text, \
                             'approvedAt', now()::text, \
                             'addressScreening', $3::jsonb)), \
                 updated_at = now() \
             WHERE deposit_id = $1 AND status = 'refund_pending'",
        )
        .bind(deposit_id)
        .bind(approved_by)
        .bind(&address_screening)
        .execute(tx.connection())
        .await?;
        tx.commit().await?;
        self.solana_exception_deposit(deposit_id).await
    }

    /// Clears a `flagged` deposit after the operator's manual review and
    /// credits it (issue #1184): the review-then-credit path the screening
    /// hold exists for. This is *manual review*, never a bypass — the flag
    /// parked a transfer that already honored the intent's locked terms
    /// (the `Honoring` verdict is what reached the screen), so the clear
    /// books the verified payment the flag recorded, under the SAME
    /// `solana:<signature>` idempotency key and the SAME `FOR UPDATE` row
    /// discipline the ordinary credit path takes:
    ///
    /// - `flagged` only — every other status is a `Conflict`; an unknown
    ///   deposit a `NotFound`. Nothing auto-clears: only this call moves a
    ///   flagged row forward.
    /// - The ledger credit runs under `solana:<signature>` — the paying
    ///   transaction's own idempotency anchor — so a replayed clear answers
    ///   the standing receipt, never a second credit, and the recorded
    ///   `delivered > expected` still lands the row `overpaid` exactly as a
    ///   same-day credit would have.
    /// - `meta.screening.clearedBy`/`clearedAt`/`clearReason` attribute the
    ///   decision; the flag's own `verdict`/`source`/`reason` stay for the
    ///   audit trail.
    ///
    /// The wallet is resolved off the deposit's organization — the same
    /// `tenant_id` join the poll runs — so the operator needs no org
    /// credential to clear a held row.
    pub async fn solana_screening_clear(
        &self,
        tenants: &crate::Tenants,
        deposit_id: Uuid,
        cleared_by: &str,
        reason: &str,
        on: time::Date,
    ) -> Result<SolanaExceptionDeposit, WalletError> {
        if reason.trim().is_empty() {
            return Err(WalletError::InvalidInput(
                "a screening clear needs the review's reason".into(),
            ));
        }
        // Resolve the deposit's organization first — unlocked: the locked
        // transaction below re-reads everything it acts on.
        let org = sqlx::query(
            "SELECT o.tenant_id, d.organization_id \
             FROM oxsum.deposits d \
             JOIN oxsum.organizations o ON o.organization_id = d.organization_id \
             WHERE d.deposit_id = $1 AND d.rail = $2",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .fetch_optional(self.pool())
        .await?;
        let Some(org) = org else {
            return Err(WalletError::NotFound("the deposit is not known".into()));
        };
        let tenant_id: String = org.try_get("tenant_id")?;
        let organization_id: Uuid = org.try_get("organization_id")?;
        let wallet = tenants.get(&tenant_id).await?;
        let mut tx = wallet.begin_financial().await?;
        wallet.lock_append_in(&mut tx).await?;
        let row = sqlx::query(
            "SELECT status, amount_minor, payment_ref, facilitator_tx_hash, meta \
             FROM oxsum.deposits \
             WHERE deposit_id = $1 AND rail = $2 FOR UPDATE",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .fetch_optional(tx.connection())
        .await?;
        let Some(row) = row else {
            return Err(WalletError::NotFound("the deposit is not known".into()));
        };
        let current: String = row.try_get("status")?;
        let meta: serde_json::Value = row.try_get("meta")?;
        if current != status::FLAGGED {
            // A replayed clear answers the standing credited row — the
            // `solana:<signature>` entry already booked under this deposit's
            // own clear, so the second call is a replay, never a refusal.
            // Any other status genuinely has no hold to clear.
            if meta["screening"]["cleared"].as_bool() == Some(true) {
                tx.commit().await?;
                return self.solana_exception_deposit(deposit_id).await;
            }
            return Err(WalletError::Conflict(format!(
                "a {current} deposit has no screening hold to clear"
            )));
        }
        let amount_minor: i64 = row.try_get("amount_minor")?;
        let payment_ref: String = row.try_get("payment_ref")?;
        let signature: Option<String> = row.try_get("facilitator_tx_hash")?;
        let Some(signature) = signature.filter(|s| !s.is_empty()) else {
            // A flagged row without its paying transaction cannot credit —
            // there is no idempotency anchor to book under. The queue's
            // refund path is how that row unwinds instead.
            return Err(WalletError::Conflict(
                "the flagged deposit recorded no paying signature to credit under".into(),
            ));
        };
        // The credit replays under the signature-derived key: a retried or
        // raced clear answers the standing receipt (`is_new: false`), never
        // a second credit — the same anchor the ordinary credit path books.
        let credit_key = format!("solana:{signature}");
        let receipt = wallet
            .top_up_in(&mut tx, &credit_key, amount_minor, on)
            .await?;
        // `delivered`/`expected` were recorded by the flag under the locked
        // asset's base units; an over-delivery books the opened amount and
        // lands `overpaid`, exactly like the same-day credit would have. A
        // pre-#1184 flagged row carries neither figure — flag only ever
        // parked an `Honoring` verdict, so it credits the opened amount.
        let delivered = meta["delivered"].as_i64();
        let expected = meta["expected"].as_i64();
        let overpaid = match (delivered, expected) {
            (Some(d), Some(e)) => d > e,
            _ => false,
        };
        let landing = if overpaid {
            status::OVERPAID
        } else {
            "credited"
        };
        let cleared_at = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default();
        let flipped = sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = $4, entry_id = $1, \
                 meta = meta || jsonb_build_object( \
                     'screening', COALESCE(meta->'screening', '{}'::jsonb) || \
                         jsonb_build_object( \
                             'clearedBy', $5::text, \
                             'clearedAt', $6::text, \
                             'clearReason', $8::text, \
                             'cleared', true), \
                     'signature', $2::text, \
                     'overpaid', $7::boolean), \
                 updated_at = now() \
             WHERE deposit_id = $3 AND status = 'flagged'",
        )
        .bind(*receipt.entry_id.as_uuid())
        .bind(&signature)
        .bind(deposit_id)
        .bind(landing)
        .bind(cleared_by)
        .bind(&cleared_at)
        .bind(overpaid)
        .bind(reason.trim())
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
                    "amountMinor": amount_minor,
                    "signature": signature,
                    "entryId": receipt.entry_id.as_uuid(),
                    "screeningClear": true,
                }),
            )
            .await?;
            if let Ok(available) = wallet.available_in(tx.connection()).await {
                Self::clear_balance_low(&mut tx, organization_id, available).await?;
            }
        }
        tx.commit().await?;
        self.solana_exception_deposit(deposit_id).await
    }

    /// Closes an approved refund with the payout's on-chain signature
    /// (issue #1142): the multisig has already paid — the server holds no
    /// spend key and never will — so this records `meta.refundSignature` and
    /// lands the row `refunded`, terminal — but only once the submitted
    /// signature *proves* the payout on-chain (issue #1175). The verifier
    /// reads `getTransaction` at the rail's own commitment and the row's
    /// frozen terms judge it: the transaction must have succeeded and
    /// delivered at least `meta.refund.amount` of `meta.refund.mint`'s asset
    /// (lamports for a native SOL intent) to the frozen `meta.refundAddress`.
    /// A plausible-looking signature that names no such transaction — or one
    /// that paid the wrong address, the wrong mint, or under the frozen
    /// amount — is a `Conflict` and the row stays `refund_pending`: recording
    /// a payout that never happened is the failure this check exists for.
    /// A replayed complete with the recorded signature answers the standing
    /// row without re-walking the chain; a different signature on a
    /// `refunded` row is a `Conflict`, as is completing before approval.
    ///
    /// No ledger entry posts: for an `underpaid`/`late`/`flagged` deposit the
    /// customer's money never credited — the refund returns it on-chain in
    /// the asset the intent locked (`meta.asset` + the recorded `delivered`
    /// figure); for an `overpaid` one `entry_id` still proves the opened
    /// credit while only the `delivered − expected` surplus goes back.
    pub async fn solana_complete_refund(
        &self,
        deposit_id: Uuid,
        signature: &str,
        verifier: &SolanaRailVerifier,
    ) -> Result<SolanaExceptionDeposit, WalletError> {
        if records::solana_signature(signature).is_none() {
            return Err(WalletError::InvalidInput(
                "the payout signature is not a base58 Solana signature".into(),
            ));
        }
        // Read the row's state before any chain round-trip — the refund's own
        // bookkeeping decides whether a chain check is owed at all: a replay
        // answers from the record, and every order refusal lands without an
        // RPC. The verify itself runs outside the row lock, the same footing
        // `credit_solana_deposit`'s chain reads take — a `FOR UPDATE` held
        // across `getTransaction` would serialize the queue on RPC latency.
        let row = sqlx::query(
            "SELECT status, meta FROM oxsum.deposits \
             WHERE deposit_id = $1 AND rail = $2",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .fetch_optional(self.pool())
        .await?;
        let Some(row) = row else {
            return Err(WalletError::NotFound("the deposit is not known".into()));
        };
        let current: String = row.try_get("status")?;
        let meta: serde_json::Value = row.try_get("meta")?;
        if current == status::REFUNDED {
            // The refund closed — a replayed complete with the standing
            // signature answers it; a different one contradicts the record.
            return if meta["refundSignature"].as_str() == Some(signature.trim()) {
                self.solana_exception_deposit(deposit_id).await
            } else {
                Err(WalletError::Conflict(
                    "the refund already closed under a different payout signature".into(),
                ))
            };
        }
        if current != status::REFUND_PENDING {
            return Err(WalletError::Conflict(format!(
                "a {current} deposit has no refund to complete"
            )));
        }
        if !meta["refund"]["approvedAt"].is_string() {
            return Err(WalletError::Conflict(
                "the refund has not been approved".into(),
            ));
        }
        // The terms the payout must honor: the frozen refund address — set
        // before approval and locked by it — the frozen amount (a refund
        // opened before the amount froze derives the same figure from the
        // recorded `delivered`/`expected`), and the intent's locked mint.
        let refund_address = meta["refundAddress"]
            .as_str()
            .ok_or_else(|| WalletError::Conflict("the refund names no payout address".into()))?;
        let amount = meta["refund"]["amount"]
            .as_i64()
            .or_else(|| records::refund_amount_for(&meta))
            .filter(|amount| *amount > 0)
            .ok_or_else(|| {
                WalletError::Conflict(
                    "the deposit records no refundable amount to verify a payout against".into(),
                )
            })?;
        let mint = meta["refund"]["mint"]
            .as_str()
            .or_else(|| meta["splToken"].as_str())
            .map(str::to_owned);
        // The vault the payout must leave from — the intent's `payTo`, locked
        // into `meta` at open (the row's own `pay_to` column carries it too).
        // The proof demands it among the transaction's debited funding parties
        // so a third-party payout the customer received direct cannot close a
        // refund the vault never funded (issue #1175).
        let source = meta["payTo"]
            .as_str()
            .or_else(|| meta["pay_to"].as_str())
            .unwrap_or("")
            .to_owned();
        // The on-chain proof: the named transaction exists, succeeded, moved
        // the locked asset to the customer's address, and left the vault.
        // `None` covers every non-proof — nonexistent, failed, wrong
        // recipient, wrong mint, foreign source — and a short delivery is a
        // refusal on the figure, all the same `Conflict`: the row stays
        // `refund_pending` and the operator re-submits once the real payout
        // exists on-chain.
        let paid = verifier
            .validate_payout(
                signature.trim(),
                &ExpectedPayout {
                    recipient: refund_address.to_owned(),
                    spl_token_mint: mint,
                    source,
                },
            )
            .await
            .filter(|payout| payout.delivered >= amount);
        if paid.is_none() {
            return Err(WalletError::Conflict(
                "the payout signature does not verify: no succeeded transaction \
                 delivered the frozen refund amount to the refund address in the \
                 locked asset"
                    .into(),
            ));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        // Re-claim the row: a raced lifecycle write between the read and the
        // verify must not close on stale terms — the refund stays open and
        // the caller re-submits.
        let still_pending: bool = sqlx::query_scalar(
            "SELECT status = 'refund_pending' FROM oxsum.deposits \
             WHERE deposit_id = $1 FOR UPDATE",
        )
        .bind(deposit_id)
        .fetch_one(tx.connection())
        .await?;
        if !still_pending {
            return Err(WalletError::Conflict(
                "the refund is no longer pending — its state changed mid-verification".into(),
            ));
        }
        // One on-chain payout closes at most one refund: a signature another
        // deposit already recorded cannot settle this row too — the second
        // bill would read `refunded` while the single transaction only paid
        // out once (issue #1175). Checked inside the row lock so a raced
        // complete on another deposit serializes against this one.
        let signature_in_use: bool = sqlx::query_scalar(
            "SELECT EXISTS( \
                 SELECT 1 FROM oxsum.deposits \
                 WHERE rail = $2 AND deposit_id <> $1 \
                   AND meta->>'refundSignature' = $3 \
             )",
        )
        .bind(deposit_id)
        .bind(RAIL_SOLANA)
        .bind(signature.trim())
        .fetch_one(tx.connection())
        .await?;
        if signature_in_use {
            return Err(WalletError::Conflict(
                "the payout signature already closed another refund".into(),
            ));
        }
        sqlx::query(
            "UPDATE oxsum.deposits \
             SET status = 'refunded', \
                 meta = meta || jsonb_build_object( \
                     'refundSignature', $2::text, \
                     'refund', COALESCE(meta->'refund', '{}'::jsonb) || \
                         jsonb_build_object('completedAt', now()::text)), \
                 updated_at = now() \
             WHERE deposit_id = $1 AND status = 'refund_pending'",
        )
        .bind(deposit_id)
        .bind(signature.trim())
        .execute(tx.connection())
        .await
        .map_err(|e| {
            // A unique violation on deposits_solana_refund_signature means a
            // concurrent complete on a *different* deposit row claimed this
            // signature first — the EXISTS probe above can race when the two
            // completes hold different row locks, so the index is the last
            // word. Same refusal the probe raises (issue #1209).
            if let sqlx::Error::Database(ref db) = e
                && db.code().as_deref() == Some("23505")
            {
                return WalletError::Conflict(
                    "the payout signature already closed another refund".into(),
                );
            }
            WalletError::from(e)
        })?;
        tx.commit().await?;
        self.solana_exception_deposit(deposit_id).await
    }
}
