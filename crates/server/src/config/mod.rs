//! Deployment configuration.
//!
//! Not secrets and not data: these are the few switches a deployer sets, and they shape how
//! a request is handled. Everything else the server needs is an environment variable read
//! once at startup, in main.rs.

mod evm;
mod policy;
mod providers;
mod rails;
mod settings;
mod solana;
mod types;
mod witness;

#[cfg(test)]
mod tests;
pub use settings::Config;
pub use types::{
    Branding, Gateway, RateLimitBackend, Signup, WitnessKey, WitnessServe, WitnessTrust,
};
