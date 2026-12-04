//! Opt-in deployment settings, separate from the legacy financial processor.

use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;

use oxsum_core::SecretKey;

use super::GatewayConfigCompiler;

/// Private runtime configuration. Neither upstream nor processor secrets are printable.
pub struct GatewayConfigSettings {
    /// Live JSON path inside a private directory shared with Agentgateway.
    pub path: PathBuf,
    /// Installed and checksum-verified Agentgateway v1.8.0 executable.
    pub binary: PathBuf,
    listener: SocketAddr,
    processor: SocketAddr,
    internal: Option<SocketAddr>,
    token: String,
    stats: Option<SocketAddr>,
}

impl GatewayConfigSettings {
    /// Read the opt-in settings as a complete group, rejecting partial configuration.
    pub fn from_env() -> io::Result<Option<Self>> {
        let names = [
            "OXSUM_GATEWAY_CONFIG_FILE",
            "OXSUM_GATEWAY_CONFIG_BIN",
            "OXSUM_GATEWAY_CONFIG_LISTENER",
            "OXSUM_GATEWAY_CONFIG_PROCESSOR_ADDR",
            "OXSUM_GATEWAY_CONFIG_PROCESSOR_TOKEN",
            "OXSUM_GATEWAY_CONFIG_INTERNAL_ADDR",
            "OXSUM_GATEWAY_STATS_ADDR",
        ];
        if names.iter().all(|name| std::env::var_os(name).is_none()) {
            return Ok(None);
        }
        let get =
            |name| std::env::var(name).map_err(|_| io::Error::other(format!("missing {name}")));
        let address = |name| -> io::Result<SocketAddr> {
            get(name)?
                .parse()
                .map_err(|_| io::Error::other(format!("invalid {name}")))
        };
        if std::env::var_os("OXSUM_PROCESSOR_ADDR").is_some() {
            return Err(io::Error::other(
                "the retired OXSUM_PROCESSOR_ADDR cannot be set; configure OXSUM_GATEWAY_CONFIG_PROCESSOR_ADDR instead",
            ));
        }
        let settings = Self {
            path: get(names[0])?.into(),
            binary: get(names[1])?.into(),
            listener: address(names[2])?,
            processor: address(names[3])?,
            internal: std::env::var_os(names[5])
                .map(|_| address(names[5]))
                .transpose()?,
            token: get(names[4])?,
            stats: std::env::var_os(names[6])
                .map(|_| address(names[6]))
                .transpose()?,
        };
        if !settings.path.is_absolute() || !settings.binary.is_absolute() {
            return Err(io::Error::other(
                "gateway configuration paths must be absolute",
            ));
        }
        settings.compiler(SecretKey::from_bytes([0; 32]))?;
        Ok(Some(settings))
    }

    /// Build the compiler with the deployment's credential sealing key.
    pub fn compiler(&self, secret: SecretKey) -> io::Result<GatewayConfigCompiler> {
        let compiler =
            GatewayConfigCompiler::try_new(self.listener, self.processor, &self.token, secret)?;
        let compiler = match self.internal {
            Some(address) => compiler.with_internal_listener(address)?,
            None => compiler,
        };
        match self.stats {
            Some(address) => compiler.with_stats_listener(address),
            None => Ok(compiler),
        }
    }
}
