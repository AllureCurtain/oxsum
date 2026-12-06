//! Domain types, traits, boot verification, and exact base-unit arithmetic
//! for the direct non-custodial EVM deposit rail.

use crate::error::{WalletError, invalid};
use crate::solana::{SanctionsScreen, ScreenVerdict};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use uuid::Uuid;

/// The `oxsum.deposits.rail` discriminator for direct non-custodial EVM deposits.
pub const RAIL_CRYPTO_EVM: &str = "crypto-evm";

/// Default intent lifetime in seconds (1 hour) for EVM deposits.
pub const DEFAULT_EVM_INTENT_TTL_SECS: i64 = 3600;

/// One whitelisted ERC-20 stablecoin asset on a configured EVM chain.
#[derive(Debug, Clone)]
pub struct EvmAssetTerms {
    /// Asset symbol key (e.g., `"usdc"`, `"usdt"`).
    pub key: String,
    /// Lowercase `0x`-prefixed EIP-20 token contract address.
    pub token_contract: String,
    /// Verified token decimals (e.g., `6` on Base/Arbitrum USDC, `18` on BSC).
    pub token_decimals: u8,
}

/// Configuration for one EVM chain enabled on the deployment.
#[derive(Debug, Clone)]
pub struct EvmChainTerms {
    /// Canonical chain slug (`"base"`, `"arbitrum"`, `"polygon"`, `"optimism"`, `"bsc"`, `"ethereum"`).
    pub key: String,
    /// Expected EVM `eth_chainId`.
    pub chain_id: u64,
    /// Required block confirmations before crediting.
    pub min_confirmations: i32,
    /// Whether this chain is a production mainnet (enforces sanctions gate).
    pub is_mainnet: bool,
    /// Whitelisted stablecoin assets keyed by lowercase asset slug.
    pub assets: BTreeMap<String, EvmAssetTerms>,
}

/// Deployment-wide terms for the direct non-custodial EVM rail.
#[derive(Debug, Clone)]
pub struct EvmTerms {
    /// Configured chains keyed by lowercase chain slug.
    pub chains: BTreeMap<String, EvmChainTerms>,
    /// Intent validity duration in seconds.
    pub intent_ttl_secs: i64,
    /// Minimum deposit amount in credit minor units (`1_000_000` = `$1.00`).
    pub min_amount_minor: i64,
    /// Maximum deposit amount in credit minor units.
    pub max_amount_minor: i64,
    /// Maximum intents one organization may open per minute (`0` = unbounded).
    pub opens_per_minute: i64,
}

/// Transport or decoding failure talking to an EVM JSON-RPC pool.
#[derive(Debug, Clone)]
pub struct EvmRpcError(pub String);

impl std::fmt::Display for EvmRpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EvmRpcError {}

/// Decoded ERC-20 `Transfer(address,address,uint256)` event log.
#[derive(Debug, Clone)]
pub struct EvmTransferLog {
    /// Transaction hash (`0x` + 64 lowercase hex chars).
    pub tx_hash: String,
    /// Log index within the transaction receipt.
    pub log_index: u64,
    /// Block number carrying the log.
    pub block_number: u64,
    /// Lowercase `0x`-prefixed token contract address that emitted the event.
    pub token_contract: String,
    /// Lowercase `0x`-prefixed sender address (`from` topic).
    pub from: String,
    /// Lowercase `0x`-prefixed recipient address (`to` topic).
    pub to: String,
    /// Transferred amount in token base units (`uint256` clamped to `u128`).
    pub amount_base_units: u128,
}

/// Verified transaction receipt summary from `eth_getTransactionReceipt`.
#[derive(Debug, Clone)]
pub struct EvmTxReceipt {
    /// Whether `receipt.status == "0x1"`.
    pub status_ok: bool,
    /// Block number where the transaction was mined.
    pub block_number: u64,
    /// ERC-20 `Transfer` logs contained in this receipt.
    pub logs: Vec<EvmTransferLog>,
}

/// Multi-chain JSON-RPC adapter trait for reading EVM blocks, logs, receipts, and metadata.
pub trait EvmChainClient: std::fmt::Debug + Send + Sync {
    /// Reads `eth_chainId` for `chain_key`.
    fn chain_id<'a>(
        &'a self,
        chain_key: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<u64, EvmRpcError>> + Send + 'a>>;

    /// Reads ERC-20 `decimals()` (`0x313ce567`) on `contract`.
    fn token_decimals<'a>(
        &'a self,
        chain_key: &'a str,
        contract: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<u8, EvmRpcError>> + Send + 'a>>;

    /// Reads the latest finalized/head block number (`eth_blockNumber`).
    fn latest_block<'a>(
        &'a self,
        chain_key: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<u64, EvmRpcError>> + Send + 'a>>;

    /// Scans bounded ERC-20 `Transfer` logs (`to_block - from_block <= 2000`) targeting `to_addresses`.
    fn transfer_logs<'a>(
        &'a self,
        chain_key: &'a str,
        contracts: &'a [String],
        to_addresses: &'a [String],
        from_block: u64,
        to_block: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<EvmTransferLog>, EvmRpcError>> + Send + 'a>>;

    /// Fetches `eth_getTransactionReceipt` for `tx_hash`.
    fn tx_receipt<'a>(
        &'a self,
        chain_key: &'a str,
        tx_hash: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<EvmTxReceipt>, EvmRpcError>> + Send + 'a>>;

    /// Fetches `block.timestamp` (Unix seconds) via `eth_getBlockByNumber`.
    fn block_timestamp<'a>(
        &'a self,
        chain_key: &'a str,
        block_number: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i64>, EvmRpcError>> + Send + 'a>>;
}

/// Watch-only address deriver mapping `0/{index}` to an EIP-55 checksummed EVM address.
pub trait EvmAddressDeriver: std::fmt::Debug + Send + Sync {
    /// Derives the non-hardened child `0/{index}` EIP-55 address without holding private keys.
    fn derive_address(&self, index: u32) -> Result<String, String>;
}

/// Runtime bundle coordinating EVM intent derivation, RPC confirmation, and sanctions screening.
#[derive(Debug, Clone)]
pub struct EvmRailVerifier {
    /// Multi-chain JSON-RPC client (or in-process test stub).
    pub client: Arc<dyn EvmChainClient>,
    /// Watch-only HD `xpub` deriver.
    pub deriver: Arc<dyn EvmAddressDeriver>,
    /// Pinned EVM chain/asset terms.
    pub terms: EvmTerms,
    /// Optional pre-credit payer sanctions screen.
    pub sanctions: Option<Arc<dyn SanctionsScreen>>,
}

impl EvmRailVerifier {
    /// Creates a new [`EvmRailVerifier`] without a sanctions screen.
    #[must_use]
    pub fn new(
        client: Arc<dyn EvmChainClient>,
        deriver: Arc<dyn EvmAddressDeriver>,
        terms: EvmTerms,
    ) -> Self {
        Self {
            client,
            deriver,
            terms,
            sanctions: None,
        }
    }

    /// Attaches a payer sanctions screen to this verifier.
    #[must_use]
    pub fn with_sanctions(mut self, sanctions: Arc<dyn SanctionsScreen>) -> Self {
        self.sanctions = Some(sanctions);
        self
    }

    /// Verifies `eth_chainId` and every token contract's `decimals()` at boot.
    pub async fn verify_boot(&self) -> Result<(), String> {
        for (chain_key, chain) in &self.terms.chains {
            let actual_chain_id = self
                .client
                .chain_id(chain_key)
                .await
                .map_err(|e| format!("evm chain {chain_key} eth_chainId failed: {e}"))?;
            if actual_chain_id != chain.chain_id {
                return Err(format!(
                    "evm chain {chain_key} returned chainId {actual_chain_id}, expected {}",
                    chain.chain_id
                ));
            }
            for (asset_key, asset) in &chain.assets {
                let actual_decimals = self
                    .client
                    .token_decimals(chain_key, &asset.token_contract)
                    .await
                    .map_err(|e| {
                        format!(
                            "evm token {chain_key}/{asset_key} ({}) decimals() failed: {e}",
                            asset.token_contract
                        )
                    })?;
                if actual_decimals != asset.token_decimals {
                    return Err(format!(
                        "evm token {chain_key}/{asset_key} ({}) reported {actual_decimals} decimals, expected {}",
                        asset.token_contract, asset.token_decimals
                    ));
                }
            }
        }
        Ok(())
    }

    /// Screens an address if sanctions screening is configured.
    pub(super) async fn screen_sender(&self, address: &str) -> ScreenVerdict {
        match &self.sanctions {
            Some(screen) => screen.screen(address).await,
            None => ScreenVerdict::Clear,
        }
    }
}

/// Converts credit minor units (`1_000_000` = `$1.00`) to exact integer ERC-20 base units.
pub fn usd_minor_to_base_units(amount_minor: i64, token_decimals: u8) -> Result<u128, WalletError> {
    if amount_minor <= 0 || token_decimals > 30 {
        return Err(invalid("invalid evm deposit amount or token decimals"));
    }
    let amt = u128::try_from(amount_minor).map_err(|_| invalid("negative deposit amount"))?;
    if token_decimals >= 6 {
        let scale = 10u128
            .checked_pow(u32::from(token_decimals - 6))
            .ok_or_else(|| invalid("token decimals overflow"))?;
        amt.checked_mul(scale)
            .ok_or_else(|| invalid("evm base units overflow"))
    } else {
        let div = 10u128
            .checked_pow(u32::from(6 - token_decimals))
            .ok_or_else(|| invalid("token decimals overflow"))?;
        if !amt.is_multiple_of(div) {
            return Err(invalid(
                "deposit amount is finer than the token's minimum decimal unit",
            ));
        }
        Ok(amt / div)
    }
}

/// Converts ERC-20 base units back to floored USD credit minor units (`1_000_000` = `$1.00`).
#[must_use]
pub fn base_units_to_usd_minor(base_units: u128, token_decimals: u8) -> i64 {
    let minor_u128 = if token_decimals >= 6 {
        let scale = 10u128.saturating_pow(u32::from(token_decimals - 6));
        base_units.checked_div(scale).unwrap_or(0)
    } else {
        let mul = 10u128.saturating_pow(u32::from(6 - token_decimals));
        base_units.saturating_mul(mul)
    };
    i64::try_from(minor_u128).unwrap_or(i64::MAX)
}

/// Formats integer ERC-20 base units as a clean exact decimal string (`"10.00"`).
#[must_use]
pub fn format_base_units_display(base_units: u128, token_decimals: u8) -> String {
    if token_decimals == 0 {
        return base_units.to_string();
    }
    let div = 10u128.saturating_pow(u32::from(token_decimals));
    let whole = base_units / div;
    let frac = base_units % div;
    let width = usize::from(token_decimals);
    let full = format!("{frac:0width$}");
    let trimmed = full.trim_end_matches('0');
    let shown = if trimmed.len() < 2 {
        &full[..full.len().min(2)]
    } else {
        trimmed
    };
    format!("{whole}.{shown}")
}

/// Returned when `POST /api/v1/topups/evm` creates or replays an intent.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvmIntent {
    /// Durable deposit identifier.
    pub deposit_id: Uuid,
    /// Chain key (`"base"`, `"arbitrum"`, ...).
    pub chain: String,
    /// Numeric EVM chain id.
    pub chain_id: u64,
    /// Asset key (`"usdc"`, `"usdt"`).
    pub asset: String,
    /// Token contract address on that chain.
    pub token_contract: String,
    /// Token decimals.
    pub token_decimals: u8,
    /// Unique EIP-55 deposit address for this intent.
    pub pay_to: String,
    /// Exact required base units serialized as decimal string.
    pub amount_base_units: String,
    /// Exact human-readable stablecoin amount string.
    pub amount_display: String,
    /// Required confirmations before crediting.
    pub min_confirmations: i32,
    /// Observed confirmations so far.
    pub current_confirmations: i32,
    /// RFC-3339 intent expiration deadline.
    pub expires_at: String,
}

/// High-level confirmation outcome used by polling and HTTP confirmation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EvmCredit {
    /// Deposit was already or newly credited (status `credited` or `overpaid`).
    Credited(EvmConfirmOutcome),
    /// Transfer detected on-chain but waiting for enough confirmations.
    PendingConfirmations {
        /// Confirmed blocks observed so far.
        current_confirmations: i32,
        /// Required confirmation count.
        min_confirmations: i32,
    },
    /// No matching transfer observed yet.
    Unpaid,
    /// RPC or sanctions screen temporarily unavailable; retry safely.
    Deferred,
    /// Transfer delivered fewer base units than required (no credit).
    Underpaid,
    /// Transfer landed after the intent's deadline (no credit).
    Late,
    /// Sender hit sanctions screening (no credit; parked in queue).
    Flagged,
}

/// API payload returned by `POST /api/v1/topups/evm/confirm`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvmConfirmOutcome {
    /// Deposit UUID.
    pub deposit_id: Uuid,
    /// Current lifecycle status (`pending`, `credited`, `overpaid`, `underpaid`, `late`, `flagged`, `expired`).
    pub status: String,
    /// Observed block confirmations.
    pub current_confirmations: i32,
    /// Required block confirmations.
    pub min_confirmations: i32,
    /// Credited or delivered credit minor units.
    pub amount_minor: i64,
    /// Ledger entry UUID once credited.
    pub entry_id: Option<Uuid>,
    /// Matched transaction hash, when known.
    pub tx_hash: Option<String>,
}

/// Customer-visible summary of an EVM deposit intent (`GET /api/v1/topups/evm/deposits`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvmDepositSummary {
    /// Deposit UUID.
    pub deposit_id: Uuid,
    /// Chain key.
    pub chain: String,
    /// Chain ID.
    pub chain_id: u64,
    /// Asset key.
    pub asset: String,
    /// ERC-20 token contract.
    pub token_contract: String,
    /// Dedicated deposit address.
    pub pay_to: String,
    /// Expected base units string.
    pub amount_base_units: String,
    /// Human-readable stablecoin amount.
    pub amount_display: String,
    /// Requested credit minor units.
    pub amount_minor: i64,
    /// Received credit minor units when settled/exceptioned.
    pub received_minor: Option<i64>,
    /// Lifecycle status.
    pub status: String,
    /// Required confirmations.
    pub min_confirmations: i32,
    /// Current confirmations.
    pub current_confirmations: i32,
    /// Transaction hash once observed.
    pub tx_hash: Option<String>,
    /// Expiry timestamp (RFC-3339).
    pub expires_at: String,
    /// Created timestamp (RFC-3339).
    pub created_at: String,
}

/// Metrics returned by one `evm-deposits` background pass.
#[derive(Debug, Clone, Copy, Default)]
pub struct EvmPollSummary {
    /// Number of intents checked or touched during the pass.
    pub checked: u64,
    /// Number of deposits credited (or settled as overpaid).
    pub credited: u64,
    /// Number of deposits transitioned to `expired`.
    pub expired: u64,
    /// Number of deposits moved to exception statuses (`underpaid`, `late`, `flagged`).
    pub exceptions: u64,
}

/// Operator view row across `solana` and `crypto-evm` exceptions (`GET /api/v1/business/crypto/exceptions`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CryptoExceptionRow {
    /// Deposit UUID.
    pub deposit_id: Uuid,
    /// Organization UUID.
    pub organization_id: Uuid,
    /// Organization display name.
    pub organization: String,
    /// Rail name (`"solana"` or `"crypto-evm"`).
    pub rail: String,
    /// Exception status (`underpaid`, `overpaid`, `late`, `flagged`).
    pub status: String,
    /// Opened credit minor units.
    pub amount_minor: i64,
    /// Received/shortfall credit minor units, when recorded.
    pub received_minor: Option<i64>,
    /// Chain transaction hash/signature, when present.
    pub tx_hash: Option<String>,
    /// Payer/sender address, when recorded.
    pub sender_address: Option<String>,
    /// Additional metadata JSON (chainId, overageBaseUnits, screening, etc.).
    pub meta: serde_json::Value,
    /// Created timestamp (RFC-3339).
    pub created_at: String,
    /// Updated timestamp (RFC-3339).
    pub updated_at: String,
}

/// Flattened crypto deposit reconciliation record for CSV export (`GET /api/v1/business/crypto/reconciliation.csv`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CryptoReconciliationRow {
    /// Deposit UUID.
    pub deposit_id: Uuid,
    /// Organization UUID.
    pub organization_id: Uuid,
    /// Organization display name.
    pub organization: String,
    /// Rail (`"solana"` or `"crypto-evm"`).
    pub rail: String,
    /// Chain/network identifier.
    pub chain: String,
    /// Asset key (`usdc`, `usdt`, `sol`).
    pub asset: String,
    /// Deposit status.
    pub status: String,
    /// Opened amount minor units.
    pub amount_minor: i64,
    /// Received amount minor units.
    pub received_minor: Option<i64>,
    /// Destination address.
    pub pay_to: String,
    /// Sender/payer address, when observed.
    pub sender_address: String,
    /// On-chain tx hash/signature, when observed.
    pub tx_hash: String,
    /// Ledger entry UUID once credited.
    pub entry_id: Option<Uuid>,
    /// Created timestamp (RFC-3339).
    pub created_at: String,
}
