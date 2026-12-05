//! Bounded client request parsing for financial admission, without supplier transport.

use std::collections::HashSet;

use axum::body::Bytes;
use axum::http::HeaderMap;
use serde_json::{Value, json};

use crate::gateway::billing::request::{GatewayRequest, Surface};
use crate::gateway::error::GatewayError;

fn invalid(message: &str) -> GatewayError {
    GatewayError::Invalid {
        message: message.into(),
        param: None,
    }
}

pub(super) async fn parse(
    bytes: &[u8],
    headers: &HeaderMap,
    surface: Surface,
    path_model: Option<&str>,
) -> Result<(GatewayRequest, Option<Vec<u8>>), GatewayError> {
    if surface != Surface::Audio {
        let value: Value = serde_json::from_slice(bytes)
            .map_err(|_| invalid("A JSON request body is required"))?;
        return Ok((
            GatewayRequest::parse_media(value, surface, path_model)?,
            None,
        ));
    }
    let content_type = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| invalid("Audio transcription requires multipart/form-data"))?;
    let boundary =
        multer::parse_boundary(content_type).map_err(|_| invalid("Invalid multipart boundary"))?;
    let source = futures_util::stream::once(std::future::ready(Ok::<_, std::io::Error>(
        Bytes::copy_from_slice(bytes),
    )));
    let mut multipart = multer::Multipart::new(source, boundary);
    let mut fields = HashSet::new();
    let mut model = None;
    let mut prompt = String::new();
    let mut file = false;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|_| invalid("Invalid multipart field"))?
    {
        let name = field
            .name()
            .ok_or_else(|| invalid("Unnamed multipart field"))?
            .to_owned();
        if !fields.insert(name.clone()) {
            return Err(invalid("Duplicate multipart field"));
        }
        let bytes = field
            .bytes()
            .await
            .map_err(|_| invalid("Invalid multipart data"))?;
        match name.as_str() {
            "file" => {
                if bytes.is_empty() {
                    return Err(invalid("Audio file is empty"));
                }
                file = true;
            }
            "model" => {
                model = Some(
                    std::str::from_utf8(&bytes)
                        .map_err(|_| invalid("Invalid model name"))?
                        .to_owned(),
                );
            }
            "prompt" => {
                prompt = std::str::from_utf8(&bytes)
                    .map_err(|_| invalid("Invalid prompt"))?
                    .to_owned()
            }
            "response_format" if bytes.as_ref() == b"json" || bytes.as_ref() == b"verbose_json" => {
            }
            "stream" if bytes.as_ref() == b"false" => {}
            "language" | "temperature" | "include[]" | "timestamp_granularities[]" => {}
            _ => {
                return Err(invalid(
                    "Audio requires a non-streaming JSON response with token usage",
                ));
            }
        }
    }
    if !file {
        return Err(invalid("Audio file is required"));
    }
    let model = model.ok_or_else(|| invalid("Audio model is required"))?;
    let mut request = GatewayRequest::parse_media(json!({"model":model}), surface, None)?;
    request.texts.push(prompt);
    Ok((request, Some(bytes.to_vec())))
}
