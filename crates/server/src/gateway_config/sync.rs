//! Private candidates validated before an atomic replacement of the live file.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::CompiledGatewayConfig;

/// Whether the validated live configuration needed replacement.
#[derive(Debug, PartialEq, Eq)]
pub enum SyncOutcome {
    /// Contents changed and the candidate replaced the live file.
    Published,
    /// Identical private contents were already installed.
    Unchanged,
}

/// Transport seam for atomic files today and an acknowledged xDS transport later.
pub trait GatewayConfigSync: Send + Sync {
    /// Validate before publishing; validation errors preserve the previously installed bytes.
    fn sync(
        &self,
        config: &CompiledGatewayConfig,
    ) -> impl Future<Output = io::Result<SyncOutcome>> + Send;
}

/// Single-owner publisher. A lifetime file lock excludes concurrent processes.
pub struct FileGatewayConfigSync {
    binary: PathBuf,
    path: PathBuf,
    _lock: File,
    serial: Mutex<()>,
}

impl FileGatewayConfigSync {
    /// Lock a private directory and verify the validator's pinned version and commit.
    /// The directory must already exist, so startup never silently creates public secret storage.
    pub async fn try_new(binary: &Path, path: &Path) -> io::Result<Self> {
        let parent = parent(path)?;
        let metadata = std::fs::symlink_metadata(parent)?;
        if !metadata.is_dir() {
            return Err(io::Error::other(
                "gateway config parent must be a real directory",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(io::Error::other(
                    "gateway config directory must have mode 0700",
                ));
            }
        }
        let lock_path = parent.join(".oxsum-gateway.lock");
        if std::fs::symlink_metadata(&lock_path)
            .is_ok_and(|meta| !meta.is_file() || meta.file_type().is_symlink())
        {
            return Err(io::Error::other(
                "gateway publisher lock must be a regular file",
            ));
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let lock = options.open(lock_path)?;
        lock.try_lock()
            .map_err(|_| io::Error::other("gateway config already has a publisher"))?;
        let mut command = Command::new(binary);
        command
            .arg("--version")
            .env_clear()
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(10), command.output())
            .await
            .map_err(|_| io::Error::other("gateway version check timed out"))??;
        let version: serde_json::Value = serde_json::from_slice(&output.stdout)
            .map_err(|_| io::Error::other("invalid gateway version response"))?;
        if !output.status.success()
            || version["version"] != "1.8.0"
            || version["git_revision"] != "131238ca603537775c76456586825f280f00a32f"
        {
            return Err(io::Error::other(
                "gateway validator is not the pinned v1.8.0 build",
            ));
        }
        Ok(Self {
            binary: binary.to_owned(),
            path: path.to_owned(),
            _lock: lock,
            serial: Mutex::new(()),
        })
    }
}

impl GatewayConfigSync for FileGatewayConfigSync {
    async fn sync(&self, config: &CompiledGatewayConfig) -> io::Result<SyncOutcome> {
        let _guard = self.serial.lock().await;
        if let Ok(meta) = std::fs::symlink_metadata(&self.path) {
            if !meta.is_file() || meta.file_type().is_symlink() {
                return Err(io::Error::other(
                    "gateway live config must be a regular file",
                ));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                if meta.permissions().mode() & 0o077 != 0 {
                    return Err(io::Error::other("gateway live config must have mode 0600"));
                }
            }
            if std::fs::read(&self.path)? == config.as_bytes() {
                return Ok(SyncOutcome::Unchanged);
            }
        }
        let parent = parent(&self.path)?;
        let candidate = Candidate(parent.join(format!(".candidate-{}.json", Uuid::new_v4())));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&candidate.0)?;
        file.write_all(config.as_bytes())?;
        file.sync_all()?;
        drop(file);
        let mut command = Command::new(&self.binary);
        command
            .arg("--validate-only")
            .arg("-f")
            .arg(&candidate.0)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let status = tokio::time::timeout(Duration::from_secs(15), command.status())
            .await
            .map_err(|_| io::Error::other("gateway configuration validation timed out"))??;
        // Parser diagnostics can contain decrypted credentials. Never forward them to logs.
        if !status.success() {
            return Err(io::Error::other("gateway rejected candidate configuration"));
        }
        std::fs::rename(&candidate.0, &self.path)?;
        File::open(parent)?.sync_all()?;
        Ok(SyncOutcome::Published)
    }
}

struct Candidate(PathBuf);
impl Drop for Candidate {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
fn parent(path: &Path) -> io::Result<&Path> {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            io::Error::other("gateway config path requires an explicit parent directory")
        })
}
