//! Agentgateway v1.8.0 configuration compilation, validation and atomic hot sync.

mod compiler;
mod scoped;
mod settings;
mod sync;
mod worker;

pub use compiler::{CompiledGatewayConfig, GatewayConfigCompiler};
pub use settings::GatewayConfigSettings;
pub use sync::{FileGatewayConfigSync, GatewayConfigSync, SyncOutcome};
pub use worker::GatewayConfigWorker;

#[cfg(test)]
mod tests;

pub(crate) use compiler::route_grant;
