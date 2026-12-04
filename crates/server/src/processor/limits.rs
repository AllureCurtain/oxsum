//! Execution deadlines shared by the processor and provider-reported HTTP calls.
use std::io;
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::{self, Instant};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub(crate) idle: Duration,
    pub(crate) total: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            idle: Duration::from_secs(120),
            total: Duration::from_secs(1800),
        }
    }
}

impl Limits {
    pub(crate) fn try_new(idle: Duration, total: Duration) -> io::Result<Self> {
        if idle.is_zero() || total < idle || Instant::now().checked_add(total).is_none() {
            return Err(io::Error::other(
                "gateway deadlines require 0 < idle <= total and a representable deadline",
            ));
        }
        Ok(Self { idle, total })
    }

    pub(crate) fn from_env() -> io::Result<Self> {
        let defaults = Self::default();
        let seconds = |name, fallback| match std::env::var(name) {
            Ok(raw) => raw
                .parse::<u64>()
                .map(Duration::from_secs)
                .map_err(|_| io::Error::other(format!("invalid {name}"))),
            Err(std::env::VarError::NotPresent) => Ok(fallback),
            Err(_) => Err(io::Error::other(format!("invalid {name}"))),
        };
        Self::try_new(
            seconds("OXSUM_GATEWAY_IDLE_SECS", defaults.idle)?,
            seconds("OXSUM_GATEWAY_TOTAL_SECS", defaults.total)?,
        )
    }
}

/// Read the last activity only when the current timer expires. Fast streams
/// do not wake a second task or allocate a timer per frame.
#[derive(Clone)]
pub(crate) struct Activity(watch::Sender<Instant>);

impl Activity {
    pub(crate) fn new() -> Self {
        Self(watch::Sender::new(Instant::now()))
    }
    pub(crate) fn touch(&self) {
        self.0.send_modify(|last| *last = Instant::now());
    }
    pub(crate) async fn idle(&self, limit: Duration) {
        loop {
            let deadline = *self.0.borrow() + limit;
            if deadline <= Instant::now() {
                return;
            }
            time::sleep_until(deadline).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_execution_budgets_before_serving() {
        let second = Duration::from_secs(1);
        assert!(Limits::try_new(Duration::ZERO, second).is_err());
        assert!(Limits::try_new(second, Duration::ZERO).is_err());
        assert!(Limits::try_new(second, Duration::MAX).is_err());
        assert!(Limits::try_new(second, second).is_ok());
    }
}
