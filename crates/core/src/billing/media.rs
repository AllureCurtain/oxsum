//! Explicit aggregate-token media pricing and conservative model context bounds.

use serde::{Deserialize, Serialize};

/// Published media terms: enabled modality counts are included in total token rates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MediaPricing {
    /// The supplier model's hard context ceiling, reserved in full for media input.
    pub input_context_tokens: i64,
    /// Image input is priced as part of total input tokens.
    #[serde(default)]
    pub image_input: bool,
    /// Audio input is priced as part of total input tokens.
    #[serde(default)]
    pub audio_input: bool,
    /// Documents are priced as part of total input tokens.
    #[serde(default)]
    pub document_input: bool,
    /// Generated images are priced as part of total output tokens.
    #[serde(default)]
    pub image_output: bool,
    /// Generated audio is priced as part of total output tokens.
    #[serde(default)]
    pub audio_output: bool,
}
impl MediaPricing {
    pub(super) fn validate(&self) -> Result<(), String> {
        if !(1..=1_000_000_000).contains(&self.input_context_tokens) {
            return Err(
                "media inputContextTokens must be a positive bounded model context ceiling".into(),
            );
        }
        if !(self.image_input
            || self.audio_input
            || self.document_input
            || self.image_output
            || self.audio_output)
        {
            return Err("media pricing must enable at least one modality".into());
        }
        Ok(())
    }
    pub(super) fn prices(&self, dimension: &str) -> bool {
        match dimension {
            "imageInputTokens" => self.image_input,
            "audioInputTokens" => self.audio_input,
            "imageOutputTokens" => self.image_output,
            "audioOutputTokens" => self.audio_output,
            _ => false,
        }
    }
}
