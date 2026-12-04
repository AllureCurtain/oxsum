//! Consistent deployment configuration snapshots for the external AI data plane.

mod governance;
mod snapshot;
mod types;

pub use governance::{GatewayAlert, GatewayProbe};
pub use types::{GatewayConfigPolicy, GatewayConfigSnapshot, GatewayFallback, GatewayRoute};
