//! Admission-only media classification. No fetching or protocol translation occurs here.

use oxsum_core::{MediaPricing, Price};
use serde_json::{Value, json};

use super::request::Surface;
use crate::gateway::error::GatewayError;

/// Requested modality dimensions; the price book, never the caller, supplies their bound.
#[derive(Debug, Clone, Default)]
pub(crate) struct Media {
    image: bool,
    audio: bool,
    document: bool,
    image_output: bool,
    audio_output: bool,
    parts: usize,
}
fn invalid(message: &str) -> GatewayError {
    GatewayError::Invalid {
        message: message.into(),
        param: None,
    }
}
impl Media {
    pub fn present(&self) -> bool {
        self.image || self.audio || self.document || self.image_output || self.audio_output
    }
    /// Reserve the full provider context for media; all totals use published token rates.
    pub fn input_bound(&self, price: &Price, text_bound: i64) -> Result<i64, GatewayError> {
        if !self.present() {
            return Ok(text_bound);
        }
        let Some(MediaPricing {
            input_context_tokens,
            image_input,
            audio_input,
            document_input,
            image_output,
            audio_output,
        }) = &price.media
        else {
            return Err(invalid(
                "This model has no published media pricing and context bound",
            ));
        };
        if self.image && !image_input
            || self.audio && !audio_input
            || self.document && !document_input
            || self.image_output && !image_output
            || self.audio_output && !audio_output
        {
            return Err(invalid("A requested media modality is unpriced"));
        }
        if text_bound > *input_context_tokens {
            return Err(invalid(
                "The request exceeds the priced media context bound",
            ));
        }
        Ok(*input_context_tokens)
    }
}

/// Produce a text-only validation view while retaining the original bytes for Agentgateway.
pub(crate) fn inspect(body: &Value, surface: Surface) -> Result<(Value, Media), GatewayError> {
    let mut view = body.clone();
    let mut media = Media::default();
    let keys: &[&str] = match surface {
        Surface::OpenAi | Surface::Anthropic => &["messages", "system"],
        Surface::Responses => &["input"],
        Surface::Gemini { .. } => &["contents", "systemInstruction"],
        Surface::Images => {
            media.image_output = true;
            &["prompt"]
        }
        Surface::Audio => {
            media.audio = true;
            &[]
        }
        Surface::AudioSpeech => {
            media.audio_output = true;
            &[]
        }
        _ => &[],
    };
    for key in keys {
        if let Some(value) = view.get_mut(*key) {
            inspect_content(value, &mut media, surface)?;
        }
    }
    if let Some(modalities) = body.get("modalities").and_then(Value::as_array) {
        for modality in modalities {
            match modality.as_str() {
                Some("text") => {}
                Some("audio") => media.audio_output = true,
                Some("image") => media.image_output = true,
                _ => return Err(invalid("Unknown output modality")),
            }
        }
    }
    Ok((view, media))
}
fn inspect_content(
    value: &mut Value,
    media: &mut Media,
    surface: Surface,
) -> Result<(), GatewayError> {
    match value {
        Value::Array(values) => {
            for value in values {
                inspect_content(value, media, surface)?;
            }
        }
        Value::Object(object) => {
            let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
            let media_kind = match kind {
                "image" | "image_url" | "input_image" => Some("image"),
                "input_audio" | "audio" => Some("audio"),
                "input_file" | "file" | "document" => Some("document"),
                "video" | "input_video" => return Err(invalid("Video has no published pricing")),
                _ => None,
            };
            let inline = object.get("inlineData").or_else(|| object.get("fileData"));
            let media_kind = if let Some(inline) = inline {
                let mime = inline
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("Media requires a MIME type"))?;
                Some(if mime.starts_with("image/") {
                    "image"
                } else if mime.starts_with("audio/") {
                    "audio"
                } else if mime == "application/pdf" || mime.starts_with("text/") {
                    "document"
                } else {
                    return Err(invalid("Unsupported media MIME type"));
                })
            } else {
                media_kind
            };
            if let Some(kind) = media_kind {
                match kind {
                    "image" => media.image = true,
                    "audio" => media.audio = true,
                    _ => media.document = true,
                }
                media.parts += 1;
                if media.parts > 64 {
                    return Err(invalid("At most 64 media blocks are admitted"));
                }
                *value = match surface {
                    Surface::Gemini { .. } => json!({"text":""}),
                    Surface::Responses => json!({"type":"input_text","text":""}),
                    _ => json!({"type":"text","text":""}),
                };
            } else {
                for key in ["content", "parts"] {
                    if let Some(child) = object.get_mut(key) {
                        inspect_content(child, media, surface)?;
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}
