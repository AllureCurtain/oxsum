//! The Solana deposit rail (issue #1117): a top-up paid in native SOL or a
//! whitelisted SPL token to the deployment's deposit address, credited once
//! the transfer is found and validated on-chain. Issue #1140 widened the rail
//! from one configured asset to a mint whitelist: `sol` and `usdc` are always
//! available, the customer picks one at intent-open, and the intent's `meta`
//! locks that asset's mint, decimals and rate.
//!
//! The flow follows the Solana Pay recipe: `POST /api/v1/topups/solana` opens
//! a `pending` deposit whose `meta` carries a unique `reference` account — a
//! throwaway address that only marks this intent — and the amount of SOL (or
//! SPL token, in its own minor units) the payment must deliver. The caller
//! pays it from any wallet; the rail then either polls `pending` deposits on
//! a periodic pass or answers `POST /api/v1/topups/solana/confirm` with the
//! caller-supplied signature, and each path runs the same verify: locate the
//! transaction that references the intent (`getSignaturesForAddress`), then
//! prove it honors the terms (`getTransaction` — recipient, amount, mint and
//! the `reference` marker itself).
//!
//! The `payment_ref` anchors on the `reference` address, so one intent opens
//! one deposit ever; the located transaction's signature lands in
//! `facilitator_tx_hash` and keys the ledger credit `solana:<signature>`, so
//! a re-delivered poll or a raced confirm credits nothing twice. The
//! `pending → confirmed → credited` walk, the `deposit.credited` event and
//! the `balance.low` latch-clear are the ones every rail shares.
//!
//! Pricing at open (issue #1139): a `sol` intent is oracle-priced — the open
//! samples the deployment's `PriceOracle` (Pyth Hermes in production —
//! `crates/integrations::pyth`) for the `Crypto.SOL/USD` quote, refuses a
//! quote older than `max_quote_age_secs` or with `conf/price` over
//! `max_conf_ratio`, converts the USD figure to `rate_micro` (minor-credits
//! per whole SOL at 1 USD = 1 credit) and locks it into the intent's `meta`
//! with the quote's `price`/`conf`/`publish_time` for audit. `verify` only
//! ever reads the locked `meta`, so a live-rate drift or oracle change cannot
//! retro-price a pending deposit. A USD-pegged asset needs no oracle — its
//! rate is the fixed `USD_PEGGED_RATE_MICRO` conversion. `OXSUM_SOLANA_
//! RATE_MICRO` survives only for the legacy single-asset form and a `sol`
//! whitelist entry behind the explicit devnet opt-in (`SolanaPricing::
//! Static`, wired by `OXSUM_SOLANA_DEVNET_STATIC_RATE=1`) — never a silent
//! mainnet fallback.
//!
//! Verified-but-unsettlable transfers no longer masquerade as `pending`
//! (issue #1142): a located transfer that underpays marks the deposit
//! `underpaid`, one that lands at/after the intent's `expiresAt` marks it
//! `late`, one that over-delivers credits the opened amount and marks the
//! row `overpaid` (`entry_id` still proves the credit), and `flagged` is the
//! status pre-credit screening (issue #1144) writes — all of them the
//! operator exception queue `GET /api/v1/admin/solana/exceptions` lists. The
//! expected figure is per-asset: `verify_locked` compares the delivered
//! amount against the intent's locked base units — lamports for `sol`, the
//! locked mint's units for an SPL asset. A refund is a pull payment, never
//! an auto-send: the operator opens it (`refund_pending`) — freezing the
//! payout's amount (`delivered − expected` on `overpaid`, `delivered` on
//! the rest) and asset into `meta.refund` (issue #1175) — the customer
//! names the refund address, the operator approves, the multisig pays
//! out-of-band in the asset the intent locked, and the recorded payout
//! signature closes the row (`refunded`) — but only once the signature
//! verifies on-chain: `getTransaction` must show a succeeded transaction
//! that paid the frozen refund address at least the frozen amount in the
//! locked asset.

mod arithmetic;
mod chain;
mod exceptions;
mod intents;
mod polling;
mod pricing;
mod records;
mod refunds;
mod settlement;
mod terms;
mod verification;

#[cfg(test)]
mod tests;
pub use chain::{
    ChainLookup, ExpectedPayout, ExpectedTransfer, LookupError, SanctionsScreen, ScanWalk,
    ScannedTransfer, ScreenVerdict, ValidatedTransfer,
};
pub use pricing::{
    AssetTerms, DEFAULT_INTENT_TTL_SECS, LockedRate, OracleQuote, PriceOracle, RAIL_SOLANA,
    SOLANA_DEFER_COUNT_WINDOW_SECS, SOLANA_LONG_DEFER_AGE_HOURS, SOLANA_LONG_DEFER_WINDOWS,
    SPL_TOKEN_PROGRAM_ID, SolanaCluster, SolanaPricing, TOKEN_2022_PROGRAM_ID,
    USD_PEGGED_RATE_MICRO,
};
pub use records::{SolanaCredit, SolanaExceptionDeposit, SolanaVerification};
pub use terms::{SolanaRailVerifier, SolanaTerms};

pub use records::status;
