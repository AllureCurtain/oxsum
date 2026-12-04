//! Private configuration inputs; credentials are deliberately not printable.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::WalletError;

/// Instance-wide protection limits, independent of customer financial entitlements.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GatewayConfigPolicy {
    /// Consecutive retryable failures before passive eviction, from 1 to 100.
    pub consecutive_failures: u32,
    /// Passive eviction duration in seconds, from 1 to 3600.
    pub eviction_seconds: u32,
    /// Optional requests per minute across this proxy instance.
    pub requests_per_minute: Option<u32>,
    /// Optional LLM tokens per minute across this proxy instance.
    pub tokens_per_minute: Option<u32>,
}

impl Default for GatewayConfigPolicy {
    fn default() -> Self {
        Self {
            consecutive_failures: 3,
            eviction_seconds: 30,
            requests_per_minute: None,
            tokens_per_minute: None,
        }
    }
}

impl GatewayConfigPolicy {
    /// Refuse invalid protection settings before storing or compiling them.
    pub fn validate(&self) -> Result<(), WalletError> {
        if !(1..=100).contains(&self.consecutive_failures)
            || !(1..=3600).contains(&self.eviction_seconds)
            || self.requests_per_minute == Some(0)
            || self.tokens_per_minute == Some(0)
        {
            return Err(WalletError::InvalidInput(
                "invalid gateway protection policy".into(),
            ));
        }
        Ok(())
    }
}

/// One priced route, with its first available credential still sealed at rest.
#[derive(Clone)]
pub struct GatewayRoute {
    /// Public virtual model requested by clients.
    pub public_model: String,
    /// Supplier model sent by Agentgateway after protocol translation.
    pub upstream_model: String,
    /// Stable supplier channel identity used by the financial hook.
    pub channel_id: Uuid,
    /// Credential selected by this compiled route.
    pub credential_id: Uuid,
    /// Supplier protocol registered by the control plane.
    pub protocol: String,
    /// Supplier base URL, including its API version prefix.
    pub base_url: String,
    /// AES-GCM sealed credential; only the compiler opens it.
    pub api_key_sealed: String,
    /// Channel settings, including destination policy.
    pub settings: serde_json::Value,
    /// Current route weight, from 1 to 1000.
    pub weight: u32,
}

/// One ordered fallback edge. Cycles are rejected; temporarily unavailable routes are omitted.
#[derive(Clone, Debug)]
pub struct GatewayFallback {
    /// Requested model owning the fallback list.
    pub model: String,
    /// Alternative public model.
    pub fallback_model: String,
}

/// One repeatable-read snapshot of all inputs for the singleton Business.
#[derive(Clone)]
pub struct GatewayConfigSnapshot {
    /// Business owning every included route and fallback.
    pub business_id: Uuid,
    /// Available priced routes, ordered by public name and channel identity.
    pub routes: Vec<GatewayRoute>,
    /// Ordered model-level fallbacks.
    pub fallbacks: Vec<GatewayFallback>,
    /// Deployment protection policy, or its explicit defaults.
    pub policy: GatewayConfigPolicy,
}
