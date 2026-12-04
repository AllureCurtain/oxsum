//! Consistent deployment configuration snapshots for the external AI data plane.

mod snapshot;
mod types;

pub use types::{GatewayConfigPolicy, GatewayConfigSnapshot, GatewayFallback, GatewayRoute};
