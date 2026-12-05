//! Private data-plane operations: catalog probes, persisted isolation and sanitized metrics.

mod metrics;
mod probes;
mod settings;

pub(crate) use metrics::{GatewayMetrics, metrics};
pub(crate) use probes::{probe, run};
pub(crate) use settings::Settings;

/// Customer-safe routing terms, independent of supplier identities.
pub(crate) fn disclosure() -> serde_json::Value {
    serde_json::json!({"mode":"passiveEvictionNextRequest","paidPostReplay":false,"crossModelFallback":"wholesaleOnly","mediaInputBound":"publishedContextCeiling"})
}
