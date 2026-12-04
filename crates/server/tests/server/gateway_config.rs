//! Phase 1 control-plane tests. Real-process cases require the pinned binary explicitly.

#[path = "gateway_config/process.rs"]
mod process;
#[path = "gateway_config/v2.rs"]
mod v2;

use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use oxsum_core::gateway_config::{
    GatewayConfigPolicy, GatewayConfigSnapshot, GatewayFallback, GatewayRoute,
};
use oxsum_core::{Db, Price, ProviderDestinationPolicy, ProviderNetwork, SecretKey};
use oxsum_server::gateway_config::{
    FileGatewayConfigSync, GatewayConfigCompiler, GatewayConfigSync, GatewayConfigWorker,
    SyncOutcome,
};
use serde_json::{Value, json};
use sqlx::postgres::PgListener;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const TOKEN: &str = "PhaseOneSyntheticProcessorToken1234567890";

fn secret() -> SecretKey {
    SecretKey::from_bytes([19; 32])
}
fn compiler(listener: SocketAddr, processor: SocketAddr) -> GatewayConfigCompiler {
    let internal = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    GatewayConfigCompiler::try_new(listener, processor, TOKEN, secret())
        .unwrap()
        .with_internal_listener(internal)
        .unwrap()
}
fn default_compiler() -> GatewayConfigCompiler {
    compiler(
        "127.0.0.1:18080".parse().unwrap(),
        "127.0.0.1:18095".parse().unwrap(),
    )
}
fn route(name: &str, channel: Uuid, protocol: &str) -> GatewayRoute {
    GatewayRoute {
        public_model: name.into(),
        upstream_model: format!("supplier-{name}"),
        channel_id: channel,
        credential_id: Uuid::new_v5(&channel, b"fixture-credential"),
        protocol: protocol.into(),
        base_url: "https://provider.example/v1".into(),
        api_key_sealed: secret().seal("synthetic-upstream-secret").unwrap(),
        settings: json!({}),
        weight: 100,
    }
}
fn snapshot() -> GatewayConfigSnapshot {
    GatewayConfigSnapshot {
        business_id: Uuid::from_u128(1),
        routes: vec![
            route("shared", Uuid::from_u128(2), "openai"),
            route("shared", Uuid::from_u128(3), "anthropic"),
            route("backup", Uuid::from_u128(4), "gemini"),
        ],
        fallbacks: vec![],
        policy: GatewayConfigPolicy::default(),
    }
}
fn compiled(snapshot: &GatewayConfigSnapshot) -> Value {
    serde_json::from_slice(default_compiler().compile(snapshot).unwrap().as_bytes()).unwrap()
}
fn virtual_model<'a>(config: &'a Value, name: &str) -> &'a Value {
    config["llm"]["virtualModels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == name)
        .unwrap()
}

#[test]
fn compiler_preserves_protocol_identity_weights_and_financial_hook_constraints() {
    let mut input = snapshot();
    input.routes[0].weight = 800;
    input.routes[1].weight = 200;
    input.policy.requests_per_minute = Some(60);
    input.policy.tokens_per_minute = Some(12000);
    let value = compiled(&input);
    let models = value["llm"]["models"].as_array().unwrap();
    assert_eq!(models.len(), 3);
    for model in models {
        assert_eq!(model["visibility"], "internal");
        assert!(
            Uuid::parse_str(
                model["responseHeaders"]["set"]["x-oxsum-backend"]
                    .as_str()
                    .unwrap()
            )
            .is_ok()
        );
        assert_eq!(model["health"]["eviction"]["consecutiveFailures"], 3);
        assert!(model.get("defaults").is_none());
        assert!(model.get("overrides").is_none());
        assert!(model["params"].get("pathOverride").is_none());
        assert_eq!(model["params"]["baseUrl"], "https://provider.example/v1");
    }
    let scoped = virtual_model(&value, "shared")["routing"]["conditional"]["targets"]
        .as_array()
        .unwrap();
    assert_eq!(scoped.len(), 2);
    for target in scoped {
        let condition = target["when"].as_str().unwrap();
        assert!(condition.contains("x-oxsum-admitted-routes"));
        assert!(condition.contains("x-oxsum-route-seed"));
        assert!(condition.contains("? 800 : 0"));
        assert!(condition.contains("? 200 : 0"));
    }
    assert_eq!(
        value["routes"][0]["policies"]["extProc"]["failureMode"],
        "failClosed"
    );
    assert_eq!(
        value["llm"]["policies"]["retry"]["precondition"],
        "request.method == 'GET' || request.method == 'HEAD'"
    );
    assert_eq!(
        value["llm"]["policies"]["retry"]["codes"],
        json!([429, 502, 503, 504])
    );
    assert_eq!(
        value["llm"]["policies"]["localRateLimit"][1]["type"],
        "tokens"
    );
    assert_eq!(
        value["llm"]["policies"]["localRateLimit"][1]["maxTokens"],
        12000
    );
    input.fallbacks.push(GatewayFallback {
        model: "shared".into(),
        fallback_model: "backup".into(),
    });
    let value = compiled(&input);
    let all_admitted =
        &virtual_model(&value, "shared")["routing"]["conditional"]["targets"][0]["model"];
    let targets =
        &virtual_model(&value, all_admitted.as_str().unwrap())["routing"]["failover"]["targets"];
    assert_eq!(targets[0]["priority"], 0);
    assert_eq!(targets[1]["priority"], 0);
    assert_eq!(targets[2]["priority"], 1);
}

#[test]
fn invalid_inputs_cannot_compile_or_leak_credentials() {
    let mut input = snapshot();
    input.fallbacks = vec![
        GatewayFallback {
            model: "shared".into(),
            fallback_model: "backup".into(),
        },
        GatewayFallback {
            model: "backup".into(),
            fallback_model: "shared".into(),
        },
    ];
    assert!(default_compiler().compile(&input).is_err());
    input.fallbacks.clear();
    input.routes[0].api_key_sealed = "private-invalid-credential".into();
    let error = default_compiler()
        .compile(&input)
        .err()
        .unwrap()
        .to_string();
    assert!(!error.contains("private-invalid"));
    input = snapshot();
    input.routes[0].base_url = "https://127.0.0.1/v1".into();
    assert!(default_compiler().compile(&input).is_err());
    input = snapshot();
    input.policy.tokens_per_minute = Some(0);
    assert!(default_compiler().compile(&input).is_err());
    assert!(
        GatewayConfigCompiler::try_new(
            "127.0.0.1:18080".parse().unwrap(),
            "0.0.0.0:18095".parse().unwrap(),
            TOKEN,
            secret()
        )
        .is_err()
    );
}

struct PrivateDirectory(PathBuf);
impl PrivateDirectory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("oxsum-config-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self(path)
    }
    fn config(&self) -> PathBuf {
        self.0.join("config.json")
    }
}
impl Drop for PrivateDirectory {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("retained synthetic gateway fixture: {}", self.0.display());
            return;
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn binary() -> PathBuf {
    std::env::var_os("OXSUM_AGENTGATEWAY_BIN")
        .expect("run scripts/agentgateway.py test-config with DATABASE_URL set")
        .into()
}
async fn database() -> Db {
    let url = oxsum_testkit::suite_db_url("gateway_config")
        .expect("DATABASE_URL required for gateway config tests");
    let db = Db::connect(&url, 12).await.unwrap();
    db.migrate().await.unwrap();
    db
}
fn price() -> Price {
    serde_json::from_value(
        json!({"inputPricePerMillion":1,"outputPricePerMillion":1,"maxOutputTokens":32}),
    )
    .unwrap()
}

async fn channel(db: &Db, name: &str, url: &str, key: &str) {
    db.set_channel_pool_policy(
        name,
        url,
        Some(&[key.into()]),
        "openai",
        &secret(),
        Some(&ProviderDestinationPolicy {
            network: ProviderNetwork::Internal,
            allowed_ips: vec!["127.0.0.1".parse().unwrap()],
        }),
    )
    .await
    .unwrap();
    db.append_price(name, "supplier-model", price(), 100)
        .await
        .unwrap();
    db.create_alias(name, "public-model", "supplier-model")
        .await
        .unwrap();
}
async fn until_config(path: &Path, predicate: impl Fn(&Value) -> bool) -> Value {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Ok(bytes) = fs::read(path) {
                let value: Value = serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                    panic!(
                        "atomic JSON publication: {error}; bytes={}, prefix={:?}",
                        bytes.len(),
                        String::from_utf8_lossy(&bytes[..bytes.len().min(40)])
                    )
                });
                if predicate(&value) {
                    return value;
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("configuration reconciled")
}

#[tokio::test]
async fn notifications_are_commit_only_and_rollback_keeps_snapshot() {
    let db = database().await;
    let mut listener = PgListener::connect_with(db.pool()).await.unwrap();
    listener.listen("oxsum_gateway_config").await.unwrap();
    let mut tx = db.pool().begin().await.unwrap();
    sqlx::query("INSERT INTO oxsum.gateway_config_policy(requests_per_minute) VALUES(10)")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), listener.recv())
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    assert_eq!(
        db.gateway_config_snapshot()
            .await
            .unwrap()
            .policy
            .requests_per_minute,
        None
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), listener.recv())
            .await
            .is_err()
    );
    db.set_gateway_config_policy(&GatewayConfigPolicy {
        requests_per_minute: Some(42),
        ..GatewayConfigPolicy::default()
    })
    .await
    .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), listener.recv())
            .await
            .unwrap()
            .unwrap()
            .payload(),
        "changed"
    );
    assert_eq!(
        db.gateway_config_snapshot()
            .await
            .unwrap()
            .policy
            .requests_per_minute,
        Some(42)
    );
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn db_mutations_reconcile_valid_configs_and_repair_missed_notifications() {
    let db = database().await;
    channel(
        &db,
        "primary",
        "http://127.0.0.1:18081/v1",
        "synthetic-first-key",
    )
    .await;
    let directory = PrivateDirectory::new();
    let sync = FileGatewayConfigSync::try_new(&binary(), &directory.config())
        .await
        .unwrap();
    let worker = GatewayConfigWorker::try_new(db.clone(), default_compiler(), sync)
        .await
        .unwrap();
    let shutdown = CancellationToken::new();
    let task = tokio::spawn(worker.run(shutdown.clone()));
    let config = until_config(&directory.config(), |v| {
        v["llm"]["models"].as_array().unwrap().len() == 2
    })
    .await;
    assert_eq!(
        virtual_model(&config, "public-model")["routing"]["weighted"]["targets"][0]["weight"],
        100
    );
    channel(
        &db,
        "secondary",
        "http://127.0.0.1:18082/v1",
        "synthetic-second-key",
    )
    .await;
    until_config(&directory.config(), |v| {
        v["llm"]["models"].as_array().unwrap().len() == 4
    })
    .await;
    db.append_price("primary", "supplier-model", price(), 777)
        .await
        .unwrap();
    until_config(&directory.config(), |v| {
        virtual_model(v, "public-model")["routing"]["conditional"]["targets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["when"].as_str().unwrap().contains("? 777 : 0"))
    })
    .await;
    db.set_channel_pool_policy(
        "primary",
        "http://127.0.0.1:18081/v1",
        Some(&["synthetic-rotated-key".into()]),
        "openai",
        &secret(),
        Some(&ProviderDestinationPolicy {
            network: ProviderNetwork::Internal,
            allowed_ips: vec!["127.0.0.1".parse().unwrap()],
        }),
    )
    .await
    .unwrap();
    until_config(&directory.config(), |v| {
        v["llm"]["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["auth"]["key"] == "synthetic-rotated-key")
    })
    .await;
    db.create_alias("primary", "new-alias", "supplier-model")
        .await
        .unwrap();
    until_config(&directory.config(), |v| {
        v["llm"]["virtualModels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["name"] == "new-alias")
    })
    .await;
    db.set_fallbacks("new-alias", &["public-model".into()])
        .await
        .unwrap();
    until_config(&directory.config(), |v| {
        virtual_model(v, "new-alias")["routing"]
            .get("conditional")
            .is_some()
    })
    .await;
    db.set_gateway_config_policy(&GatewayConfigPolicy {
        requests_per_minute: Some(99),
        tokens_per_minute: Some(9000),
        consecutive_failures: 2,
        eviction_seconds: 15,
    })
    .await
    .unwrap();
    until_config(&directory.config(), |v| {
        v["llm"]["policies"]["localRateLimit"][0]["maxTokens"] == 99
    })
    .await;
    // No new notification occurs when time passes: the repair timer must restore the key.
    sqlx::query("UPDATE oxsum.channel_credentials SET cooldown_until=now()+interval '4 seconds'")
        .execute(db.pool())
        .await
        .unwrap();
    until_config(&directory.config(), |v| {
        v["llm"]["models"].as_array().unwrap().is_empty()
    })
    .await;
    until_config(&directory.config(), |v| {
        v["llm"]["models"].as_array().unwrap().len() == 5
    })
    .await;
    // Invalid snapshots retain the last valid bytes and heal when the source is corrected.
    let good = fs::read(directory.config()).unwrap();
    sqlx::query("UPDATE oxsum.channel_credentials SET api_key_sealed='invalid'")
        .execute(db.pool())
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(good, fs::read(directory.config()).unwrap());
    sqlx::query("UPDATE oxsum.channel_credentials SET api_key_sealed=$1")
        .bind(secret().seal("synthetic-healed-key").unwrap())
        .execute(db.pool())
        .await
        .unwrap();
    until_config(&directory.config(), |v| {
        v["llm"]["models"][0]["auth"]["key"] == "synthetic-healed-key"
    })
    .await;
    sqlx::query("UPDATE oxsum.channel_credentials SET status='disabled'")
        .execute(db.pool())
        .await
        .unwrap();
    until_config(&directory.config(), |v| {
        v["llm"]["models"].as_array().unwrap().is_empty()
    })
    .await;
    shutdown.cancel();
    task.await.unwrap();
    assert!(fs::read_dir(&directory.0).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".candidate-")
    }));
}

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn validated_publication_is_private_idempotent_and_exclusive() {
    let directory = PrivateDirectory::new();
    let sync = FileGatewayConfigSync::try_new(&binary(), &directory.config())
        .await
        .unwrap();
    assert!(
        FileGatewayConfigSync::try_new(&binary(), &directory.config())
            .await
            .is_err()
    );
    let config = default_compiler().compile(&snapshot()).unwrap();
    assert_eq!(sync.sync(&config).await.unwrap(), SyncOutcome::Published);
    let modified = fs::metadata(directory.config())
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(sync.sync(&config).await.unwrap(), SyncOutcome::Unchanged);
    assert_eq!(
        fs::metadata(directory.config())
            .unwrap()
            .modified()
            .unwrap(),
        modified
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(directory.config())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    if let Some(path) = std::env::var_os("OXSUM_GATEWAY_CONFIG_SAMPLE") {
        let mut sample = snapshot();
        sample.fallbacks.push(GatewayFallback {
            model: "shared".into(),
            fallback_model: "backup".into(),
        });
        sample.policy.requests_per_minute = Some(60);
        sample.policy.tokens_per_minute = Some(12000);
        let config = default_compiler().compile(&sample).unwrap();
        sync.sync(&config).await.unwrap();
        fs::write(path, config.as_bytes()).unwrap();
    }
}
