//! Records for solana.
use crate::error::WalletError;
use crate::x402::VerifiedPayment;
use sqlx::Row;
use uuid::Uuid;

/// What `verify_locked` found on the intent's marker (issue #1142): the
/// credit path's three-way verdict, so a located-but-short transfer and "no
/// payment yet" no longer share one answer.
#[derive(Debug)]
pub enum SolanaVerification {
    /// A transfer that honors the intent was located — `delivered ≥ expected`
    /// in the locked asset's base units. The [`VerifiedPayment`]'s context
    /// carries `signature`, `delivered`, `expected` (base units),
    /// `receivedCredits` and `blockTime`; `delivered > expected` is the
    /// overpayment the credit path marks `overpaid` after the credit runs.
    Honoring(VerifiedPayment),
    /// Paying transfers were located on the marker but every one delivered
    /// under the asked amount. The [`VerifiedPayment`] names the best of them
    /// — the largest `delivered` — in its `payer`/`context.signature`, and
    /// its context carries the same fields as the honoring arm's, so the
    /// queue row records what the chain actually sent. The deposit marks
    /// `underpaid` rather than looping forever.
    Short(VerifiedPayment),
    /// No paying transfer was located — the chain provably has no honoring
    /// transfer on the marker: the signature list is empty, or every located
    /// transaction was definitively not this intent's payment. This is the
    /// only verdict the expiry sweep may act on (issue #1174).
    Unpaid,
    /// The walk could not reach a verdict — a lookup error (`find_reference`
    /// transport/RPC failure) or a located candidate that could not be
    /// confirmed (`validate_transfer` transport failure, or a cross-confirm
    /// that disagreed or went unreachable). NOT unpaid: the row must stay
    /// `pending` for the next pass and must never feed the expiry sweep
    /// (issue #1174 — a deferred verdict that expires would strand a payment
    /// whose only fault was a sick endpoint).
    Deferred,
}

/// What `credit_solana_deposit` did with the deposit it was handed (issue
/// #1142) — the confirm route maps each arm onto an HTTP answer and the poll
/// counts them.
#[derive(Debug)]
pub enum SolanaCredit {
    /// The ledger credit ran — fresh or replayed under `solana:<signature>`.
    /// The deposit reads `credited`, or `overpaid` when the located transfer
    /// over-delivered (the credit still booked the opened amount).
    Credited(crate::wallet::Receipt),
    /// A paying transfer was located but delivered under the asked amount —
    /// the deposit is now `underpaid`, queued for the operator.
    Underpaid,
    /// A paying transfer was located whose on-chain `blockTime` is at/after
    /// the intent's `expiresAt` — the deposit is now `late`.
    Late,
    /// The located transfer honored the intent's terms but its payer hit a
    /// sanctions screen — the deposit is parked `flagged` for operator
    /// review (issue #1144): never credited by this walk, never auto-
    /// refunded. A replayed walk over an already-`flagged` row answers the
    /// same verdict — the confirm route maps it to a named conflict, never
    /// the "unknown intent" 404 the caller reads as still-settling (issue
    /// #1184).
    Flagged,
    /// The deposit was no longer `pending` — a raced poll or confirm already
    /// walked it. The no-op replay `Ok(None)` used to mean.
    Settled,
    /// The verify proved the intent is *not yet paid*: the chain has no
    /// honoring transfer on the marker. The only outcome the expiry sweep may
    /// act on (issue #1174) — the poll turns it into a sweep candidate keyed
    /// to the verify's own timestamp against `expiresAt + GRACE`.
    Unpaid,
    /// The walk could not reach a verdict — a chain RPC failure, a
    /// cross-confirm that disagreed or went unreachable, a payer the screen
    /// could not answer for, or a missing `blockTime`. NOT unpaid: the row
    /// stays `pending` for the next pass and never feeds the expiry sweep
    /// (issue #1174). The confirm route still maps it to the ordinary refusal
    /// (HTTP semantics unchanged).
    Deferred,
}

/// The statuses the Solana rail writes beyond every rail's shared walk
/// (issue #1142, migration 0135). `flagged` is reserved for pre-credit
/// sanctions screening (issue #1144): the status and its queue surface exist
/// now, the screening writes it later.
pub mod status {
    /// A located transfer delivered under the intent's asked amount.
    pub const UNDERPAID: &str = "underpaid";
    /// A located transfer delivered over the asked amount — the opened
    /// amount still credited (`entry_id` is set).
    pub const OVERPAID: &str = "overpaid";
    /// The paying transaction's `blockTime` is at/after `expiresAt`.
    pub const LATE: &str = "late";
    /// Held for operator review by pre-credit screening (issue #1144).
    pub const FLAGGED: &str = "flagged";
    /// An operator opened a pull-payment refund; the deposit awaits the
    /// customer's refund address, approval or the recorded payout.
    pub const REFUND_PENDING: &str = "refund_pending";
    /// The refund's payout signature is recorded; the deposit is closed.
    pub const REFUNDED: &str = "refunded";
    /// Every status the exception queue lists — the refund lifecycle's own
    /// states included.
    pub const EXCEPTIONS: &[&str] = &[UNDERPAID, OVERPAID, LATE, FLAGGED, REFUND_PENDING, REFUNDED];
    /// The statuses a refund may open on — the verified-but-owed states.
    /// `refund_pending` is deliberately absent: re-requesting an open refund
    /// replays it rather than re-entering the queue.
    pub const REFUNDABLE: &[&str] = &[UNDERPAID, OVERPAID, LATE, FLAGGED];
}

/// One exception-queue row (issue #1142): what the operator list and the
/// customer's own deposit view read. `asset` names the whitelist key the
/// intent locked — the denomination `delivered`/`expected` count in — and
/// the verification figures ride `meta`: `delivered`/`expected` are that
/// asset's own base units, while `received_minor` is the delivered figure
/// converted back to minor-credits at the intent's locked rate.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SolanaExceptionDeposit {
    /// The deposit's own id.
    pub deposit_id: Uuid,
    /// The organization the deposit belongs to.
    pub organization_id: Uuid,
    /// Its display name, so an operator row reads without a second lookup.
    pub organization: String,
    /// The deposit's status — one of [`status::EXCEPTIONS`] when it reached
    /// the queue, `pending`/`credited`/… while it still walks the shared
    /// path.
    pub status: String,
    /// The whitelist asset the intent locked (`meta.asset`, or the
    /// deployment's default for a pre-whitelist row) — the denomination
    /// `delivered`/`expected` count in and the refund repays.
    pub asset: Option<String>,
    /// The intent's `reference` marker (`payment_ref`).
    pub payment_ref: String,
    /// The credit amount the intent opened for, minor units.
    pub amount_minor: i64,
    /// What the located transfer was worth in minor-credits at the locked
    /// rate — the shortfall or the surplus figure beside `amount_minor`.
    pub received_minor: Option<i64>,
    /// What the transfer delivered, in the locked asset's own base units.
    pub delivered: Option<i64>,
    /// What the intent demanded, in the locked asset's own base units.
    pub expected: Option<i64>,
    /// The SPL mint the intent priced in, or `None` for native SOL.
    pub spl_token: Option<String>,
    /// The rate the intent locked (`meta.rateMicro`): minor-credits per whole
    /// `asset`. `None` on a row opened before the field was recorded — the
    /// pre-whitelist legacy shape.
    pub rate_micro: Option<i64>,
    /// The paying transaction's signature — the spent anchor
    /// `deposits_solana_tx_hash` guards.
    pub signature: Option<String>,
    /// The payer address the rail attributed — `meta.payerAddress`, which
    /// every terminal write merges from the verify context (issue #1186),
    /// falling back to `meta.screening.address` on a `flagged` row parked
    /// before the merge landed (on a post-#1204 flag that field names the
    /// *flagged* party, which is the address a reviewer attributes anyway).
    /// `None` on a `pending` row that never recorded one; the CSV column
    /// documents its provenance.
    pub payer: Option<String>,
    /// The ledger entry that credited the wallet, when the deposit credited
    /// (the `overpaid` case: the credit stands, the surplus is what a refund
    /// returns).
    pub entry_id: Option<Uuid>,
    /// The customer's pull-payment refund address, once supplied — never
    /// derived from the paying transaction.
    pub refund_address: Option<String>,
    /// The refund record `meta.refund` walks: `requestedBy`/`requestedAt`/
    /// `reason` at open, `addressedAt`, `approvedBy`/`approvedAt` and
    /// `completedAt` along the lifecycle — plus the frozen `amount`/`asset`/
    /// `mint` the payout must honor (issue #1175).
    pub refund: Option<serde_json::Value>,
    /// The payout's frozen figure in the locked asset's own base units
    /// (`meta.refund.amount`): `delivered − expected` on an `overpaid` row —
    /// the surplus alone, since the opened amount already credited — and
    /// `delivered` on `underpaid`/`late`/`flagged`. `None` while no refund
    /// is open (and on a refund opened before the figure was frozen — the
    /// complete path derives the same figure from `meta` then).
    pub refund_amount: Option<i64>,
    /// The payout transaction's signature, once the operator records it —
    /// the refund's on-chain proof.
    pub refund_signature: Option<String>,
    /// When the deposit row opened.
    pub created_at: time::OffsetDateTime,
    /// When it last changed state.
    pub updated_at: time::OffsetDateTime,
}

/// Builds a [`SolanaExceptionDeposit`] off the shared queue query — the
/// columns every row site selects in the same order.
pub(super) fn exception_from_row(
    row: &sqlx::postgres::PgRow,
) -> Result<SolanaExceptionDeposit, WalletError> {
    let meta: serde_json::Value = row.try_get("meta")?;
    Ok(SolanaExceptionDeposit {
        deposit_id: row.try_get("deposit_id")?,
        organization_id: row.try_get("organization_id")?,
        organization: row.try_get("organization")?,
        status: row.try_get("status")?,
        asset: meta["asset"].as_str().map(str::to_owned),
        payment_ref: row.try_get("payment_ref")?,
        amount_minor: row.try_get("amount_minor")?,
        received_minor: row.try_get("received_minor")?,
        delivered: meta["delivered"].as_i64(),
        expected: meta["expected"]
            .as_i64()
            .or_else(|| meta["solLamports"].as_i64()),
        spl_token: meta["splToken"].as_str().map(str::to_owned),
        rate_micro: meta["rateMicro"].as_i64(),
        signature: meta["signature"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| row.try_get("facilitator_tx_hash").ok().flatten()),
        payer: meta["payerAddress"]
            .as_str()
            .or_else(|| meta["screening"]["address"].as_str())
            .map(str::to_owned),
        entry_id: row.try_get("entry_id")?,
        refund_address: meta["refundAddress"].as_str().map(str::to_owned),
        refund: meta.get("refund").cloned(),
        refund_amount: meta["refund"]["amount"].as_i64(),
        refund_signature: meta["refundSignature"].as_str().map(str::to_owned),
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Decodes a base58 string and requires the 32 bytes of a Solana public key —
/// the refund address's shape check (`Some(())` on a well-formed pubkey).
pub(super) fn solana_pubkey(address: &str) -> Option<()> {
    let decoded = bs58::decode(address.trim()).into_vec().ok()?;
    (decoded.len() == 32).then_some(())
}

/// Decodes a base58 string and requires the 64 bytes of a Solana transaction
/// signature — the payout proof's shape check.
pub(super) fn solana_signature(signature: &str) -> Option<()> {
    let decoded = bs58::decode(signature.trim()).into_vec().ok()?;
    (decoded.len() == 64).then_some(())
}

/// The refund's frozen payout figure in the locked asset's own base units
/// (issue #1175): what the multisig must pay for the refund to be honest.
///
/// - `overpaid` — `delivered − expected`: the surplus alone returns; the
///   opened amount already credited (`entry_id` proves it), so refunding the
///   whole `delivered` would hand the customer both the credit and the
///   principal.
/// - `underpaid`/`late`/`flagged` — `delivered`: nothing credited, so the
///   whole payment returns.
///
/// The exception kind survives the `refund_pending` transition inside `meta`
/// itself — `meta.exception` names it on the `mark_solana_exception` rows,
/// `meta.overpaid: true` marks an over-delivery, and a `flagged` row is the
/// one carrying `meta.screening` — so the figure is re-derivable on a refund
/// opened before the amount was frozen (and the complete path falls back to
/// the same derivation when `meta.refund.amount` is absent). `None` when the
/// meta records no `delivered` figure — a row whose payment detail was never
/// merged cannot name an honest refund amount, and the caller refuses.
pub(super) fn refund_amount_for(meta: &serde_json::Value) -> Option<i64> {
    let delivered = meta["delivered"].as_i64()?;
    let expected = meta["expected"].as_i64();
    let overpaid = meta["exception"].as_str() == Some(status::OVERPAID)
        || meta["overpaid"].as_bool() == Some(true);
    if overpaid {
        // `expected` must exist for the premium figure — an overpaid row
        // without it is a corrupt record, not a full-delivered refund.
        expected.map(|e| delivered.saturating_sub(e))
    } else {
        Some(delivered)
    }
}
