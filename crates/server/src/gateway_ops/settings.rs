//! Validated same-host observation settings.

use std::net::SocketAddr;
use std::time::Duration;

#[derive(Debug, Clone)]
pub(crate) struct Settings {
    pub stats: Option<SocketAddr>,
    pub interval: Duration,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            stats: None,
            interval: Duration::from_secs(60),
        }
    }
}
impl Settings {
    pub fn from_env() -> Result<Self, String> {
        let mut settings = Self::default();
        if let Some(raw) = std::env::var_os("OXSUM_GATEWAY_STATS_ADDR") {
            let addr: SocketAddr = raw
                .to_str()
                .ok_or("invalid gateway stats address")?
                .parse()
                .map_err(|_| "invalid gateway stats address")?;
            if !addr.ip().is_loopback() || addr.port() == 0 {
                return Err("gateway stats must use a private loopback socket".into());
            }
            settings.stats = Some(addr);
        }
        if let Some(raw) = std::env::var_os("OXSUM_GATEWAY_PROBE_SECS") {
            let seconds: u64 = raw
                .to_str()
                .ok_or("invalid gateway probe interval")?
                .parse()
                .map_err(|_| "invalid gateway probe interval")?;
            if !(30..=3600).contains(&seconds) {
                return Err("gateway probe interval must be 30..3600 seconds".into());
            }
            settings.interval = Duration::from_secs(seconds);
        }
        Ok(settings)
    }
}
