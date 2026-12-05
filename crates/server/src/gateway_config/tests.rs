//! Negative publication tests exercise the actual pinned validator.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::PathBuf;

use uuid::Uuid;

use super::{CompiledGatewayConfig, FileGatewayConfigSync, GatewayConfigSync};

#[tokio::test]
#[ignore = "requires pinned Agentgateway; scripts/agentgateway.py test-config"]
async fn validator_rejection_preserves_live_bytes_and_removes_secret_candidate() {
    let directory = std::env::temp_dir().join(format!("oxsum-config-negative-{}", Uuid::new_v4()));
    fs::create_dir(&directory).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let binary =
        PathBuf::from(std::env::var_os("OXSUM_AGENTGATEWAY_BIN").expect("pinned binary required"));
    let path = directory.join("config.json");
    let sync = FileGatewayConfigSync::try_new(&binary, &path)
        .await
        .unwrap();
    let valid = CompiledGatewayConfig(br#"{"config":{"adminAddr":"off"},"gateways":{"default":{"port":18080,"bindAddress":"127.0.0.1"}}}"#.to_vec());
    sync.sync(&valid).await.unwrap();
    let before = fs::read(&path).unwrap();
    let invalid = CompiledGatewayConfig(
        br#"{"unknownField":"synthetic-secret-must-not-be-logged"}"#.to_vec(),
    );
    let error = sync.sync(&invalid).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "gateway rejected candidate configuration"
    );
    assert_eq!(before, fs::read(&path).unwrap());
    assert_eq!(
        fs::read_dir(&directory).unwrap().count(),
        2,
        "only the live config and lock remain"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        fs::remove_file(&path).unwrap();
        let unrelated = directory.join("unrelated");
        fs::write(&unrelated, b"untouched").unwrap();
        symlink(&unrelated, &path).unwrap();
        assert!(sync.sync(&valid).await.is_err());
        assert_eq!(fs::read(&unrelated).unwrap(), b"untouched");
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"private contents").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(sync.sync(&valid).await.is_err());
    }
    drop(sync);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn compiles_bedrock_vertex_and_azure_models_with_cloud_params() {
    use oxsum_core::SecretKey;
    use oxsum_core::gateway_config::{GatewayConfigPolicy, GatewayConfigSnapshot, GatewayRoute};
    use serde_json::json;

    let secret = SecretKey::from_bytes([7; 32]);
    let sealed = secret.seal("synthetic-cloud-key").unwrap();
    let compiler = super::GatewayConfigCompiler::try_new(
        "127.0.0.1:18080".parse().unwrap(),
        "127.0.0.1:18095".parse().unwrap(),
        "SyntheticProcessorToken12345678901234",
        secret,
    )
    .unwrap();
    let snapshot = GatewayConfigSnapshot {
        business_id: Uuid::new_v4(),
        routes: vec![
            GatewayRoute {
                public_model: "claude-bedrock".into(),
                upstream_model: "anthropic.claude-3-5-sonnet-20241022-v2:0".into(),
                channel_id: Uuid::new_v4(),
                credential_id: Uuid::new_v4(),
                protocol: "bedrock".into(),
                base_url: "https://bedrock-runtime.us-east-1.amazonaws.com".into(),
                api_key_sealed: sealed.clone(),
                settings: json!({"cloudProvider":{"awsRegion":"us-east-1","bedrockEndpointPreference":"runtimePreferred"}}),
                weight: 100,
            },
            GatewayRoute {
                public_model: "gemini-vertex".into(),
                upstream_model: "gemini-2.5-pro".into(),
                channel_id: Uuid::new_v4(),
                credential_id: Uuid::new_v4(),
                protocol: "vertex".into(),
                base_url: "https://us-central1-aiplatform.googleapis.com".into(),
                api_key_sealed: sealed.clone(),
                settings: json!({"cloudProvider":{"vertexRegion":"us-central1","vertexProject":"proj-1"}}),
                weight: 100,
            },
            GatewayRoute {
                public_model: "gpt-azure".into(),
                upstream_model: "gpt-4o".into(),
                channel_id: Uuid::new_v4(),
                credential_id: Uuid::new_v4(),
                protocol: "azure".into(),
                base_url: "https://my-res.openai.azure.com".into(),
                api_key_sealed: sealed,
                settings: json!({"cloudProvider":{"azureResourceName":"my-res","azureResourceType":"openAI","azureApiVersion":"2024-10-21"}}),
                weight: 100,
            },
        ],
        fallbacks: Vec::new(),
        policy: GatewayConfigPolicy::default(),
    };
    let compiled = compiler.compile(&snapshot).unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(compiled.as_bytes()).unwrap();
    let models = parsed["llm"]["models"].as_array().unwrap();
    assert_eq!(models.len(), 3);
    assert!(models.iter().any(|m| {
        m["provider"] == "bedrock"
            && m["params"]["awsRegion"] == "us-east-1"
            && m["params"]["bedrockEndpointPreference"] == "runtimePreferred"
    }));
    assert!(models.iter().any(|m| {
        m["provider"] == "vertex"
            && m["params"]["vertexRegion"] == "us-central1"
            && m["params"]["vertexProject"] == "proj-1"
    }));
    assert!(models.iter().any(|m| {
        m["provider"] == "azure"
            && m["params"]["azureResourceName"] == "my-res"
            && m["params"]["azureResourceType"] == "openAI"
            && m["params"]["azureApiVersion"] == "2024-10-21"
    }));
    if let Some(binary) = std::env::var_os("OXSUM_AGENTGATEWAY_BIN") {
        let dir = std::env::temp_dir().join(format!("oxsum-cloud-validate-{}", Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("cloud.json");
        fs::write(&file, compiled.as_bytes()).unwrap();
        let status = std::process::Command::new(binary)
            .arg("--validate-only")
            .arg("-f")
            .arg(&file)
            .status()
            .unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(status.success(), "pinned Agentgateway rejected cloud JSON");
    }
}
