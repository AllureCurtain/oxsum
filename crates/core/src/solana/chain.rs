//! Chain for solana.

/// The seam the verifier talks to: the two calls the Solana Pay recipe needs,
/// expressed on the deployment's configured RPC. `crates/integrations::
/// A chain lookup's verdict is only as good as its ability to reach the
/// chain: `Err` means the lookup *could not answer* (transport failure, RPC
/// refusal, an endpoint pool with nothing healthy), never "the transfer does
/// not exist". The distinction is load-bearing for the expiry sweep (issue
/// #1174): an `Ok` empty/None is the only "not paid" a sweep may act on —
/// `Err` must defer the row, not expire it.
#[derive(Debug)]
pub struct LookupError(pub String);

impl std::fmt::Display for LookupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LookupError {}

/// solana::SolanaRpcClient` is the production impl; tests stub it in-process.
/// Object-safe boxed futures so `Config` can hold `Arc<dyn ChainLookup>`.
pub trait ChainLookup: std::fmt::Debug + Send + Sync {
    /// `getSignaturesForAddress(reference)`: the newest confirmed
    /// transactions touching the intent's marker, newest first — a Vec, not a
    /// single hit, because a later dishonoring transaction on the same marker
    /// must not mask an earlier honoring one (the verifier walks the list and
    /// tries each until one validates). `Ok(vec![])` means none has landed
    /// yet — the only "not paid" a sweep may act on. `Err` means the lookup
    /// could not answer (transport/RPC failure) and the caller must defer,
    /// never treat it as unpaid (issue #1174).
    fn find_reference<'a>(
        &'a self,
        reference: &'a str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Vec<String>, LookupError>> + Send + 'a>,
    >;

    /// `getTransaction(signature)`: prove the located transaction is the
    /// intent's paying transfer — the `reference` marker present, the
    /// transaction succeeded, the recipient's balance delta computable on
    /// the locked mint. `Ok(None)` means it is definitively not this intent's
    /// payment (failed transaction, wrong recipient, wrong mint, missing
    /// marker). `Err` means the lookup could not confirm — a transport/RPC
    /// failure, or a cross-confirm that disagreed or had no healthy second
    /// endpoint (issue #1174): the caller must defer, never treat it as
    /// unpaid. The delivered amount is *reported*, not judged: the verifier
    /// compares `ValidatedTransfer.delivered` against `ExpectedTransfer.amount`
    /// — the locked asset's base units — so an under-delivery can be told
    /// apart from "no payment yet" (issue #1142).
    fn validate_transfer<'a>(
        &'a self,
        signature: &'a str,
        expected: &'a ExpectedTransfer,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<Option<ValidatedTransfer>, LookupError>>
                + Send
                + 'a,
        >,
    >;

    /// `getTransaction(signature)`: prove the submitted transaction is the
    /// refund's on-chain payout (issue #1175) — the `validate_transfer`
    /// counterpart for money *out* of `payTo`. The payout carries no
    /// `reference` marker (the runbook deliberately never reuses the
    /// deposit's marker), so the proof is: the transaction exists and
    /// succeeded, and `expected.recipient` — the customer's frozen refund
    /// address — gained a computable balance delta on `expected.
    /// spl_token_mint` (the lamport delta for native SOL, the token-account
    /// delta for an SPL mint). `None` means the transaction does not prove
    /// the payout — nonexistent, failed, wrong recipient, wrong mint. The
    /// delivered figure is *reported*, not judged: `solana_complete_refund`
    /// compares it against the refund amount the lifecycle froze.
    ///
    /// The default is the same empty answer a `ChainLookup` without a payout
    /// impl gives — and it fails closed: a lookup that cannot prove the
    /// payout refuses the completion, never silently closes the refund.
    fn validate_payout<'a>(
        &'a self,
        _signature: &'a str,
        _expected: &'a ExpectedPayout,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<ValidatedTransfer>> + Send + 'a>>
    {
        Box::pin(async { None })
    }

    /// A whitelisted SPL mint's on-chain decimals — `getAccountInfo(mint)`
    /// read once per mint at boot so a declared figure that disagrees with
    /// the real mint refuses startup (issue #1129); with the multi-asset
    /// whitelist the figure is authoritative, never operator-declared
    /// (issue #1140). The lookup validates the classic SPL mint layout
    /// before answering — exact 82-byte data, `isInitialized` set — so a
    /// truncated or uninitialized mint answers `None` and refuses the boot
    /// (issue #1182). `None` when the lookup cannot answer or the account is
    /// not a well-formed mint; never called for native SOL (there is no mint
    /// to read). It is never on the per-request path.
    fn mint_decimals<'a>(
        &'a self,
        _mint: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<u32>> + Send + 'a>> {
        Box::pin(async { None })
    }

    /// The program that owns the mint account — the Token or Token-2022
    /// program id `getAccountInfo` reports as `owner`. The boot reads it once
    /// per whitelisted SPL mint and refuses a Token-2022 mint: extensions the
    /// rail does not model (transfer fees, hooks, required memos) could
    /// misprice or mis-credit a deposit (issue #1140). `None` when the lookup
    /// cannot answer.
    fn mint_owner<'a>(
        &'a self,
        _mint: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + 'a>> {
        Box::pin(async { None })
    }

    /// `getGenesisHash`: the cluster fingerprint the boot confirms against
    /// (issue #1203). The endpoints' URL keywords only *imply* a cluster — a
    /// Helius mainnet URL could be pointed at a devnet backend, or a local
    /// validator at either — so the boot reads the chain's own answer and
    /// refuses to serve when it disagrees with the cluster `terms` resolved.
    /// `None` when the lookup cannot answer or has no impl; the caller treats
    /// a non-answer as "unconfirmed" the way `mint_decimals` treats a missing
    /// mint — the boot refuses rather than serve an unpinned network.
    fn genesis_hash<'a>(
        &'a self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + 'a>> {
        Box::pin(async { None })
    }

    /// The reconciliation scan's on-chain half (issue #1149): walk the
    /// deposit address's `getSignaturesForAddress` history — newest first,
    /// paginated, bounded at `max_signatures` — and keep only the transactions
    /// that actually *paid* the address: a positive balance delta in any
    /// whitelisted asset (native lamports or a configured SPL mint), a
    /// successful transaction, never judged against a `reference` marker
    /// (the scan exists precisely to find the payments that carried none).
    /// `getTransaction` is fetched once per candidate — the bound on
    /// `max_signatures` is what keeps the walk polite on a busy vault.
    ///
    /// The [`ScanWalk`] reports the walk's real coverage: `walked` is how many
    /// signatures were inspected (≠ the credited count — the report's
    /// `scanned` figure was wrong before issue #1188), `credited` one entry
    /// per whitelisted asset a transaction delivered into the vault (a single
    /// transaction that pays both SOL and an SPL mint reports twice), and
    /// `history_bounded` whether the walk stopped at the bound while older
    /// history may remain.
    /// A lookup that cannot answer returns an empty walk: an unreachable
    /// endpoint reads as "nothing found", exactly like `find_reference`'s
    /// contract — the scan is a report, never a credit path, so a blind
    /// answer is a quiet miss, not a wrong write. The default is the same
    /// empty answer a `ChainLookup` without a scan impl gives.
    fn scan_received<'a>(
        &'a self,
        _max_signatures: usize,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ScanWalk> + Send + 'a>> {
        Box::pin(async { ScanWalk::default() })
    }
}

/// The reconciliation scan's coverage report (issue #1188): what one
/// `ChainLookup::scan_received` walk actually did. The three figures answer
/// distinct questions the old "list of transfers" conflated — `walked` is
/// the signatures inspected, `credited` the paying transfers found among
/// them, `history_bounded` the truncation signal.
#[derive(Debug, Clone, Default)]
pub struct ScanWalk {
    /// How many `payTo` signature-history entries the walk inspected (one
    /// `getTransaction` each), bounded at `max_signatures`.
    pub walked: usize,
    /// The transfers that delivered value into the vault in a whitelisted
    /// asset — one entry per (signature, asset) pair, so a transaction that
    /// pays SOL *and* an SPL mint in one shot reports both legs.
    pub credited: Vec<ScannedTransfer>,
    /// Whether the walk stopped at `max_signatures` while more signature
    /// history may exist beyond the bound — `false` when the history ended
    /// on its own (a short page).
    pub history_bounded: bool,
}

/// One on-chain transfer the reconciliation scan surfaced (issue #1149): a
/// transaction in `payTo`'s signature history that delivered value to the
/// deposit address — the row the operator diffs against the recorded
/// deposits. `asset` names the whitelist key the delta counted in (`None`
/// means the delta was native SOL — the `sol` arm of the whitelist always
/// has no mint), `delivered` its base units.
#[derive(Debug, Clone)]
pub struct ScannedTransfer {
    /// The transaction's signature.
    pub signature: String,
    /// The transaction's on-chain `blockTime` (seconds since the Unix epoch)
    /// — when the chain itself recorded the transfer.
    pub block_time: Option<i64>,
    /// The whitelist asset key the delivered delta counts in — `sol` for a
    /// lamport delta, an SPL key like `usdc` for a token one. `None` when the
    /// delta could not be attributed to a configured asset (a shape the scan
    /// still reports — the operator investigates it by hand).
    pub asset: Option<String>,
    /// What the transaction delivered to the deposit address, in `asset`'s
    /// base units.
    pub delivered: i64,
    /// The payer's address when the transaction's shape yields one — the
    /// first of the debited funding parties `ValidatedTransfer.payers` names,
    /// `None` when it yields none. The report carries one representative;
    /// screening the whole set is the credit path's job.
    pub payer: Option<String>,
}

/// The demand a `pending` intent places on the chain-side transfer, mirroring
/// `integrations::solana::ExpectedTransfer` without importing the HTTP type.
#[derive(Debug, Clone)]
pub struct ExpectedTransfer {
    /// The deposit address the transfer must pay.
    pub recipient: String,
    /// The amount it must deliver (lamports, or the SPL mint's base units).
    pub amount: i64,
    /// The SPL mint it must spend, or `None` for native SOL.
    pub spl_token_mint: Option<String>,
    /// The intent's `reference` marker the transaction must carry.
    pub reference: String,
}

/// The demand a refund's payout places on the chain-side transaction (issue
/// #1175), mirroring `integrations::solana::ExpectedPayout` without
/// importing the HTTP type. Unlike [`ExpectedTransfer`] there is no
/// `reference`: the refund payout deliberately never reuses the deposit's
/// marker, so the proof keys on recipient + mint alone, and
/// `solana_complete_refund` judges the reported `delivered` against the
/// amount the lifecycle froze into `meta.refund`.
#[derive(Debug, Clone)]
pub struct ExpectedPayout {
    /// The customer's frozen refund address the payout must pay
    /// (`meta.refundAddress`).
    pub recipient: String,
    /// The SPL mint the payout must spend, or `None` for native SOL — the
    /// asset the intent locked (`meta.refund.mint`/`meta.splToken`).
    pub spl_token_mint: Option<String>,
    /// The vault the payout must leave from — the intent's `payTo`. The proof
    /// demands it appear among the transaction's debited funding parties: a
    /// refund a third party paid the customer direct never empties the vault
    /// the row believes it closed (issue #1175). For SOL `source` itself signs
    /// a debit; for SPL the debited token account's owner is `source`.
    pub source: String,
}

/// A located-and-validated transfer, mirroring `integrations::solana::
/// ValidatedTransfer`.
#[derive(Debug, Clone)]
pub struct ValidatedTransfer {
    /// The transaction's signature.
    pub signature: String,
    /// The amount it delivered, in the asset's own minor units.
    pub delivered: i64,
    /// The on-chain `blockTime` — when the chain recorded the transfer.
    /// Expiry is judged against this, not the server's clock.
    pub block_time: Option<i64>,
    /// Every debited funding party of the payment (issues #1144, #1178) —
    /// for native SOL each signer whose lamport balance fell (the funding
    /// source(s) and the fee payer), for SPL each debited token account's
    /// owner. Pre-credit screening runs on *every* listed address so a
    /// sanctioned source cannot hide behind a clean relayer. Empty when the
    /// transaction's shape yields none; the screening seam treats an empty
    /// list as unscreenable and the credit path then decides by the
    /// deployment's fail policy.
    pub payers: Vec<String>,
}

/// The verdict a [`SanctionsScreen`] returns for one payer address (issue
/// #1144). `Clear` credits; `Flagged` parks the deposit for operator review;
/// `TemporarilyUnavailable` is *not* clear — a screening service that cannot
/// answer must not open the gate (deny-until-cleared), so the deposit stays
/// `pending` and the next pass retries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenVerdict {
    /// No screen flagged the address.
    Clear,
    /// A screening source named the address: `source` says which (`ofac-sdn`
    /// for the local list, `chainalysis` for the external API), `reason` the
    /// human-readable hit detail a reviewer reads.
    Flagged {
        /// Which screening source produced the hit (`ofac-sdn`,
        /// `chainalysis`).
        source: String,
        /// The hit's detail — the SDN entry, the Chainalysis identifications
        /// count — so an operator reviewing the queue sees why it flagged.
        reason: String,
        /// The payer address the source flagged. Screening walks every
        /// debited funding party (issue #1178); this names the one that hit
        /// so `meta.screening` records the actual flag, not just the
        /// representative `payerAddress` (issue #1204).
        address: String,
    },
    /// The external screen could not answer (transport error, non-200,
    /// unreadable body). Deliberately not `Clear`: a deployment that requires
    /// screening keeps the deposit `pending` until a screen answers.
    TemporarilyUnavailable,
}

/// The seam the rail screens a payer address through before crediting (issue
/// #1144): object-safe boxed futures like [`ChainLookup`], so `Config` holds
/// `Arc<dyn SanctionsScreen>` and tests stub it in-process.
/// `crates/integrations::sanctions::CompositeSanctions` is the production
/// impl — the local OFAC list plus the Chainalysis API behind one TTL cache.
pub trait SanctionsScreen: std::fmt::Debug + Send + Sync {
    /// Screens one payer address. Implementations combine their sources
    /// internally; the caller only ever sees one verdict.
    fn screen<'a>(
        &'a self,
        address: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ScreenVerdict> + Send + 'a>>;
}
