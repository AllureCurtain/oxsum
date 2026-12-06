//! PR-5 end-to-end tests: Direct non-custodial EVM stablecoins (`crypto-evm` on Base/BSC),
//! BIP-32 watch-only HD derivation, boot `chainId`/`decimals()` check, finality progression,
//! `(chainId, txHash, logIndex)` replay protection, exception flows (`underpaid`/`overpaid`/`late`/`flagged`),
//! 24h expired rescue, business exception/CSV formula-injection safety, and NOWPayments IPN flow.
#[path = "../../../core/tests/support/integration.rs"]
mod setup;

use axum::body::Body;
use axum::extract::{Path as AxumPath, State as AxumState};
use axum::http::{Request, StatusCode};
use axum::routing::post;
use axum::{Json, Router, Router as AxumRouter};
use hmac::{KeyInit, Mac, SimpleHmac};
use http_body_util::BodyExt;
use oxsum_core::{
    CollectionCurrency, Db, EvmAddressDeriver, EvmAssetTerms, EvmChainClient, EvmChainTerms,
    EvmRailVerifier, EvmTerms, NewUser, Retention, SanctionsScreen, SecretKey, kinds,
};
use oxsum_integrations::evm::{MultiChainEvmClient, TRANSFER_EVENT_TOPIC};
use oxsum_integrations::evm_hd::EvmXpub;
use oxsum_integrations::nowpayments::canonicalize_json;
use oxsum_integrations::sanctions::CompositeSanctions;
use oxsum_server::jobs::{JobContext, run_due};
use oxsum_server::{Config, Metrics, Signup};
use serde_json::{Value, json};
use sha2::Sha512;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tower::ServiceExt;
use uuid::Uuid;

const TEST_XPUB: &str = "xpub661MyMwAqRbcFtXgS5sYJABqqG9YLmC4Q1Rdap9gSE8NqtwybGhePY2gZ29ESFjqJoCu1Rupje8YtGqsefD265TMg7usUDFdp6W1EGMcet8";
const BASE_USDC: &str = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
const BSC_USDT: &str = "0x55d398326f99059ff775485246999027b3197955";
const CLEAR_SENDER: &str = "0x1111111111111111111111111111111111111111";
const SDN_TORNADO_SENDER: &str = "0x8589427373D6D84E98730D7795D8F6F8731FDA16";

#[derive(Clone)]
struct StubLogEntry {
    tx_hash: String,
    log_index: u64,
    block_number: u64,
    token_contract: String,
    from: String,
    to: String,
    amount_base_units: u128,
}

#[derive(Default)]
struct RpcStubState {
    latest_block: AtomicU64,
    block_timestamp: AtomicI64,
    base_usdc_decimals_override: Mutex<Option<u8>>,
    logs: Mutex<Vec<StubLogEntry>>,
    reverted_txs: Mutex<Vec<String>>,
}

fn address_topic(addr: &str) -> String {
    let clean = addr
        .trim()
        .strip_prefix("0x")
        .or_else(|| addr.trim().strip_prefix("0X"))
        .unwrap_or(addr.trim())
        .to_ascii_lowercase();
    format!("0x{clean:0>64}")
}

fn u128_data_hex(val: u128) -> String {
    format!("0x{val:064x}")
}

async fn handle_rpc(
    AxumPath(chain): AxumPath<String>,
    AxumState(state): AxumState<Arc<RpcStubState>>,
    Json(req): Json<Value>,
) -> Json<Value> {
    let method = req["method"].as_str().unwrap_or("");
    let id = req["id"].clone();
    let result = match method {
        "eth_chainId" => match chain.as_str() {
            "base" => json!("0x2105"),
            "bsc" => json!("0x38"),
            _ => json!("0x1"),
        },
        "eth_call" => {
            let dec = if chain == "base" {
                state
                    .base_usdc_decimals_override
                    .lock()
                    .unwrap()
                    .unwrap_or(6)
            } else {
                18
            };
            json!(format!("0x{dec:064x}"))
        }
        "eth_blockNumber" => {
            json!(format!(
                "0x{:x}",
                state.latest_block.load(Ordering::Relaxed)
            ))
        }
        "eth_getBlockByNumber" => {
            let ts = state.block_timestamp.load(Ordering::Relaxed);
            json!({ "timestamp": format!("0x{ts:x}") })
        }
        "eth_getLogs" => {
            let filter = &req["params"][0];
            let to_topics: Vec<String> = filter["topics"][2]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_ascii_lowercase)
                        .collect()
                })
                .unwrap_or_default();
            let logs = state.logs.lock().unwrap();
            let items: Vec<Value> = logs
                .iter()
                .filter(|l| to_topics.is_empty() || to_topics.contains(&address_topic(&l.to)))
                .map(|l| {
                    json!({
                        "address": l.token_contract,
                        "topics": [TRANSFER_EVENT_TOPIC, address_topic(&l.from), address_topic(&l.to)],
                        "data": u128_data_hex(l.amount_base_units),
                        "transactionHash": l.tx_hash,
                        "logIndex": format!("0x{:x}", l.log_index),
                        "blockNumber": format!("0x{:x}", l.block_number),
                        "removed": false,
                    })
                })
                .collect();
            json!(items)
        }
        "eth_getTransactionReceipt" => {
            let tx_hash = req["params"][0].as_str().unwrap_or("").to_ascii_lowercase();
            let reverted = state.reverted_txs.lock().unwrap().contains(&tx_hash);
            let logs = state.logs.lock().unwrap();
            let matching: Vec<&StubLogEntry> =
                logs.iter().filter(|l| l.tx_hash == tx_hash).collect();
            if matching.is_empty() {
                Value::Null
            } else {
                let block_num = matching[0].block_number;
                let log_vals: Vec<Value> = matching
                    .into_iter()
                    .map(|l| {
                        json!({
                            "address": l.token_contract,
                            "topics": [TRANSFER_EVENT_TOPIC, address_topic(&l.from), address_topic(&l.to)],
                            "data": u128_data_hex(l.amount_base_units),
                            "transactionHash": l.tx_hash,
                            "logIndex": format!("0x{:x}", l.log_index),
                            "blockNumber": format!("0x{:x}", l.block_number),
                            "removed": false,
                        })
                    })
                    .collect();
                json!({
                    "status": if reverted { "0x0" } else { "0x1" },
                    "blockNumber": format!("0x{block_num:x}"),
                    "logs": log_vals,
                })
            }
        }
        _ => Value::Null,
    };
    Json(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

async fn start_rpc_stub(state: Arc<RpcStubState>) -> String {
    let app = AxumRouter::new()
        .route("/rpc/{chain}", post(handle_rpc))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

fn build_verifier(rpc_origin: &str) -> EvmRailVerifier {
    let mut pools = BTreeMap::new();
    pools.insert("base".to_owned(), vec![format!("{rpc_origin}/rpc/base")]);
    pools.insert("bsc".to_owned(), vec![format!("{rpc_origin}/rpc/bsc")]);
    let client = MultiChainEvmClient::try_new(reqwest::Client::new(), pools).unwrap();
    let xpub = EvmXpub::parse(TEST_XPUB).unwrap();

    let mut base_assets = BTreeMap::new();
    base_assets.insert(
        "usdc".to_owned(),
        EvmAssetTerms {
            key: "usdc".to_owned(),
            token_contract: BASE_USDC.to_owned(),
            token_decimals: 6,
        },
    );
    let mut bsc_assets = BTreeMap::new();
    bsc_assets.insert(
        "usdt".to_owned(),
        EvmAssetTerms {
            key: "usdt".to_owned(),
            token_contract: BSC_USDT.to_owned(),
            token_decimals: 18,
        },
    );

    let mut chains = BTreeMap::new();
    chains.insert(
        "base".to_owned(),
        EvmChainTerms {
            key: "base".to_owned(),
            chain_id: 8453,
            min_confirmations: 12,
            is_mainnet: true,
            assets: base_assets,
        },
    );
    chains.insert(
        "bsc".to_owned(),
        EvmChainTerms {
            key: "bsc".to_owned(),
            chain_id: 56,
            min_confirmations: 15,
            is_mainnet: true,
            assets: bsc_assets,
        },
    );

    let terms = EvmTerms {
        chains,
        intent_ttl_secs: 3600,
        min_amount_minor: 1,
        max_amount_minor: i64::MAX,
        opens_per_minute: 0,
    };
    let screen = CompositeSanctions::try_new_evm(reqwest::Client::new(), None, None).unwrap();
    EvmRailVerifier::new(
        Arc::new(client) as Arc<dyn EvmChainClient>,
        Arc::new(xpub) as Arc<dyn EvmAddressDeriver>,
        terms,
    )
    .with_sanctions(Arc::new(screen) as Arc<dyn SanctionsScreen>)
}

async fn call_json(
    app: &Router,
    method: &str,
    path: &str,
    body: Value,
    cookie: Option<&str>,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(cookie) = cookie {
        req = req.header("cookie", format!("oxsum_session={cookie}"));
    }
    let payload = if body.is_null() {
        Body::empty()
    } else {
        Body::from(body.to_string())
    };
    let resp = app
        .clone()
        .oneshot(req.body(payload).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn call_text(app: &Router, path: &str, cookie: &str) -> (StatusCode, String) {
    let req = Request::builder()
        .method("GET")
        .uri(path)
        .header("cookie", format!("oxsum_session={cookie}"))
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

async fn setup_world(
    slug: &str,
    verifier: Option<EvmRailVerifier>,
) -> Option<(Router, Db, String, String)> {
    let url = oxsum_testkit::suite_db_url(slug)?;
    let db = Db::connect(&url, 12).await.unwrap();
    db.migrate().await.unwrap();
    let owner = setup::owner(&db).await;
    db.bootstrap_collection_terms(&CollectionCurrency {
        code: "USD".into(),
        rate_per_credit: "1".into(),
    })
    .await
    .unwrap();
    let email = format!("{}@example.com", Uuid::new_v4());
    db.register(NewUser {
        email: email.clone(),
        password: "customer fixture password".into(),
        organization_name: Some("=cmd|' /C calc'!A0".to_owned()),
    })
    .await
    .unwrap();
    let customer_cookie = db
        .login(&email, "customer fixture password")
        .await
        .unwrap()
        .into_session()
        .token;
    let mut config = Config::new(Signup::Invite, None)
        .with_secret(SecretKey::from_bytes([63; 32]))
        .with_public_url("https://shop.example.com");
    if let Some(v) = verifier {
        config = config.with_evm(v);
    }
    let app = oxsum_server::app(db.clone(), config);
    Some((app, db, owner, customer_cookie))
}

#[tokio::test]
async fn evm_boot_check_validates_chain_id_and_decimals() {
    let stub = Arc::new(RpcStubState::default());
    let origin = start_rpc_stub(Arc::clone(&stub)).await;
    let verifier = build_verifier(&origin);

    assert!(verifier.verify_boot().await.is_ok());

    *stub.base_usdc_decimals_override.lock().unwrap() = Some(18);
    let err = verifier.verify_boot().await.unwrap_err();
    assert!(err.contains("decimals"), "{err}");
    assert!(err.contains("expected 6"), "{err}");
}

#[tokio::test]
async fn evm_hd_confirmations_replay_and_exceptions_lifecycle() {
    let now_ts = time::OffsetDateTime::now_utc().unix_timestamp();
    let stub = Arc::new(RpcStubState {
        latest_block: AtomicU64::new(100),
        block_timestamp: AtomicI64::new(now_ts),
        ..Default::default()
    });
    let origin = start_rpc_stub(Arc::clone(&stub)).await;
    let verifier = build_verifier(&origin);
    let Some((app, db, owner, customer_cookie)) =
        setup_world("crypto_evm_lifecycle", Some(verifier.clone())).await
    else {
        return;
    };

    // 1. Open Base 6-decimal USDC intent ($2.50 -> 2_500_000) and BSC 18-decimal USDT intent ($1.00 -> 10^18).
    let (status, base_intent) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm",
        json!({ "chain": "base", "asset": "usdc", "amountMinor": 2_500_000, "idempotencyKey": "evm-k1" }),
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{base_intent}");
    assert_eq!(base_intent["data"]["chainId"], 8453);
    assert_eq!(base_intent["data"]["tokenDecimals"], 6);
    assert_eq!(base_intent["data"]["amountBaseUnits"], "2500000");
    assert_eq!(base_intent["data"]["amountDisplay"], "2.50");
    let deposit1_id = base_intent["data"]["depositId"]
        .as_str()
        .unwrap()
        .to_owned();
    let addr1 = base_intent["data"]["payTo"].as_str().unwrap().to_owned();

    // Idempotent replay returns exact same address & depositId.
    let (status, replay_intent) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm",
        json!({ "chain": "base", "asset": "usdc", "amountMinor": 2_500_000, "idempotencyKey": "evm-k1" }),
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replay_intent["data"]["depositId"], deposit1_id);
    assert_eq!(replay_intent["data"]["payTo"], addr1);

    let (status, bsc_intent) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm",
        json!({ "chain": "bsc", "asset": "usdt", "amountMinor": 1_000_000, "idempotencyKey": "evm-bsc-1" }),
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{bsc_intent}");
    assert_eq!(bsc_intent["data"]["chainId"], 56);
    assert_eq!(bsc_intent["data"]["tokenDecimals"], 18);
    assert_eq!(bsc_intent["data"]["amountBaseUnits"], "1000000000000000000");
    // Same chain allocates monotonically distinct 0/0, 0/1 addresses; separate chains start at 0/0.
    let (_status, base_intent_2) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm",
        json!({ "chain": "base", "asset": "usdc", "amountMinor": 1_000_000, "idempotencyKey": "evm-k2" }),
        Some(&customer_cookie),
    )
    .await;
    let addr2 = base_intent_2["data"]["payTo"].as_str().unwrap().to_owned();
    assert_ne!(addr1, addr2);

    // 2. Confirmation finality: 0 -> 5 -> 12 blocks.
    let tx1 = "0x1111111111111111111111111111111111111111111111111111111111111111";
    stub.logs.lock().unwrap().push(StubLogEntry {
        tx_hash: tx1.to_owned(),
        log_index: 0,
        block_number: 100,
        token_contract: BASE_USDC.to_owned(),
        from: CLEAR_SENDER.to_owned(),
        to: addr1.clone(),
        amount_base_units: 2_500_000,
    });

    // At 0 confirmations -> pending, balance still 0
    let (status, c0) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm/confirm",
        json!({ "depositId": deposit1_id, "txHash": tx1 }),
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{c0}");
    assert_eq!(c0["data"]["status"], "pending");
    assert_eq!(c0["data"]["currentConfirmations"], 0);

    // At 5 confirmations -> pending, balance still 0
    stub.latest_block.store(105, Ordering::Relaxed);
    let (status, c5) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm/confirm",
        json!({ "depositId": deposit1_id, "txHash": tx1 }),
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{c5}");
    assert_eq!(c5["data"]["status"], "pending");
    assert_eq!(c5["data"]["currentConfirmations"], 5);

    let (_, bal_before) = call_json(
        &app,
        "GET",
        "/api/v1/balance",
        Value::Null,
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(bal_before["data"]["availableMinor"], 0);

    // At 12 confirmations -> credited once!
    stub.latest_block.store(112, Ordering::Relaxed);
    let (status, c12) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm/confirm",
        json!({ "depositId": deposit1_id, "txHash": tx1 }),
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{c12}");
    assert_eq!(c12["data"]["status"], "credited");
    assert_eq!(c12["data"]["currentConfirmations"], 12);
    let entry_id = c12["data"]["entryId"].as_str().unwrap().to_owned();

    // Duplicate confirm + background job poll must NOT double-credit.
    let (status, dup) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm/confirm",
        json!({ "depositId": deposit1_id, "txHash": tx1 }),
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{dup}");
    assert_eq!(dup["data"]["entryId"], entry_id);

    sqlx::query(
        "INSERT INTO oxsum.jobs (kind, run_at) VALUES ($1, now() - interval '1 second') ON CONFLICT DO NOTHING",
    )
    .bind(kinds::EVM_DEPOSITS)
    .execute(db.pool())
    .await
    .unwrap();
    let ctx = JobContext {
        hold_timeout: Duration::from_secs(60),
        metrics: Metrics::new(),
        webhook: None,
        retention: Retention::default(),
        upstream_price_sync: false,
        witness: None,
        bill_provider: None,
        solana: None,
        evm: Some(Arc::new(verifier.clone())),
    };
    run_due(&db, &ctx).await;

    let (_, bal_after) = call_json(
        &app,
        "GET",
        "/api/v1/balance",
        Value::Null,
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(bal_after["data"]["availableMinor"], 2_500_000);

    // 3. Cross-org `(chainId, txHash, logIndex)` replay protection:
    let other_email = format!("{}@example.com", Uuid::new_v4());
    db.register(NewUser {
        email: other_email.clone(),
        password: "other password".into(),
        organization_name: None,
    })
    .await
    .unwrap();
    let other_cookie = db
        .login(&other_email, "other password")
        .await
        .unwrap()
        .into_session()
        .token;
    let (_, other_intent) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm",
        json!({ "chain": "base", "asset": "usdc", "amountMinor": 2_500_000, "idempotencyKey": "evm-other-1" }),
        Some(&other_cookie),
    )
    .await;
    let other_dep_id = other_intent["data"]["depositId"]
        .as_str()
        .unwrap()
        .to_owned();
    let other_addr = other_intent["data"]["payTo"].as_str().unwrap().to_owned();
    // Simulate spoofed/colliding `(tx1, log_index 0)` targeting `other_addr`: DB forbids replay!
    stub.logs.lock().unwrap().push(StubLogEntry {
        tx_hash: tx1.to_owned(),
        log_index: 0,
        block_number: 100,
        token_contract: BASE_USDC.to_owned(),
        from: CLEAR_SENDER.to_owned(),
        to: other_addr,
        amount_base_units: 2_500_000,
    });
    let (status, _) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm/confirm",
        json!({ "depositId": other_dep_id, "txHash": tx1 }),
        Some(&other_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (_, other_bal) = call_json(
        &app,
        "GET",
        "/api/v1/balance",
        Value::Null,
        Some(&other_cookie),
    )
    .await;
    assert_eq!(other_bal["data"]["availableMinor"], 0);

    // 4. Underpaid -> 409 Conflict (`underpaid`), Overpaid -> credits opened amount + overage flagged.
    let (_, under_intent) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm",
        json!({ "chain": "base", "asset": "usdc", "amountMinor": 2_000_000, "idempotencyKey": "evm-under" }),
        Some(&customer_cookie),
    )
    .await;
    let under_id = under_intent["data"]["depositId"]
        .as_str()
        .unwrap()
        .to_owned();
    let under_addr = under_intent["data"]["payTo"].as_str().unwrap().to_owned();
    let tx_under = "0x2222222222222222222222222222222222222222222222222222222222222222";
    stub.logs.lock().unwrap().push(StubLogEntry {
        tx_hash: tx_under.to_owned(),
        log_index: 0,
        block_number: 100,
        token_contract: BASE_USDC.to_owned(),
        from: CLEAR_SENDER.to_owned(),
        to: under_addr,
        amount_base_units: 1_500_000,
    });
    let (status, _) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm/confirm",
        json!({ "depositId": under_id, "txHash": tx_under }),
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Overpaid
    let (_, over_intent) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm",
        json!({ "chain": "base", "asset": "usdc", "amountMinor": 1_000_000, "idempotencyKey": "evm-over" }),
        Some(&customer_cookie),
    )
    .await;
    let over_id = over_intent["data"]["depositId"]
        .as_str()
        .unwrap()
        .to_owned();
    let over_addr = over_intent["data"]["payTo"].as_str().unwrap().to_owned();
    let tx_over = "0x3333333333333333333333333333333333333333333333333333333333333333";
    stub.logs.lock().unwrap().push(StubLogEntry {
        tx_hash: tx_over.to_owned(),
        log_index: 0,
        block_number: 100,
        token_contract: BASE_USDC.to_owned(),
        from: CLEAR_SENDER.to_owned(),
        to: over_addr,
        amount_base_units: 1_400_000,
    });
    let (status, over_res) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm/confirm",
        json!({ "depositId": over_id, "txHash": tx_over }),
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{over_res}");
    assert_eq!(over_res["data"]["status"], "overpaid");
    assert_eq!(over_res["data"]["amountMinor"], 1_000_000);

    // OFAC SDN flagged sender -> 409 Conflict (`flagged`), no credit.
    let (_, sdn_intent) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm",
        json!({ "chain": "base", "asset": "usdc", "amountMinor": 1_000_000, "idempotencyKey": "evm-sdn" }),
        Some(&customer_cookie),
    )
    .await;
    let sdn_id = sdn_intent["data"]["depositId"].as_str().unwrap().to_owned();
    let sdn_addr = sdn_intent["data"]["payTo"].as_str().unwrap().to_owned();
    let tx_sdn = "0x4444444444444444444444444444444444444444444444444444444444444444";
    stub.logs.lock().unwrap().push(StubLogEntry {
        tx_hash: tx_sdn.to_owned(),
        log_index: 0,
        block_number: 100,
        token_contract: BASE_USDC.to_owned(),
        from: SDN_TORNADO_SENDER.to_owned(),
        to: sdn_addr,
        amount_base_units: 1_000_000,
    });
    let (status, _) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm/confirm",
        json!({ "depositId": sdn_id, "txHash": tx_sdn }),
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Expired 24h rescue: simulate expiry then late transfer block -> transitions `expired` -> `late`.
    let (_, late_intent) = call_json(
        &app,
        "POST",
        "/api/v1/topups/evm",
        json!({ "chain": "base", "asset": "usdc", "amountMinor": 1_000_000, "idempotencyKey": "evm-late" }),
        Some(&customer_cookie),
    )
    .await;
    let late_id: Uuid = late_intent["data"]["depositId"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let late_addr = late_intent["data"]["payTo"].as_str().unwrap().to_owned();
    sqlx::query(
        "UPDATE oxsum.evm_deposit_addresses SET expires_at = now() - interval '5 minutes' WHERE deposit_id = $1",
    )
    .bind(late_id)
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE oxsum.deposits SET status = 'expired' WHERE deposit_id = $1")
        .bind(late_id)
        .execute(db.pool())
        .await
        .unwrap();
    let tx_late = "0x5555555555555555555555555555555555555555555555555555555555555555";
    stub.block_timestamp.store(now_ts + 60, Ordering::Relaxed);
    stub.logs.lock().unwrap().push(StubLogEntry {
        tx_hash: tx_late.to_owned(),
        log_index: 0,
        block_number: 100,
        token_contract: BASE_USDC.to_owned(),
        from: CLEAR_SENDER.to_owned(),
        to: late_addr,
        amount_base_units: 1_000_000,
    });
    sqlx::query("UPDATE oxsum.jobs SET run_at = now() - interval '1 second' WHERE kind = $1")
        .bind(kinds::EVM_DEPOSITS)
        .execute(db.pool())
        .await
        .unwrap();
    run_due(&db, &ctx).await;

    // 5. Customer deposit history + business exceptions + CSV formula injection escaping.
    let (status, cust_deps) = call_json(
        &app,
        "GET",
        "/api/v1/topups/evm/deposits",
        Value::Null,
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cust_deps}");
    assert!(cust_deps["data"].as_array().unwrap().len() >= 5);

    let (status, exceptions) = call_json(
        &app,
        "GET",
        "/api/v1/business/crypto/exceptions?rail=crypto-evm",
        Value::Null,
        Some(&owner),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{exceptions}");
    let exc_statuses: Vec<&str> = exceptions["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["status"].as_str())
        .collect();
    assert!(exc_statuses.contains(&"underpaid"), "{exc_statuses:?}");
    assert!(exc_statuses.contains(&"overpaid"), "{exc_statuses:?}");
    assert!(exc_statuses.contains(&"flagged"), "{exc_statuses:?}");
    assert!(exc_statuses.contains(&"late"), "{exc_statuses:?}");

    let (status, csv) = call_text(&app, "/api/v1/business/crypto/reconciliation.csv", &owner).await;
    assert_eq!(status, StatusCode::OK);
    assert!(csv.contains("depositId,organizationId,organization,rail"));
    assert!(
        csv.contains("'=cmd|' /C calc'!A0"),
        "CSV must neutralize leading '=': {csv}"
    );
}

#[derive(Default)]
struct NowpaymentsStubState {
    seen: AtomicBool,
}

async fn handle_nowpayments_invoice(
    AxumState(state): AxumState<Arc<NowpaymentsStubState>>,
    Json(body): Json<Value>,
) -> Json<Value> {
    state.seen.store(true, Ordering::Relaxed);
    assert_eq!(body["price_currency"], "usd");
    assert_eq!(body["price_amount"], json!(12.0));
    let oid = body["order_id"].as_str().unwrap_or("x");
    Json(json!({
        "id": format!("inv_{oid}"),
        "invoice_url": format!("https://nowpayments.io/payment/?iid=inv_{oid}"),
    }))
}

fn sign_nowpayments_ipn(secret: &str, value: &Value) -> String {
    let canonical = serde_json::to_string(&canonicalize_json(value)).unwrap();
    let mut mac = <SimpleHmac<Sha512> as KeyInit>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(canonical.as_bytes());
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

async fn run_reconcile(db: &Db) {
    sqlx::query(
        "INSERT INTO oxsum.jobs (kind, run_at) VALUES ($1, now() - interval '1 second') ON CONFLICT DO NOTHING",
    )
    .bind(kinds::RECONCILE)
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query(
        "UPDATE oxsum.jobs SET run_at = now() - interval '1 second' WHERE kind = $1 AND status = 'pending'",
    )
    .bind(kinds::RECONCILE)
    .execute(db.pool())
    .await
    .unwrap();
    let job_ctx = JobContext {
        hold_timeout: Duration::from_secs(60),
        metrics: Metrics::new(),
        webhook: None,
        retention: Retention::default(),
        upstream_price_sync: false,
        witness: None,
        bill_provider: None,
        solana: None,
        evm: None,
    };
    run_due(db, &job_ctx).await;
}

#[tokio::test]
async fn nowpayments_checkout_ipn_hmac_and_partial_payment_protection() {
    let np_state = Arc::new(NowpaymentsStubState::default());
    let np_app = AxumRouter::new()
        .route("/v1/invoice", post(handle_nowpayments_invoice))
        .with_state(Arc::clone(&np_state));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let np_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, np_app).await;
    });

    let Some((app, db, owner, customer_cookie)) = setup_world("crypto_nowpayments", None).await
    else {
        return;
    };

    let ipn_secret = "np_ipn_secret_1234";
    let (create_status, created) = call_json(
        &app,
        "POST",
        "/api/v1/business/merchants",
        json!({
            "idempotencyKey": Uuid::new_v4().to_string(),
            "reason": "enable nowpayments",
            "name": "nowpayments-primary",
            "rail": "nowpayments",
            "mode": "test",
            "accountId": "acct_np",
            "config": {
                "apiUrl": format!("http://{np_addr}"),
                "apiKey": "np_api_key_test",
                "webhookSecret": ipn_secret,
                "destinationPolicy": { "network": "internal", "allowedIps": ["127.0.0.1"] },
                "railOptions": { "payCurrencyWhitelist": ["usdttrc20", "ton"] }
            }
        }),
        Some(&owner),
    )
    .await;
    assert_eq!(create_status, StatusCode::OK, "{created}");
    let merchant_id = created["data"]["merchantId"].as_str().unwrap().to_owned();
    let version_id = created["data"]["versionId"].as_str().unwrap().to_owned();
    let _ = call_json(
        &app,
        "POST",
        &format!("/api/v1/business/merchants/{merchant_id}/status"),
        json!({ "idempotencyKey": Uuid::new_v4().to_string(), "reason": "enable", "enabled": true }),
        Some(&owner),
    )
    .await;
    let _ = call_json(
        &app,
        "POST",
        "/api/v1/business/checkout-routes",
        json!({
            "idempotencyKey": Uuid::new_v4().to_string(),
            "reason": "select nowpayments",
            "rail": "nowpayments",
            "expectedRevision": 0,
            "merchantId": merchant_id
        }),
        Some(&owner),
    )
    .await;

    let (status, order_res) = call_json(
        &app,
        "POST",
        "/api/v1/orders",
        json!({
            "idempotencyKey": "np-order-1",
            "rail": "nowpayments",
            "purpose": "walletTopup",
            "displayAmountMinor": 1200,
            "displayCurrency": "USD"
        }),
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{order_res}");
    assert!(np_state.seen.load(Ordering::Relaxed));
    let order_id = order_res["data"]["order"]["orderId"]
        .as_str()
        .unwrap()
        .to_owned();
    let payment_id = order_id.clone();

    // Unsorted nested JSON IPN: `partially_paid` must move order to `needs_attention` without crediting.
    let partial_payload = json!({
        "z_extra": { "b": 2, "a": 1 },
        "invoice_id": format!("inv_{payment_id}"),
        "payment_id": 778899,
        "payment_status": "partially_paid",
        "price_amount": "12.00",
        "price_currency": "usd",
        "pay_amount": "12.0",
        "actually_paid": "6.0",
        "order_id": payment_id,
    });
    let partial_sig = sign_nowpayments_ipn(ipn_secret, &partial_payload);
    let webhook_path = format!("/api/v1/webhooks/merchants/{merchant_id}/versions/{version_id}");
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(&webhook_path)
                .header("content-type", "application/json")
                .header("x-nowpayments-sig", partial_sig)
                .body(Body::from(partial_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    run_reconcile(&db).await;

    let (_, order_after_partial) = call_json(
        &app,
        "GET",
        &format!("/api/v1/orders/{order_id}"),
        Value::Null,
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(order_after_partial["data"]["status"], "needs_attention");
    let (_, bal_mid) = call_json(
        &app,
        "GET",
        "/api/v1/balance",
        Value::Null,
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(bal_mid["data"]["availableMinor"], 0);

    // Invalid signature is 401.
    let finished_payload = json!({
        "invoice_id": format!("inv_{payment_id}"),
        "payment_id": 778899,
        "payment_status": "finished",
        "price_amount": 12.00,
        "price_currency": "USD",
        "pay_amount": 12.0,
        "actually_paid": 12.0,
        "order_id": payment_id,
    });
    let bad_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(&webhook_path)
                .header("content-type", "application/json")
                .header("x-nowpayments-sig", "00".repeat(64))
                .body(Body::from(finished_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), StatusCode::UNAUTHORIZED);

    // Valid sorted-JSON HMAC-SHA512 `finished` on a fresh order fulfills & credits once.
    let (status, order2) = call_json(
        &app,
        "POST",
        "/api/v1/orders",
        json!({
            "idempotencyKey": "np-order-2",
            "rail": "nowpayments",
            "purpose": "walletTopup",
            "displayAmountMinor": 1200,
            "displayCurrency": "USD"
        }),
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{order2}");
    let credit2_minor = order2["data"]["order"]["amountMinor"].as_i64().unwrap();
    let payment2_id = order2["data"]["order"]["orderId"]
        .as_str()
        .unwrap()
        .to_owned();
    let full_payload = json!({
        "z_meta": { "d": "x", "a": "y" },
        "invoice_id": format!("inv_{payment2_id}"),
        "payment_id": 990011,
        "payment_status": "finished",
        "price_amount": "12.00",
        "price_currency": "USD",
        "pay_amount": "12.0",
        "actually_paid": "12.0",
        "order_id": payment2_id,
    });
    // Intermediate confirmation and incomplete signed success events cannot
    // credit the wallet. A later complete `finished` event still settles once.
    for (field, value, expected_status) in [
        ("payment_status", json!("confirmed"), StatusCode::OK),
        ("pay_amount", Value::Null, StatusCode::BAD_REQUEST),
        ("actually_paid", Value::Null, StatusCode::BAD_REQUEST),
    ] {
        let mut premature = full_payload.clone();
        premature[field] = value;
        let signature = sign_nowpayments_ipn(ipn_secret, &premature);
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(&webhook_path)
                    .header("content-type", "application/json")
                    .header("x-nowpayments-sig", signature)
                    .body(Body::from(premature.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), expected_status);
        run_reconcile(&db).await;
        let (_, balance) = call_json(
            &app,
            "GET",
            "/api/v1/balance",
            Value::Null,
            Some(&customer_cookie),
        )
        .await;
        assert_eq!(balance["data"]["availableMinor"], 0);
    }
    let full_sig = sign_nowpayments_ipn(ipn_secret, &full_payload);
    for _ in 0..2 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(&webhook_path)
                    .header("content-type", "application/json")
                    .header("x-nowpayments-sig", full_sig.clone())
                    .body(Body::from(full_payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }
    run_reconcile(&db).await;

    let (_, bal_final) = call_json(
        &app,
        "GET",
        "/api/v1/balance",
        Value::Null,
        Some(&customer_cookie),
    )
    .await;
    assert_eq!(bal_final["data"]["availableMinor"], credit2_minor);
}
