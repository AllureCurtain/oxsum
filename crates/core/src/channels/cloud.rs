//! Non-secret cloud routing configuration for Bedrock, Vertex AI, and Azure OpenAI channels.

use crate::adapters::{AZURE, BEDROCK, VERTEX};
use crate::error::WalletError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The channel `settings` key under which cloud routing parameters are stored.
pub const CLOUD_PROVIDER_KEY: &str = "cloudProvider";

/// Agentgateway Azure OpenAI resource variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AzureResourceType {
    /// Standard Azure OpenAI (`*.openai.azure.com`).
    #[serde(rename = "openAI")]
    OpenAi,
    /// Azure AI Services multi-service endpoint.
    AiServices,
    /// Azure AI Foundry project endpoint.
    Foundry,
}

impl AzureResourceType {
    /// Exact serialized name expected by Agentgateway `azureResourceType`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "openAI",
            Self::AiServices => "aiServices",
            Self::Foundry => "foundry",
        }
    }
}

/// Agentgateway Bedrock endpoint preference variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BedrockEndpointPreference {
    /// Prefer Bedrock Runtime endpoints.
    RuntimePreferred,
    /// Prefer Mantle endpoints when supported.
    MantlePreferred,
    /// Require Mantle endpoints.
    MantleOnly,
    /// Require Bedrock Runtime endpoints.
    RuntimeOnly,
}

impl BedrockEndpointPreference {
    /// Exact serialized name expected by Agentgateway `bedrockEndpointPreference`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RuntimePreferred => "runtimePreferred",
            Self::MantlePreferred => "mantlePreferred",
            Self::MantleOnly => "mantleOnly",
            Self::RuntimeOnly => "runtimeOnly",
        }
    }
}

/// Non-secret region and resource routing parameters for enterprise cloud channels.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudProviderConfig {
    /// AWS region for `bedrock` channels (for example `us-east-1`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aws_region: Option<String>,
    /// Optional Bedrock endpoint selection preference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bedrock_endpoint_preference: Option<BedrockEndpointPreference>,
    /// GCP region for `vertex` channels (for example `us-central1`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vertex_region: Option<String>,
    /// GCP project ID for `vertex` channels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vertex_project: Option<String>,
    /// Azure resource name for `azure` channels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub azure_resource_name: Option<String>,
    /// Azure resource type (`openAI`, `aiServices`, or `foundry`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub azure_resource_type: Option<AzureResourceType>,
    /// Optional Azure API version string.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub azure_api_version: Option<String>,
    /// Optional Azure Foundry project name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub azure_project_name: Option<String>,
}

fn require_ident<'a>(
    value: Option<&'a str>,
    field: &str,
    max: usize,
) -> Result<&'a str, WalletError> {
    let trimmed = value.map(str::trim).unwrap_or_default();
    if trimmed.is_empty()
        || trimmed.len() > max
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(WalletError::InvalidInput(format!(
            "invalid cloudProvider.{field}"
        )));
    }
    Ok(trimmed)
}

fn check_optional_ident(value: Option<&str>, field: &str, max: usize) -> Result<(), WalletError> {
    if let Some(raw) = value {
        require_ident(Some(raw), field, max)?;
    }
    Ok(())
}

impl CloudProviderConfig {
    /// Returns `true` if no fields are populated.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.aws_region.is_none()
            && self.bedrock_endpoint_preference.is_none()
            && self.vertex_region.is_none()
            && self.vertex_project.is_none()
            && self.azure_resource_name.is_none()
            && self.azure_resource_type.is_none()
            && self.azure_api_version.is_none()
            && self.azure_project_name.is_none()
    }

    /// Reads and validates a stored `cloudProvider` configuration from channel `settings`.
    ///
    /// # Errors
    ///
    /// Returns [`WalletError::InvalidInput`] if stored settings are malformed or incompatible with `protocol`.
    pub fn from_settings(settings: &Value, protocol: &str) -> Result<Option<Self>, WalletError> {
        let parsed = match settings.get(CLOUD_PROVIDER_KEY) {
            None | Some(Value::Null) => None,
            Some(value) => {
                Some(serde_json::from_value::<Self>(value.clone()).map_err(|_| {
                    WalletError::InvalidInput("invalid cloudProvider settings".into())
                })?)
            }
        };
        Self::validate_optional(parsed.as_ref(), protocol)?;
        Ok(parsed)
    }

    /// Validates an optional configuration against a channel protocol.
    ///
    /// # Errors
    ///
    /// Refuses missing required fields for `bedrock`/`vertex`/`azure`, cross-provider fields, or
    /// cloud parameters supplied for direct `openai`/`anthropic`/`gemini`/`tasks` protocols.
    pub fn validate_optional(config: Option<&Self>, protocol: &str) -> Result<(), WalletError> {
        match protocol {
            BEDROCK => {
                let cfg = config.ok_or_else(|| {
                    WalletError::InvalidInput(
                        "bedrock protocol requires cloudProvider.awsRegion".into(),
                    )
                })?;
                cfg.validate_for(protocol)
            }
            VERTEX => {
                let cfg = config.ok_or_else(|| {
                    WalletError::InvalidInput(
                        "vertex protocol requires cloudProvider.vertexRegion and vertexProject"
                            .into(),
                    )
                })?;
                cfg.validate_for(protocol)
            }
            AZURE => {
                let cfg = config.ok_or_else(|| {
                    WalletError::InvalidInput(
                        "azure protocol requires cloudProvider.azureResourceName and azureResourceType"
                            .into(),
                    )
                })?;
                cfg.validate_for(protocol)
            }
            _ => {
                if config.is_some_and(|cfg| !cfg.is_empty()) {
                    return Err(WalletError::InvalidInput(
                        "cloudProvider is only valid for bedrock, vertex and azure protocols"
                            .into(),
                    ));
                }
                Ok(())
            }
        }
    }

    /// Validates all required and forbidden fields for `protocol`.
    ///
    /// # Errors
    ///
    /// Returns [`WalletError::InvalidInput`] on missing, malformed, or mismatched fields.
    pub fn validate_for(&self, protocol: &str) -> Result<(), WalletError> {
        let has_aws = self.aws_region.is_some() || self.bedrock_endpoint_preference.is_some();
        let has_vertex = self.vertex_region.is_some() || self.vertex_project.is_some();
        let has_azure = self.azure_resource_name.is_some()
            || self.azure_resource_type.is_some()
            || self.azure_api_version.is_some()
            || self.azure_project_name.is_some();
        match protocol {
            BEDROCK => {
                if has_vertex || has_azure {
                    return Err(WalletError::InvalidInput(
                        "bedrock channel cannot carry vertex or azure fields".into(),
                    ));
                }
                require_ident(self.aws_region.as_deref(), "awsRegion", 64)?;
                Ok(())
            }
            VERTEX => {
                if has_aws || has_azure {
                    return Err(WalletError::InvalidInput(
                        "vertex channel cannot carry bedrock or azure fields".into(),
                    ));
                }
                require_ident(self.vertex_region.as_deref(), "vertexRegion", 64)?;
                require_ident(self.vertex_project.as_deref(), "vertexProject", 128)?;
                Ok(())
            }
            AZURE => {
                if has_aws || has_vertex {
                    return Err(WalletError::InvalidInput(
                        "azure channel cannot carry bedrock or vertex fields".into(),
                    ));
                }
                require_ident(
                    self.azure_resource_name.as_deref(),
                    "azureResourceName",
                    128,
                )?;
                if self.azure_resource_type.is_none() {
                    return Err(WalletError::InvalidInput(
                        "azure channel requires cloudProvider.azureResourceType".into(),
                    ));
                }
                check_optional_ident(self.azure_api_version.as_deref(), "azureApiVersion", 64)?;
                check_optional_ident(self.azure_project_name.as_deref(), "azureProjectName", 128)?;
                Ok(())
            }
            _ => {
                if has_aws || has_vertex || has_azure {
                    return Err(WalletError::InvalidInput(
                        "cloudProvider is only valid for bedrock, vertex and azure protocols"
                            .into(),
                    ));
                }
                Ok(())
            }
        }
    }
}
