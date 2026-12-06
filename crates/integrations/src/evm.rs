//! Multi-chain EVM JSON-RPC client with endpoint failover, cooldowns,
//! `eth_chainId` + ERC-20 `decimals()` boot checks, and bounded `eth_getLogs` scanning.

use oxsum_core::{EvmChainClient, EvmRpcError, EvmTransferLog, EvmTxReceipt};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// ERC-20 `Transfer(address indexed from, address indexed to, uint256 value)` topic0.
pub const TRANSFER_EVENT_TOPIC: &str =
    "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";

/// Canonical EVM chain metadata and built-in stablecoin contract defaults.
#[derive(Debug, Clone, Copy)]
pub struct CanonicalChain {
    /// Lowercase chain key (`"base"`, `"arbitrum"`, etc.).
    pub key: &'static str,
    /// Numeric EIP-155 chain ID.
    pub chain_id: u64,
    /// Default confirmation depth before crediting.
    pub default_min_confirmations: i32,
    /// Default USDC contract address + decimals.
    pub usdc: (&'static str, u8),
    /// Optional default USDT contract address + decimals.
    pub usdt: Option<(&'static str, u8)>,
}

/// Built-in canonical EVM networks and verified USDC/USDT contracts.
pub const CANONICAL_EVM_CHAINS: &[CanonicalChain] = &[
    CanonicalChain {
        key: "base",
        chain_id: 8453,
        default_min_confirmations: 12,
        usdc: ("0x833589fcd6edb6e08f4c7c32d4f71b54bda02913", 6),
        usdt: None,
    },
    CanonicalChain {
        key: "arbitrum",
        chain_id: 42161,
        default_min_confirmations: 12,
        usdc: ("0xaf88d065e77c8cc2239327c5edb3a432268e5831", 6),
        usdt: Some(("0xfd086bc7cd5c481dcc9c85ebe478a1c0b69fcbb9", 6)),
    },
    CanonicalChain {
        key: "polygon",
        chain_id: 137,
        default_min_confirmations: 64,
        usdc: ("0x3c499c542cef5e3811e1192ce70d8cc03d5c3359", 6),
        usdt: Some(("0xc2132d05d31c914a87c6611c10748aeb04b58e8f", 6)),
    },
    CanonicalChain {
        key: "optimism",
        chain_id: 10,
        default_min_confirmations: 12,
        usdc: ("0x0b2c639c533813f4aa9d7837caf62653d097ff85", 6),
        usdt: Some(("0x94b008aa00579c1307b0ef2c499ad98a8ce58e58", 6)),
    },
    CanonicalChain {
        key: "bsc",
        chain_id: 56,
        default_min_confirmations: 15,
        usdc: ("0x8ac76a51cc950d9822d68b83fe1ad97b32cd580d", 18),
        usdt: Some(("0x55d398326f99059ff775485246999027b3197955", 18)),
    },
    CanonicalChain {
        key: "ethereum",
        chain_id: 1,
        default_min_confirmations: 12,
        usdc: ("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48", 6),
        usdt: Some(("0xdac17f958d2ee523a2206206994597c13d831ec7", 6)),
    },
];

/// Looks up built-in chain defaults by lowercase key.
#[must_use]
pub fn find_canonical_chain(key: &str) -> Option<&'static CanonicalChain> {
    let norm = key.trim().to_ascii_lowercase();
    CANONICAL_EVM_CHAINS.iter().find(|c| c.key == norm)
}

#[derive(Debug, Default)]
struct EndpointHealth {
    consecutive_failures: u32,
    cooldown_until: Option<Instant>,
}

/// Failover JSON-RPC pool across configured EVM chains.
#[derive(Debug)]
pub struct MultiChainEvmClient {
    http: reqwest::Client,
    pools: BTreeMap<String, Vec<String>>,
    health: Mutex<BTreeMap<String, EndpointHealth>>,
}

impl MultiChainEvmClient {
    /// Builds a client mapping each chain key to its failover RPC endpoint URLs.
    pub fn try_new(
        http: reqwest::Client,
        pools: BTreeMap<String, Vec<String>>,
    ) -> Result<Self, EvmRpcError> {
        if pools.is_empty() {
            return Err(EvmRpcError(
                "at least one EVM chain pool is required".into(),
            ));
        }
        for (chain, urls) in &pools {
            if urls.is_empty() {
                return Err(EvmRpcError(format!(
                    "EVM chain {chain} must configure at least one RPC URL"
                )));
            }
            for url in urls {
                let parsed = reqwest::Url::parse(url)
                    .map_err(|e| EvmRpcError(format!("invalid EVM RPC URL {url}: {e}")))?;
                if parsed.host_str().is_none() {
                    return Err(EvmRpcError(format!("EVM RPC URL {url} has no host")));
                }
            }
        }
        Ok(Self {
            http,
            pools,
            health: Mutex::new(BTreeMap::new()),
        })
    }

    async fn rpc_call(
        &self,
        chain_key: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, EvmRpcError> {
        let urls = self
            .pools
            .get(chain_key)
            .ok_or_else(|| EvmRpcError(format!("unknown EVM chain {chain_key}")))?
            .clone();
        let now = Instant::now();
        let ordered = {
            let guard = self
                .health
                .lock()
                .expect("evm endpoint health mutex poisoned");
            let mut ready = Vec::new();
            let mut cooling = Vec::new();
            for url in urls {
                if guard
                    .get(&url)
                    .and_then(|h| h.cooldown_until)
                    .is_some_and(|until| until > now)
                {
                    cooling.push(url);
                } else {
                    ready.push(url);
                }
            }
            ready.extend(cooling);
            ready
        };

        let payload = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        });

        let mut last_err = String::from("no RPC endpoints tried");
        for url in ordered {
            let resp = self
                .http
                .post(&url)
                .json(&payload)
                .timeout(Duration::from_secs(10))
                .send()
                .await;
            match resp {
                Ok(ok_resp) if ok_resp.status().is_success() => {
                    match ok_resp.json::<Value>().await {
                        Ok(body) => {
                            if let Some(err) = body.get("error").filter(|v| !v.is_null()) {
                                last_err = format!("RPC {method} error: {err}");
                                self.record_failure(&url);
                                continue;
                            }
                            if let Some(res) = body.get("result") {
                                self.record_success(&url);
                                return Ok(res.clone());
                            }
                            last_err = format!("RPC {method} missing result field");
                            self.record_failure(&url);
                        }
                        Err(e) => {
                            last_err = format!("RPC {method} bad JSON: {e}");
                            self.record_failure(&url);
                        }
                    }
                }
                Ok(bad_resp) => {
                    last_err = format!("RPC {method} HTTP {}", bad_resp.status());
                    self.record_failure(&url);
                }
                Err(e) => {
                    last_err = format!("RPC {method} transport error: {e}");
                    self.record_failure(&url);
                }
            }
        }
        Err(EvmRpcError(last_err))
    }

    fn record_failure(&self, url: &str) {
        let mut guard = self
            .health
            .lock()
            .expect("evm endpoint health mutex poisoned");
        let entry = guard.entry(url.to_owned()).or_default();
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        if entry.consecutive_failures >= 2 {
            entry.cooldown_until = Some(Instant::now() + Duration::from_secs(30));
        }
    }

    fn record_success(&self, url: &str) {
        let mut guard = self
            .health
            .lock()
            .expect("evm endpoint health mutex poisoned");
        if let Some(entry) = guard.get_mut(url) {
            entry.consecutive_failures = 0;
            entry.cooldown_until = None;
        }
    }
}

fn parse_hex_u64(v: &Value, name: &str) -> Result<u64, EvmRpcError> {
    let raw = v
        .as_str()
        .ok_or_else(|| EvmRpcError(format!("{name} must be hex string")))?;
    let hex = raw
        .trim()
        .strip_prefix("0x")
        .or_else(|| raw.trim().strip_prefix("0X"))
        .unwrap_or(raw.trim());
    if hex.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(hex, 16).map_err(|e| EvmRpcError(format!("invalid hex {name} {raw}: {e}")))
}

fn parse_hex_u128(raw: &str) -> Result<u128, EvmRpcError> {
    let hex = raw
        .trim()
        .strip_prefix("0x")
        .or_else(|| raw.trim().strip_prefix("0X"))
        .unwrap_or(raw.trim());
    if hex.is_empty() {
        return Ok(0);
    }
    let clean = hex.trim_start_matches('0');
    if clean.is_empty() {
        return Ok(0);
    }
    if clean.len() > 32 {
        return Ok(u128::MAX);
    }
    u128::from_str_radix(clean, 16).map_err(|e| EvmRpcError(format!("invalid hex uint256: {e}")))
}

fn topic_to_address(topic: &str) -> Option<String> {
    let hex = topic
        .trim()
        .strip_prefix("0x")
        .or_else(|| topic.trim().strip_prefix("0X"))
        .unwrap_or(topic.trim());
    if hex.len() < 40 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("0x{}", hex[hex.len() - 40..].to_ascii_lowercase()))
}

fn address_to_topic(address: &str) -> String {
    let hex = address
        .trim()
        .strip_prefix("0x")
        .or_else(|| address.trim().strip_prefix("0X"))
        .unwrap_or(address.trim())
        .to_ascii_lowercase();
    format!("0x{hex:0>64}")
}

fn decode_transfer_log(item: &Value) -> Option<EvmTransferLog> {
    if item["removed"].as_bool() == Some(true) {
        return None;
    }
    let topics = item["topics"].as_array()?;
    if topics.len() < 3 {
        return None;
    }
    let topic0 = topics[0].as_str()?.to_ascii_lowercase();
    if topic0 != TRANSFER_EVENT_TOPIC {
        return None;
    }
    let from = topic_to_address(topics[1].as_str()?)?;
    let to = topic_to_address(topics[2].as_str()?)?;
    let token_contract = item["address"].as_str()?.to_ascii_lowercase();
    let tx_hash = item["transactionHash"].as_str()?.to_ascii_lowercase();
    let log_index = parse_hex_u64(&item["logIndex"], "logIndex").ok()?;
    let block_number = parse_hex_u64(&item["blockNumber"], "blockNumber").ok()?;
    let amount_base_units = parse_hex_u128(item["data"].as_str()?).ok()?;
    Some(EvmTransferLog {
        tx_hash,
        log_index,
        block_number,
        token_contract,
        from,
        to,
        amount_base_units,
    })
}

impl EvmChainClient for MultiChainEvmClient {
    fn chain_id<'a>(
        &'a self,
        chain_key: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<u64, EvmRpcError>> + Send + 'a>> {
        Box::pin(async move {
            let res = self.rpc_call(chain_key, "eth_chainId", json!([])).await?;
            parse_hex_u64(&res, "eth_chainId")
        })
    }

    fn token_decimals<'a>(
        &'a self,
        chain_key: &'a str,
        contract: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<u8, EvmRpcError>> + Send + 'a>> {
        Box::pin(async move {
            let res = self
                .rpc_call(
                    chain_key,
                    "eth_call",
                    json!([{ "to": contract, "data": "0x313ce567" }, "latest"]),
                )
                .await?;
            let raw = res
                .as_str()
                .ok_or_else(|| EvmRpcError("decimals() response must be hex string".into()))?;
            let val = parse_hex_u128(raw)?;
            u8::try_from(val).map_err(|_| EvmRpcError(format!("decimals() out of u8 range: {val}")))
        })
    }

    fn latest_block<'a>(
        &'a self,
        chain_key: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<u64, EvmRpcError>> + Send + 'a>> {
        Box::pin(async move {
            let res = self
                .rpc_call(chain_key, "eth_blockNumber", json!([]))
                .await?;
            parse_hex_u64(&res, "eth_blockNumber")
        })
    }

    fn transfer_logs<'a>(
        &'a self,
        chain_key: &'a str,
        contracts: &'a [String],
        to_addresses: &'a [String],
        from_block: u64,
        to_block: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<EvmTransferLog>, EvmRpcError>> + Send + 'a>> {
        Box::pin(async move {
            if to_block.saturating_sub(from_block) > 2000 {
                return Err(EvmRpcError("eth_getLogs range exceeds 2000 blocks".into()));
            }
            if contracts.is_empty() || to_addresses.is_empty() {
                return Ok(Vec::new());
            }
            let to_topics: Vec<String> = to_addresses.iter().map(|a| address_to_topic(a)).collect();
            let filter = json!({
                "address": contracts,
                "fromBlock": format!("0x{from_block:x}"),
                "toBlock": format!("0x{to_block:x}"),
                "topics": [TRANSFER_EVENT_TOPIC, Value::Null, to_topics],
            });
            let res = self
                .rpc_call(chain_key, "eth_getLogs", json!([filter]))
                .await?;
            let arr = res
                .as_array()
                .ok_or_else(|| EvmRpcError("eth_getLogs must return JSON array".into()))?;
            Ok(arr.iter().filter_map(decode_transfer_log).collect())
        })
    }

    fn tx_receipt<'a>(
        &'a self,
        chain_key: &'a str,
        tx_hash: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<EvmTxReceipt>, EvmRpcError>> + Send + 'a>> {
        Box::pin(async move {
            let res = self
                .rpc_call(chain_key, "eth_getTransactionReceipt", json!([tx_hash]))
                .await?;
            if res.is_null() {
                return Ok(None);
            }
            let status_ok = res["status"].as_str() == Some("0x1");
            let block_number = parse_hex_u64(&res["blockNumber"], "receipt.blockNumber")?;
            let logs = res["logs"]
                .as_array()
                .map(|arr| arr.iter().filter_map(decode_transfer_log).collect())
                .unwrap_or_default();
            Ok(Some(EvmTxReceipt {
                status_ok,
                block_number,
                logs,
            }))
        })
    }

    fn block_timestamp<'a>(
        &'a self,
        chain_key: &'a str,
        block_number: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i64>, EvmRpcError>> + Send + 'a>> {
        Box::pin(async move {
            let res = self
                .rpc_call(
                    chain_key,
                    "eth_getBlockByNumber",
                    json!([format!("0x{block_number:x}"), false]),
                )
                .await?;
            if res.is_null() {
                return Ok(None);
            }
            let ts_u64 = parse_hex_u64(&res["timestamp"], "block.timestamp")?;
            let ts = i64::try_from(ts_u64)
                .map_err(|_| EvmRpcError("block timestamp exceeds i64".into()))?;
            Ok(Some(ts))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_transfer_log_and_pads_topics() {
        assert_eq!(
            address_to_topic("0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"),
            "0x0000000000000000000000005aaeb6053f3e94c9b9a09f33669435e7ef1beaed"
        );
        let item = json!({
            "address": "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
            "blockNumber": "0x64",
            "logIndex": "0x2",
            "transactionHash": "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "topics": [
                TRANSFER_EVENT_TOPIC,
                "0x0000000000000000000000001111111111111111111111111111111111111111",
                "0x0000000000000000000000005aaeb6053f3e94c9b9a09f33669435e7ef1beaed"
            ],
            "data": "0x00000000000000000000000000000000000000000000000000000000004c4b40"
        });
        let log = decode_transfer_log(&item).unwrap();
        assert_eq!(log.block_number, 100);
        assert_eq!(log.log_index, 2);
        assert_eq!(log.amount_base_units, 5_000_000);
        assert_eq!(log.from, "0x1111111111111111111111111111111111111111");
        assert_eq!(log.to, "0x5aaeb6053f3e94c9b9a09f33669435e7ef1beaed");
    }
}
