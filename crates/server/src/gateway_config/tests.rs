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
