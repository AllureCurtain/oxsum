//! Direct non-custodial EVM stablecoin deposit rail (`crypto-evm`).
//!
//! Uses watch-only BIP-32 `xpub` derivation (`0/{index}`), bounded
//! `eth_getLogs` / `eth_getTransactionReceipt` scanning, chain finality checks,
//! pre-credit sanctions screening, and atomic ledger credits keyed by
//! `evm:{chain_id}:{tx_hash}:{log_index}`.

mod exceptions;
mod intents;
mod polling;
mod settlement;
mod types;

pub use types::{
    CryptoExceptionRow, CryptoReconciliationRow, DEFAULT_EVM_INTENT_TTL_SECS, EvmAddressDeriver,
    EvmAssetTerms, EvmChainClient, EvmChainTerms, EvmConfirmOutcome, EvmCredit, EvmDepositSummary,
    EvmIntent, EvmPollSummary, EvmRailVerifier, EvmRpcError, EvmTerms, EvmTransferLog,
    EvmTxReceipt, RAIL_CRYPTO_EVM, base_units_to_usd_minor, format_base_units_display,
    usd_minor_to_base_units,
};
