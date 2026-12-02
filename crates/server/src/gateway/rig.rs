//! Provider wire encoding for the comparison deployment. A Rig wire has no
//! transport. The caller supplies the already validated destination and client.
use axum::http::HeaderMap;

use rig_core::completion::{CompletionRequest, Message};
use rig_core::operation::RerankRequest;
use rig_core::providers::anthropic::wire::AnthropicConfig;
use rig_core::providers::gemini::GeminiConfig;
use rig_core::providers::gemini::completion::GenerateContent;
use rig_core::providers::openai::OpenAIConfig;
use rig_core::providers::openai::responses_api::wire::Responses;
use rig_core::providers::openai::wire::{Embeddings, LLAMACPP, Rerank};
use rig_core::wire::{Body, Encoded, Mode, Wire};
use serde_json::Value;
use std::sync::Arc;

use super::pipeline;
use super::request::Surface;

fn texts(values: &Value) -> Option<Vec<String>> {
    values
        .as_array()?
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect()
}

fn message(role: &str, text: &str) -> Option<Message> {
    Some(match role {
        "system" => Message::system(text),
        "user" => Message::user(text),
        "assistant" | "model" => Message::assistant(text),
        _ => return None,
    })
}

fn completion(surface: Surface, body: &Value) -> Option<CompletionRequest> {
    let input = match surface {
        Surface::Responses => &body["input"],
        Surface::Gemini { .. } => &body["contents"],
        _ => &body["messages"],
    };
    let mut request = if let Some(text) = input.as_str() {
        CompletionRequest::new(text)
    } else {
        let history: Vec<_> = input
            .as_array()?
            .iter()
            .map(|m| {
                let content = m.get("content").or_else(|| m.get("parts"))?;
                let text = match content.as_str() {
                    Some(text) => text,
                    None => {
                        let [part] = content.as_array()?.as_slice() else {
                            return None;
                        };
                        part.get("text")?.as_str()?
                    }
                };
                message(m["role"].as_str().unwrap_or("user"), text).map(Arc::new)
            })
            .collect::<Option<_>>()?;
        let mut req = CompletionRequest::new(history.first()?.as_ref().clone());
        req.chat_history = history;
        req
    };
    request.max_tokens = body["max_tokens"]
        .as_u64()
        .or(body["max_output_tokens"].as_u64())
        .or(body["generationConfig"]["maxOutputTokens"].as_u64());
    request.temperature = body["temperature"].as_f64();
    Some(request)
}

fn encode(surface: Surface, body: &Value, key: &str, headers: &HeaderMap) -> Option<Encoded> {
    let model = body["model"].as_str()?;
    let mode = if body["stream"] == true || matches!(surface, Surface::Gemini { streamed: true }) {
        Mode::Streaming
    } else {
        Mode::Unary
    };
    let openai = || OpenAIConfig::new(key.to_owned());
    match surface {
        Surface::OpenAi => openai()
            .chat(model)
            .encode(completion(surface, body)?, mode),
        Surface::Responses => {
            Responses::new(openai(), model).encode(completion(surface, body)?, mode)
        }
        Surface::Anthropic => AnthropicConfig::new(key.to_owned())
            .with_version(pipeline::anthropic_version(headers))
            .completion(model)
            .encode(completion(surface, body)?, mode),
        Surface::Gemini { .. } => GenerateContent::new(GeminiConfig::new(key.to_owned()), model)
            .encode(completion(surface, body)?, mode),
        Surface::Embeddings => {
            let input = match body["input"].as_str() {
                Some(s) => vec![s.to_owned()],
                None => texts(&body["input"])?,
            };
            Embeddings::new(openai(), model, None).encode(input, mode)
        }
        Surface::Rerank => Rerank::new(OpenAIConfig::with_key(&LLAMACPP, key.to_owned()), model)
            .encode(
                RerankRequest {
                    query: body["query"].as_str()?.into(),
                    documents: texts(&body["documents"])?,
                },
                mode,
            ),
    }
    .ok()
}

/// Preserve the exact admitted provider JSON including extensions. Rig owns
/// the representable fields and authentication. If a typed encoding would
/// change a native field, the native representation of that field wins.
pub(super) fn prepare(
    surface: Surface,
    body: &Value,
    key: &str,
    headers: &HeaderMap,
) -> Option<(HeaderMap, Value)> {
    let encoded = encode(surface, body, key, headers)?;
    let (parts, Body::Bytes(bytes)) = encoded.request.into_parts() else {
        return None;
    };
    let Ok(Value::Object(mut generated)) = serde_json::from_slice(&bytes) else {
        return None;
    };
    let admitted = body.as_object()?;
    generated.retain(|name, _| admitted.contains_key(name));
    for (name, value) in admitted {
        if generated.get(name) != Some(value) {
            generated.insert(name.clone(), value.clone());
        }
    }
    // The channel owns origin and base path. Only copy protocol credentials
    // and the version from the SDK, never its URL or implicit beta flags.
    let credential = match surface {
        Surface::Anthropic => "x-api-key",
        Surface::Gemini { .. } => "x-goog-api-key",
        _ => "authorization",
    };
    let value = parts.headers.get(credential)?;
    let mut fields = HeaderMap::new();
    fields.insert(credential, value.clone());
    if surface == Surface::Anthropic {
        fields.insert(
            "anthropic-version",
            parts.headers.get("anthropic-version")?.clone(),
        );
        if let Some(beta) = headers.get("anthropic-beta") {
            fields.insert("anthropic-beta", beta.clone());
        }
    }
    Some((fields, Value::Object(generated)))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    #[test]
    fn anthropic_response_retains_cache_lifetimes_and_absent_counts_in_raw_evidence() {
        let wire = AnthropicConfig::new("fixture").completion("fixture");
        for counter in [None, Some(0), Some(11)] {
            let mut usage = json!({
                "output_tokens":2,"cache_read_input_tokens":5,
                "cache_creation_input_tokens":6,
                "cache_creation":{"ephemeral_5m_input_tokens":4,"ephemeral_1h_input_tokens":2}
            });
            if let Some(input) = counter {
                usage["input_tokens"] = json!(input);
            }
            let document = json!({"id":"msg_test","type":"message","role":"assistant","model":"fixture",
                "content":[{"type":"text","text":"answer"}],"stop_reason":"end_turn","stop_sequence":null,"usage":usage});
            let response = rig_core::wire::decode_reply(
                &wire,
                &CompletionRequest::new("hi"),
                Mode::Unary,
                [rig_core::wire::WireFrame::Bytes(
                    serde_json::to_vec(&document).unwrap(),
                )],
            );
            // A strict SDK may refuse an incomplete response. oxsum retains
            // that observation and can apply the accepted missing-usage policy.
            if counter.is_some() || response.is_ok() {
                let reply = response.unwrap();
                assert_eq!(reply.raw["usage"], usage);
            }
        }
    }

    #[test]
    fn every_provider_wire_supplies_authentication_and_preserves_the_admitted_document() {
        let mut headers = HeaderMap::new();
        headers.insert("anthropic-version", "2023-06-01".parse().unwrap());
        headers.insert("anthropic-beta", "custom-feature".parse().unwrap());
        for (surface, mut body, credential) in [
            (
                Surface::OpenAi,
                json!({"messages":[{"role":"user","content":"hi"}],"max_tokens":8}),
                "authorization",
            ),
            (
                Surface::Responses,
                json!({"input":"hi","max_output_tokens":8}),
                "authorization",
            ),
            (
                Surface::Anthropic,
                json!({"messages":[{"role":"user","content":"hi"}],"max_tokens":8}),
                "x-api-key",
            ),
            (
                Surface::Gemini { streamed: true },
                json!({"contents":[{"role":"user","parts":[{"text":"hi"}]}],"generationConfig":{"maxOutputTokens":8}}),
                "x-goog-api-key",
            ),
            (
                Surface::Embeddings,
                json!({"input":"hi","dimensions":4}),
                "authorization",
            ),
            (
                Surface::Rerank,
                json!({"query":"who","documents":["here"],"top_n":1}),
                "authorization",
            ),
        ] {
            body["model"] = json!("fixture");
            body["provider_extension"] = json!({"unknown":null,"count":0});
            let (fields, encoded) = prepare(surface, &body, "supplier-secret", &headers)
                .unwrap_or_else(|| panic!("missing Rig wire: {surface:?}"));
            assert_eq!(encoded, body);
            assert_eq!(
                fields[credential],
                if credential == "authorization" {
                    "Bearer supplier-secret"
                } else {
                    "supplier-secret"
                }
            );
            if surface == Surface::Anthropic {
                assert_eq!(fields, {
                    let mut expected = headers.clone();
                    expected.insert("x-api-key", "supplier-secret".parse().unwrap());
                    expected
                });
            }
        }
    }
}
