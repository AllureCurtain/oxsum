//! A gateway request, as far as the gateway reads it.
//!
//! Two surfaces parse into the same shape: `/v1/chat/completions` speaks OpenAI's wire
//! format, `/v1/messages` Anthropic's. Everything the gateway does not act on is forwarded
//! upstream unchanged, which is what keeps an SDK working here by changing `base_url` only.
//! The fields it does act on are taken out and validated once, so the rest of the request
//! path never has to pick apart JSON.

use std::collections::BTreeMap;

use oxsum_core::{
    ANTHROPIC, Attribution, BillingMode, GEMINI, MAX_CONTEXT_NAME, MAX_END_USER, MAX_TAG, MAX_TAGS,
    OPENAI,
};
use serde_json::{Map, Value, json};

use crate::gateway::error::GatewayError;

/// Which client protocol a request arrived under. Both surfaces run the same
/// freeze-then-settle pipeline; the surface chooses the request's dialect, which
/// channels may serve it, and which error envelope the client reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// `POST /v1/chat/completions` — OpenAI's shapes, served by `openai` channels.
    OpenAi,
    /// Token-metered native image generation.
    Images,
    /// Token-metered native audio transcription.
    Audio,
    /// Deterministic input-bounded text-to-speech synthesis (`POST /v1/audio/speech`).
    AudioSpeech,
    /// `POST /v1/messages` — Anthropic's shapes, served by `anthropic` channels.
    Anthropic,
    /// `POST /v1/embeddings` — OpenAI's input-only embeddings shape (issue #170).
    Embeddings,
    /// `POST /v1/rerank` — the Jina/Cohere-shaped rerank call (issue #170).
    Rerank,
    /// `POST /v1beta/models/{model}:generateContent` and
    /// `:streamGenerateContent` — Gemini's shapes (issue #494). `streamed`
    /// selects between the two actions because a Gemini client names the
    /// streaming form in the URL, not in a `stream` field.
    Gemini { streamed: bool },
    /// `POST /v1/responses` — OpenAI's successor wire (issue #495): the same
    /// `openai` channels, called at `responses` rather than `chat/completions`.
    Responses,
}

impl Surface {
    /// The protocol name a serving channel must declare for this surface. A model
    /// an `anthropic` channel serves is not served on the OpenAI surface, and vice
    /// versa: surfaces are protocol-native, never translated. The input-only
    /// surfaces speak the OpenAI protocol — Bearer credential, OpenAI errors.
    pub fn protocol(self) -> &'static str {
        match self {
            Self::OpenAi
            | Self::Embeddings
            | Self::Rerank
            | Self::Responses
            | Self::Images
            | Self::Audio
            | Self::AudioSpeech => OPENAI,
            Self::Anthropic => ANTHROPIC,
            Self::Gemini { .. } => GEMINI,
        }
    }

    /// The billing mode a serving price must carry: a model priced only for
    /// chat is not served on the input-only surfaces, and vice versa — a mode
    /// mismatch fails closed, never reinterprets a rate (issue #170).
    pub fn billing_mode(self) -> BillingMode {
        match self {
            Self::OpenAi
            | Self::Anthropic
            | Self::Gemini { .. }
            | Self::Responses
            | Self::Images
            | Self::Audio
            | Self::AudioSpeech => BillingMode::Chat,
            Self::Embeddings => BillingMode::Embeddings,
            Self::Rerank => BillingMode::Rerank,
        }
    }

    /// The path under the channel's `base_url` the surface POSTs to — also the
    /// key [`adapter_for_endpoint`](oxsum_core::adapter_for_endpoint) resolves
    /// the usage dialect by. On the Gemini surface it is only the fixed half:
    /// `models/{model}:generateContent` carries the model and the streaming
    /// action, and the relay appends those when it builds the call (issue #494).
    pub fn upstream_path(self) -> &'static str {
        match self {
            Self::OpenAi => "chat/completions",
            Self::Images => "images/generations",
            Self::Audio => "audio/transcriptions",
            Self::AudioSpeech => "audio/speech",
            Self::Responses => "responses",
            Self::Anthropic => "messages",
            Self::Embeddings => "embeddings",
            Self::Rerank => "rerank",
            Self::Gemini { .. } => "generateContent",
        }
    }

    /// The `gen_ai.operation.name` this surface's turns carry on their OTLP
    /// span (issue #224): the semantic-convention vocabulary — `chat` covers
    /// both chat dialects, `embeddings` the input-only surfaces' own; `rerank`
    /// is the extension value for the Jina/Cohere surface.
    pub fn gen_ai_operation(self) -> &'static str {
        match self {
            Self::OpenAi | Self::Anthropic | Self::Gemini { .. } | Self::Responses => "chat",
            Self::Images => "image_generation",
            Self::Audio => "transcription",
            Self::AudioSpeech => "speech",
            Self::Embeddings => "embeddings",
            Self::Rerank => "rerank",
        }
    }

    /// Whether the surface names its model in the request path rather than the
    /// body — the parse reads it differently either way (issue #494).
    pub fn is_model_in_path(self) -> bool {
        matches!(self, Self::Gemini { .. })
    }

    /// The spelling `request_operations.surface` stores (issue #601): which
    /// client surface served the turn. Named after the path segment the surface
    /// answers under rather than the enum variant — `chat` covers OpenAI and
    /// Gemini alike because a Gemini turn *is* a chat turn to the row that
    /// records it, and `messages` is the Anthropic dialect's own name.
    pub fn operation_name(self) -> &'static str {
        match self {
            Self::OpenAi | Self::Gemini { .. } => "chat",
            Self::Images => "images",
            Self::Audio => "audio",
            Self::AudioSpeech => "audio_speech",
            Self::Responses => "responses",
            Self::Anthropic => "messages",
            Self::Embeddings => "embeddings",
            Self::Rerank => "rerank",
        }
    }
}

/// One parsed gateway request: the body to forward, and the texts the freeze depends on.
#[derive(Debug, Clone)]
pub struct GatewayRequest {
    /// The caller's body, minus nothing: what is sent upstream is this, with the output ceiling
    /// written into it.
    body: Map<String, Value>,
    /// The surface the request arrived under.
    surface: Surface,
    /// The model the caller asked for, which must have a configured price.
    pub model: String,
    /// The upstream model the request resolves to when `model` is an alias
    /// (issue #286): set during admission by the alias-aware serving lookup and
    /// written into the forwarded body, so upstream sees the name it serves.
    /// `None` for a request that asked under the served name itself.
    pub upstream_model: Option<String>,
    /// Whether the caller asked for a streamed answer.
    pub stream: bool,
    /// The text of every message, for the input upper bound and the local estimate. A message with
    /// no text (an assistant turn that only calls a tool) contributes none.
    pub texts: Vec<String>,
    /// The output ceiling the caller asked for, if it asked for one. The
    /// input-only surfaces have no output side, so this stays `None` there.
    pub max_tokens: Option<i64>,
    /// The request's exact input token count when the caller sent token arrays
    /// instead of text — an embeddings `input` of `[usize]` ids freezes at its
    /// length, not at a text estimate (issue #170).
    pub counted_input: Option<i64>,
    /// Media dimensions whose maximum is taken from pinned published terms.
    pub(crate) media: super::media::Media,
    /// The caller's attribution on the turn: OpenAI's `user`/`metadata`/`service_tier`,
    /// Anthropic's `metadata.user_id` — recorded on the usage row, never an input
    /// to the freeze or the price.
    pub attribution: Attribution,
}

impl GatewayRequest {
    /// Initial provider-reported policy only supports a single plain-text completion.
    pub fn validate_provider_text(&self) -> Result<(), GatewayError> {
        let allowed = [
            "model",
            "messages",
            "stream",
            "stream_options",
            "max_tokens",
            "max_completion_tokens",
            "temperature",
            "top_p",
            "stop",
            "seed",
            "frequency_penalty",
            "presence_penalty",
            "logprobs",
            "top_logprobs",
            "logit_bias",
            "user",
            "metadata",
            "service_tier",
            "store",
            "n",
            "thinking",
        ];
        let valid = self.body.keys().all(|k| allowed.contains(&k.as_str()))
            && self
                .body
                .get("stream_options")
                .is_none_or(|v| self.stream && *v == json!({"include_usage": true}))
            && self.body.get("n").is_none_or(|v| v.as_i64() == Some(1))
            && self.body.get("store").is_none_or(Value::is_boolean)
            && self
                .body
                .get("thinking")
                .is_none_or(|value| *value == json!({"type": "disabled"}))
            && self
                .body
                .get("messages")
                .and_then(Value::as_array)
                .is_some_and(|m| {
                    !m.is_empty()
                        && m.iter().all(|m| {
                            m.as_object().is_some_and(|m| {
                                m.keys()
                                    .all(|k| ["role", "content", "name"].contains(&k.as_str()))
                                    && matches!(
                                        m.get("role").and_then(Value::as_str),
                                        Some("system" | "developer" | "user" | "assistant")
                                    )
                                    && m.get("content").is_some_and(Value::is_string)
                            })
                        })
                });
        if valid {
            Ok(())
        } else {
            Err(GatewayError::Invalid{message:"provider-reported text requires one plain-text completion and stream_options only with include_usage true; tools, media, prediction and unknown request fields are unsupported".into(),param:None})
        }
    }
    /// Storage is enabled only by the caller's exact boolean opt-in.
    pub fn stored_completion(&self) -> bool {
        self.body.get("store").and_then(Value::as_bool) == Some(true)
    }

    /// Reads a request body in the surface's own dialect.
    ///
    /// # Errors
    ///
    /// Refuses a body that is not an object, a missing or empty `model`, a missing or empty
    /// `messages`/`input`/`documents`, a non-boolean `stream` — true on the input-only
    /// surfaces, which never stream — a non-integer output ceiling, and any content without
    /// a computable input bound: the freeze is only a promise if the input bound is
    /// computable (product.md).
    pub fn parse(body: Value, surface: Surface) -> Result<Self, GatewayError> {
        let Value::Object(body) = body else {
            return Err(invalid("the request body must be a JSON object"));
        };
        // The Gemini surface names its model in the path, so its parse fills the
        // field afterwards in `parse_for_model`; every other surface reads it
        // from the body here.
        let model = if surface.is_model_in_path() {
            String::new()
        } else {
            match body.get("model") {
                Some(Value::String(model)) if !model.trim().is_empty() => model.clone(),
                _ => {
                    return Err(param(
                        "model",
                        "model is required and must be a non-empty string",
                    ));
                }
            }
        };
        let stream = match body.get("stream") {
            None | Some(Value::Null) | Some(Value::Bool(false)) => false,
            Some(Value::Bool(true)) => {
                if surface.billing_mode().meters_output() {
                    true
                } else {
                    return Err(param("stream", "this surface does not stream"));
                }
            }
            Some(_) => return Err(param("stream", "stream must be a boolean")),
        };
        if matches!(
            surface,
            Surface::Images | Surface::Audio | Surface::AudioSpeech
        ) && stream
        {
            return Err(param("stream", "native media streaming is not supported"));
        }
        let (texts, counted_input, max_tokens, attribution) = match surface {
            Surface::Images => {
                if body.get("n").is_some_and(|n| n.as_i64() != Some(1)) {
                    return Err(param("n", "only one bounded image is admitted per request"));
                }
                let prompt = body
                    .get("prompt")
                    .and_then(Value::as_str)
                    .ok_or_else(|| param("prompt", "a prompt is required"))?;
                (vec![prompt.into()], None, None, attribution_of(&body)?)
            }
            Surface::Audio => (vec![], None, None, attribution_of(&body)?),
            Surface::AudioSpeech => (
                audio_speech_texts(&body)?,
                None,
                None,
                attribution_of(&body)?,
            ),
            Surface::OpenAi => (
                texts_of(&body)?,
                None,
                output_ceiling(&body)?,
                attribution_of(&body)?,
            ),
            Surface::Responses => (
                responses_texts(&body)?,
                None,
                int_ceiling(&body, "max_output_tokens")?,
                attribution_of(&body)?,
            ),
            Surface::Anthropic => (
                anthropic_texts(&body)?,
                None,
                int_ceiling(&body, "max_tokens")?,
                anthropic_attribution(&body)?,
            ),
            Surface::Embeddings => {
                let (texts, counted) = embeddings_input(&body)?;
                (texts, counted, None, attribution_of(&body)?)
            }
            Surface::Rerank => (rerank_texts(&body)?, None, None, attribution_of(&body)?),
            Surface::Gemini { .. } => (
                gemini_texts(&body)?,
                None,
                gemini_ceiling(&body)?,
                gemini_attribution(&body)?,
            ),
        };
        Ok(Self {
            body,
            surface,
            model,
            // Resolution lands only once admission has looked the name up; a
            // parsed request is not yet routed.
            upstream_model: None,
            stream,
            texts,
            max_tokens,
            counted_input,
            media: super::media::Media::default(),
            attribution,
        })
    }

    /// Validate modality shapes independently of the provider conversion owned by Agentgateway.
    pub(crate) fn parse_media(
        body: Value,
        surface: Surface,
        path_model: Option<&str>,
    ) -> Result<Self, GatewayError> {
        let (view, media) = super::media::inspect(&body, surface)?;
        let mut parsed = match path_model {
            Some(model) => Self::parse_for_model(view, surface, model)?,
            None => Self::parse(view, surface)?,
        };
        parsed.body = body
            .as_object()
            .ok_or_else(|| invalid("JSON object required"))?
            .clone();
        parsed.media = media;
        for name in [
            "tools",
            "functions",
            "tool_choice",
            "function_call",
            "response_format",
        ] {
            if surface == Surface::AudioSpeech && name == "response_format" {
                continue;
            }
            if let Some(value) = body.get(name) {
                parsed.texts.push(value.to_string());
            }
        }
        Ok(parsed)
    }

    /// The Gemini shape of [`parse`](Self::parse): the model is the path's
    /// `{model}` segment, not a body field (issue #494). A `stream` field is
    /// refused with a pointer at the streaming action — a Gemini client picks
    /// `streamGenerateContent` in the URL, and honoring a body flag would call
    /// the wrong action.
    ///
    /// # Errors
    ///
    /// As [`parse`](Self::parse), plus a `model` mismatch: a body that names a
    /// different model than the path is a contradictory request, refused
    /// rather than silently resolved either way.
    pub fn parse_for_model(
        body: Value,
        surface: Surface,
        model: &str,
    ) -> Result<Self, GatewayError> {
        let Value::Object(body) = body else {
            return Err(invalid("the request body must be a JSON object"));
        };
        match body.get("stream") {
            None | Some(Value::Null) | Some(Value::Bool(false)) => {}
            Some(Value::Bool(true)) => {
                return Err(invalid(
                    "stream is not a field on this surface: use :streamGenerateContent \
                     for a streamed answer",
                ));
            }
            Some(_) => return Err(param("stream", "stream must be a boolean")),
        }
        // The path names the model; a `model` field is tolerated only when it
        // agrees — new-api's Gemini handler reads the path the same way.
        if let Some(declared) = body.get("model").and_then(Value::as_str)
            && declared != model
        {
            return Err(param(
                "model",
                "the request body names a different model than the path",
            ));
        }
        let mut parsed = Self::parse(Value::Object(body), surface)?;
        parsed.model = model.to_owned();
        // The action in the URL is the stream flag: a Gemini client asked for
        // the streaming endpoint, so the turn relays SSE whether or not a
        // `stream` field arrived (there is none on this wire).
        if let Surface::Gemini { streamed } = surface {
            parsed.stream = streamed;
        }
        Ok(parsed)
    }

    /// The body to send upstream: the caller's, with the output upper bound written in and usage
    /// reporting switched on for a stream.
    ///
    /// The bound is written as `max_tokens` — the field both protocols name — and any
    /// `max_completion_tokens` is dropped, so upstream sees exactly one ceiling, the one the
    /// freeze was computed for. The Responses surface spells it `max_output_tokens` instead
    /// (issue #495). An OpenAI stream asks for usage explicitly, because the last
    /// chunk is where that protocol reports it; Anthropic reports usage on every stream
    /// already, so nothing is added there. On the Gemini surface the ceiling is
    /// `generationConfig.maxOutputTokens` and a `model` field is only written when the
    /// request resolved through an alias — the path already names the model (issue #494).
    /// The input-only surfaces have no output bound to write: their bodies forward
    /// untouched (issue #170).
    ///
    /// An aliased request also has its `model` rewritten to the upstream name
    /// (issue #286): the caller's name is the alias the gateway bills under,
    /// and upstream answers only for the model it actually serves.
    #[must_use]
    pub fn forwarded(&self, output_bound: i64) -> Value {
        let mut body = self.body.clone();
        // The body always names the model upstream should serve: the alias's
        // target when one resolved, the request's model otherwise — and on a
        // cross-model fallback (issue #500) the serving model's own name, which
        // `model` carries once the caller's request has been re-pointed at the
        // route that is about to be asked. A direct serve writes back the same
        // name it read, so the insert is a no-op there.
        let served = self.upstream_model.as_deref().unwrap_or(&self.model);
        if served != self.model || body.get("model").and_then(Value::as_str) != Some(served) {
            body.insert("model".to_owned(), json!(served));
        }
        match self.surface {
            Surface::Images | Surface::Audio | Surface::AudioSpeech => {}
            Surface::Responses => {
                // `max_output_tokens` is this wire's only ceiling spelling —
                // `max_tokens`/`max_completion_tokens` do not exist on it.
                body.insert("max_output_tokens".to_owned(), json!(output_bound));
                // A stream asks for usage explicitly, like the chat surface's
                // `stream_options.include_usage`; Responses reports it on the
                // terminal event, and `include_obfuscation` stays untouched.
                if self.stream {
                    let mut options = body
                        .get("stream_options")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    options.insert("include_usage".to_owned(), Value::Bool(true));
                    body.insert("stream_options".to_owned(), Value::Object(options));
                }
            }
            Surface::Gemini { .. } => {
                let mut config = body
                    .get("generationConfig")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                config.insert("maxOutputTokens".to_owned(), json!(output_bound));
                body.insert("generationConfig".to_owned(), Value::Object(config));
            }
            _ if self.surface.billing_mode().meters_output() => {
                body.insert("max_tokens".to_owned(), json!(output_bound));
                body.remove("max_completion_tokens");
                if self.stream && self.surface == Surface::OpenAi {
                    let mut options = body
                        .get("stream_options")
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    options.insert("include_usage".to_owned(), Value::Bool(true));
                    body.insert("stream_options".to_owned(), Value::Object(options));
                }
            }
            _ => {}
        }
        Value::Object(body)
    }
}

/// The embeddings `input`: a string, an array of strings, an array of token
/// ids, or an array of token-id arrays. Token arrays give an exact count for
/// the freeze; strings give texts for the estimate bound (issue #170).
fn embeddings_input(body: &Map<String, Value>) -> Result<(Vec<String>, Option<i64>), GatewayError> {
    let Some(input) = body.get("input") else {
        return Err(param("input", "input is required"));
    };
    match input {
        Value::String(text) => Ok((vec![text.clone()], None)),
        Value::Array(items) => {
            if items.is_empty() {
                return Err(param("input", "input must not be empty"));
            }
            match items.as_slice() {
                // The all-integers spellings are token arrays: their count is
                // exact, so the freeze uses it rather than a text estimate.
                [Value::Array(_), ..] => {
                    let mut total = 0_i64;
                    for item in items {
                        let Value::Array(tokens) = item else {
                            return Err(param("input", "token inputs must be arrays of integers"));
                        };
                        if tokens.is_empty() {
                            return Err(param("input", "a token array must not be empty"));
                        }
                        for token in tokens {
                            if token.as_u64().is_none() {
                                return Err(param(
                                    "input",
                                    "a token array carries non-negative integers",
                                ));
                            }
                        }
                        total = total
                            .checked_add(
                                i64::try_from(tokens.len())
                                    .map_err(|_| invalid("input is too large"))?,
                            )
                            .ok_or_else(|| invalid("input is too large"))?;
                    }
                    Ok((Vec::new(), Some(total)))
                }
                [Value::Number(_), ..] => {
                    for token in items {
                        if token.as_u64().is_none() {
                            return Err(param(
                                "input",
                                "a token array carries non-negative integers",
                            ));
                        }
                    }
                    let total =
                        i64::try_from(items.len()).map_err(|_| invalid("input is too large"))?;
                    Ok((Vec::new(), Some(total)))
                }
                _ => {
                    let mut texts = Vec::with_capacity(items.len());
                    for item in items {
                        let Value::String(text) = item else {
                            return Err(param(
                                "input",
                                "input must be a string, an array of strings, or token arrays",
                            ));
                        };
                        texts.push(text.clone());
                    }
                    Ok((texts, None))
                }
            }
        }
        _ => Err(param(
            "input",
            "input must be a string, an array of strings, or token arrays",
        )),
    }
}

/// The rerank request's billable text: `query` plus every document's text —
/// a string entry's own value, an object entry's `text`. A document of any
/// other shape has no computable bound and is refused (issue #170).
fn rerank_texts(body: &Map<String, Value>) -> Result<Vec<String>, GatewayError> {
    let mut texts = Vec::new();
    match body.get("query") {
        Some(Value::String(query)) => texts.push(query.clone()),
        Some(_) => return Err(param("query", "query must be a string")),
        None => return Err(param("query", "query is required")),
    }
    match body.get("documents") {
        Some(Value::Array(documents)) if !documents.is_empty() => {
            for document in documents {
                match document {
                    Value::String(text) => texts.push(text.clone()),
                    Value::Object(document) => match document.get("text") {
                        Some(Value::String(text)) => texts.push(text.clone()),
                        _ => {
                            return Err(param(
                                "documents",
                                "a document object must carry a text string",
                            ));
                        }
                    },
                    _ => {
                        return Err(param(
                            "documents",
                            "a document must be a string or an object carrying text",
                        ));
                    }
                }
            }
        }
        Some(Value::Array(_)) => {
            return Err(param("documents", "documents must not be empty"));
        }
        Some(_) => return Err(param("documents", "documents must be an array")),
        None => return Err(param("documents", "documents is required")),
    }
    Ok(texts)
}

/// Text-to-speech input (`POST /v1/audio/speech`): validates required `input`
/// and `voice`, rejects streaming `stream_format: sse`, bounds `speed`, and
/// collects `input` + optional `instructions` for input-token admission.
fn audio_speech_texts(body: &Map<String, Value>) -> Result<Vec<String>, GatewayError> {
    let mut texts = Vec::new();
    match body.get("input") {
        Some(Value::String(text)) if !text.trim().is_empty() => texts.push(text.clone()),
        _ => {
            return Err(param(
                "input",
                "input is required and must be a non-empty string",
            ));
        }
    }
    match body.get("voice") {
        Some(Value::String(voice)) if !voice.trim().is_empty() => {}
        _ => {
            return Err(param(
                "voice",
                "voice is required and must be a non-empty string",
            ));
        }
    }
    match body.get("instructions") {
        None | Some(Value::Null) => {}
        Some(Value::String(text)) => {
            if !text.trim().is_empty() {
                texts.push(text.clone());
            }
        }
        Some(_) => return Err(param("instructions", "instructions must be a string")),
    }
    match body.get("response_format") {
        None | Some(Value::Null) | Some(Value::String(_)) => {}
        Some(_) => {
            return Err(param("response_format", "response_format must be a string"));
        }
    }
    match body.get("speed") {
        None | Some(Value::Null) => {}
        Some(Value::Number(speed)) => {
            let value = speed
                .as_f64()
                .ok_or_else(|| param("speed", "speed must be a finite number"))?;
            if !(0.25..=4.0).contains(&value) {
                return Err(param("speed", "speed must be between 0.25 and 4.0"));
            }
        }
        Some(_) => {
            return Err(param(
                "speed",
                "speed must be a number between 0.25 and 4.0",
            ));
        }
    }
    match body.get("stream_format") {
        None | Some(Value::Null) => {}
        Some(Value::String(format)) if format == "audio" => {}
        Some(Value::String(format)) if format == "sse" => {
            return Err(param(
                "stream_format",
                "native media streaming is not supported",
            ));
        }
        Some(_) => {
            return Err(param("stream_format", "stream_format must be \"audio\""));
        }
    }
    Ok(texts)
}
/// which is either a plain string or the items list the wire defines. A
/// `message` item contributes the text of its `input_text` content parts (an
/// `input_image`/`input_file` part is media and refused like every surface's
/// media); a `function_call`/`function_call_output`/`reasoning`-style item
/// contributes its serialized JSON — the computable bound for whatever it
/// carries, the same rule the Anthropic and Gemini surfaces apply.
fn responses_texts(body: &Map<String, Value>) -> Result<Vec<String>, GatewayError> {
    let mut texts = Vec::new();
    match body.get("instructions") {
        None | Some(Value::Null) => {}
        Some(Value::String(text)) => texts.push(text.clone()),
        Some(_) => return Err(param("instructions", "instructions must be a string")),
    }
    let Some(input) = body.get("input") else {
        return Err(param("input", "input is required"));
    };
    match input {
        Value::String(text) => texts.push(text.clone()),
        Value::Array(items) => {
            if items.is_empty() {
                return Err(param("input", "input must not be empty"));
            }
            for item in items {
                let Value::Object(item) = item else {
                    return Err(param("input", "every input item must be an object"));
                };
                responses_item(item, &mut texts)?;
            }
        }
        _ => {
            return Err(param(
                "input",
                "input must be a string or an array of input items",
            ));
        }
    }
    Ok(texts)
}

/// One item of the `input` array. The wire spells messages two ways —
/// `{type: "message", role, content}` and the shorthand `{role, content}` —
/// so an object carrying `content` is read as a message; any other item is a
/// structured input whose serialized JSON is the bound.
fn responses_item(item: &Map<String, Value>, texts: &mut Vec<String>) -> Result<(), GatewayError> {
    match item.get("content") {
        Some(Value::String(text)) => texts.push(text.clone()),
        Some(Value::Array(content_parts)) => {
            for part in content_parts {
                responses_part(part, texts)?;
            }
        }
        Some(Value::Null) | None => {
            // No `content` at all: a function call, a call output, a
            // reasoning item — serialized JSON is the bound, as on the
            // other structured-part surfaces.
            texts.push(Value::Object(item.clone()).to_string());
        }
        Some(_) => {
            return Err(param(
                "input",
                "a message item's content must be a string or an array of content parts",
            ));
        }
    }
    Ok(())
}

/// One content part of a Responses message: `input_text` (and the model's
/// `output_text` on a played-back turn) counts its `text`; `input_image` /
/// `input_file` / `input_audio` are media with no computable bound and are
/// refused. Any other shape — a refusal record, say — counts its serialized
/// JSON.
fn responses_part(part: &Value, texts: &mut Vec<String>) -> Result<(), GatewayError> {
    let Value::Object(part) = part else {
        return Err(param("input", "a content part must be an object"));
    };
    match part.get("type").and_then(Value::as_str) {
        Some("input_text" | "output_text" | "text") => match part.get("text") {
            Some(Value::String(text)) => texts.push(text.clone()),
            _ => {
                return Err(param(
                    "input",
                    "a text content part must carry a text string",
                ));
            }
        },
        Some("input_image" | "input_file" | "input_audio" | "image" | "file" | "audio") => {
            return Err(param(
                "input",
                "only text-computable content is supported: a media part has no \
                 computable input bound, so it cannot be frozen",
            ));
        }
        _ => texts.push(Value::Object(part.clone()).to_string()),
    }
    Ok(())
}

/// The text of every message, refusing content that is not text.
fn texts_of(body: &Map<String, Value>) -> Result<Vec<String>, GatewayError> {
    let Some(messages) = body.get("messages") else {
        return Err(param("messages", "messages is required"));
    };
    let Value::Array(messages) = messages else {
        return Err(param("messages", "messages must be an array"));
    };
    if messages.is_empty() {
        return Err(param("messages", "messages must not be empty"));
    }
    let mut texts = Vec::new();
    for message in messages {
        let Value::Object(message) = message else {
            return Err(param("messages", "every message must be an object"));
        };
        match message.get("content") {
            // An assistant turn that only asks for a tool call has no text.
            None | Some(Value::Null) => {}
            Some(Value::String(text)) => texts.push(text.clone()),
            Some(Value::Array(content_parts)) => {
                for part in content_parts {
                    let Value::Object(part) = part else {
                        return Err(param("messages", "a content part must be an object"));
                    };
                    match part.get("type").and_then(Value::as_str) {
                        Some("text") => match part.get("text") {
                            Some(Value::String(text)) => texts.push(text.clone()),
                            _ => {
                                return Err(param(
                                    "messages",
                                    "a text content part must carry a text string",
                                ));
                            }
                        },
                        _ => {
                            return Err(param(
                                "messages",
                                "only text content is supported: an image or another content part \
                                 has no computable input bound, so it cannot be frozen",
                            ));
                        }
                    }
                }
            }
            Some(_) => {
                return Err(param(
                    "messages",
                    "message content must be a string or an array of content parts",
                ));
            }
        }
    }
    Ok(texts)
}

/// The text of an Anthropic request: `system` plus every message's content.
///
/// The content-block rule is the OpenAI surface's rule widened one notch: a `text`
/// block contributes its `text`; a block with any other non-media `type` — a tool
/// call, a tool result, a thinking block — contributes its serialized JSON, because
/// that is a computable bound for whatever it carries; a media block (`image`,
/// `document`, `audio`, `video`) has no computable bound and is refused.
fn anthropic_texts(body: &Map<String, Value>) -> Result<Vec<String>, GatewayError> {
    let mut texts = Vec::new();
    match body.get("system") {
        None | Some(Value::Null) => {}
        Some(Value::String(text)) => texts.push(text.clone()),
        Some(Value::Array(blocks)) => anthropic_blocks(blocks, "system", &mut texts)?,
        Some(_) => {
            return Err(param(
                "system",
                "system must be a string or an array of content blocks",
            ));
        }
    }
    let Some(messages) = body.get("messages") else {
        return Err(param("messages", "messages is required"));
    };
    let Value::Array(messages) = messages else {
        return Err(param("messages", "messages must be an array"));
    };
    if messages.is_empty() {
        return Err(param("messages", "messages must not be empty"));
    }
    for message in messages {
        let Value::Object(message) = message else {
            return Err(param("messages", "every message must be an object"));
        };
        match message.get("content") {
            None | Some(Value::Null) => {}
            Some(Value::String(text)) => texts.push(text.clone()),
            Some(Value::Array(blocks)) => {
                anthropic_blocks_at(blocks, "messages", &mut texts)?;
            }
            Some(_) => {
                return Err(param(
                    "messages",
                    "message content must be a string or an array of content blocks",
                ));
            }
        }
    }
    Ok(texts)
}

/// Folds one array of Anthropic content blocks into the request's texts.
fn anthropic_blocks(
    blocks: &[Value],
    field: &'static str,
    texts: &mut Vec<String>,
) -> Result<(), GatewayError> {
    anthropic_blocks_at(blocks, field, texts)
}

/// The message-content spelling of [`anthropic_blocks`].
fn anthropic_blocks_at(
    blocks: &[Value],
    field: &'static str,
    texts: &mut Vec<String>,
) -> Result<(), GatewayError> {
    for block in blocks {
        let Value::Object(block) = block else {
            return Err(param(field, "a content block must be an object"));
        };
        match block.get("type").and_then(Value::as_str) {
            Some("text") => match block.get("text") {
                Some(Value::String(text)) => texts.push(text.clone()),
                _ => {
                    return Err(param(field, "a text block must carry a text string"));
                }
            },
            Some("image" | "document" | "audio" | "video") => {
                return Err(param(
                    field,
                    "only text-computable content is supported: a media block has no \
                     computable input bound, so it cannot be frozen",
                ));
            }
            // A `tool_use` input, a `tool_result`, a thinking block: serialized JSON is
            // the computable bound for whatever the block carries.
            _ => {
                texts.push(Value::Object(block.clone()).to_string());
            }
        }
    }
    Ok(())
}

/// The text of a Gemini request (issue #494): `systemInstruction` plus every
/// `contents` entry's parts. The part rule mirrors the Anthropic block rule: a
/// `text` part contributes its text; a non-media part — a `functionCall`, a
/// `functionResponse`, an `executableCode` block — contributes its serialized
/// JSON as the computable bound for whatever it carries; a media part
/// (`inlineData`, `fileData`) has no computable bound and is refused.
fn gemini_texts(body: &Map<String, Value>) -> Result<Vec<String>, GatewayError> {
    let mut texts = Vec::new();
    if let Some(instruction) = body.get("systemInstruction") {
        gemini_parts(instruction, "systemInstruction", &mut texts)?;
    }
    let Some(contents) = body.get("contents") else {
        return Err(param("contents", "contents is required"));
    };
    let Value::Array(contents) = contents else {
        return Err(param("contents", "contents must be an array"));
    };
    if contents.is_empty() {
        return Err(param("contents", "contents must not be empty"));
    }
    for content in contents {
        let Value::Object(content) = content else {
            return Err(param("contents", "every content entry must be an object"));
        };
        match content.get("parts") {
            None | Some(Value::Null) => {}
            Some(Value::Array(content_parts)) => {
                for part in content_parts {
                    gemini_part(part, &mut texts)?;
                }
            }
            Some(_) => {
                return Err(param("contents", "a content's parts must be an array"));
            }
        }
    }
    Ok(texts)
}

/// `systemInstruction` is one Content-shaped object, not an array — its `parts`
/// fold exactly like a contents entry's.
fn gemini_parts(
    content: &Value,
    field: &'static str,
    texts: &mut Vec<String>,
) -> Result<(), GatewayError> {
    let Value::Object(content) = content else {
        return Err(param(field, "systemInstruction must be an object"));
    };
    match content.get("parts") {
        None | Some(Value::Null) => {}
        Some(Value::Array(content_parts)) => {
            for part in content_parts {
                gemini_part(part, texts)?;
            }
        }
        Some(_) => return Err(param(field, "systemInstruction.parts must be an array")),
    }
    Ok(())
}

/// One part of a Gemini content: text counts its text, a structured part its
/// serialized JSON, and a media part is refused like every surface's media.
fn gemini_part(part: &Value, texts: &mut Vec<String>) -> Result<(), GatewayError> {
    let Value::Object(part) = part else {
        return Err(param("contents", "a content part must be an object"));
    };
    match part.get("text") {
        None | Some(Value::Null) => {}
        Some(Value::String(text)) => {
            texts.push(text.clone());
            return Ok(());
        }
        Some(_) => {
            return Err(param("contents", "a text part must carry a text string"));
        }
    }
    if part.get("inlineData").is_some() || part.get("fileData").is_some() {
        return Err(param(
            "contents",
            "only text-computable content is supported: an inlineData or fileData part \
             has no computable input bound, so it cannot be frozen",
        ));
    }
    // A `functionCall`/`functionResponse`/`executableCode`-style part: the
    // serialized JSON is the bound, like the Anthropic block rule.
    texts.push(Value::Object(part.clone()).to_string());
    Ok(())
}

/// The Gemini output ceiling: `generationConfig.maxOutputTokens`, the only
/// spelling this surface knows. `null` counts as absent.
fn gemini_ceiling(body: &Map<String, Value>) -> Result<Option<i64>, GatewayError> {
    match body
        .get("generationConfig")
        .and_then(|config| config.get("maxOutputTokens"))
    {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_i64() {
            Some(asked) => Ok(Some(asked)),
            None => Err(param(
                "generationConfig",
                "generationConfig.maxOutputTokens must be an integer number of tokens",
            )),
        },
    }
}

/// Gemini's attribution (issue #494): `labels` maps onto the usage record's
/// tags under the same bounds as OpenAI's `metadata` — strings only, ten
/// entries, 64 characters a side. There is no end-user slot on this surface.
fn gemini_attribution(body: &Map<String, Value>) -> Result<Attribution, GatewayError> {
    let mut tags = BTreeMap::new();
    match body.get("labels") {
        None | Some(Value::Null) => {}
        Some(Value::Object(labels)) => {
            if labels.len() > MAX_TAGS {
                return Err(param("labels", "labels carries at most 10 entries"));
            }
            for (key, value) in labels {
                if key.is_empty() || key.len() > MAX_TAG {
                    return Err(param("labels", "a label key is 1-64 characters"));
                }
                match value {
                    Value::String(value) if value.len() <= MAX_TAG => {
                        tags.insert(key.clone(), value.clone());
                    }
                    Value::String(_) => {
                        return Err(param("labels", "a label value is at most 64 characters"));
                    }
                    _ => return Err(param("labels", "label values must be strings")),
                }
            }
        }
        Some(_) => return Err(param("labels", "labels must be an object")),
    }
    Ok(Attribution {
        tags,
        ..Attribution::default()
    })
}

/// Anthropic's attribution: `metadata.user_id` is the only field the surface reads,
/// landing on the usage record's `end_user`; the rest of `metadata` is upstream's.
fn anthropic_attribution(body: &Map<String, Value>) -> Result<Attribution, GatewayError> {
    let end_user = match body.get("metadata") {
        None | Some(Value::Null) => None,
        Some(Value::Object(metadata)) => match metadata.get("user_id") {
            None | Some(Value::Null) => None,
            Some(Value::String(user)) if user.len() <= MAX_END_USER => Some(user.clone()),
            Some(Value::String(_)) => {
                return Err(param(
                    "metadata",
                    "metadata.user_id is at most 128 characters",
                ));
            }
            Some(_) => return Err(param("metadata", "metadata.user_id must be a string")),
        },
        Some(_) => return Err(param("metadata", "metadata must be an object")),
    };
    Ok(Attribution {
        end_user,
        ..Attribution::default()
    })
}

/// One integer output ceiling under a single name — Anthropic's `max_tokens`.
/// `null` counts as absent, because SDKs send unset optional fields that way.
fn int_ceiling(body: &Map<String, Value>, name: &'static str) -> Result<Option<i64>, GatewayError> {
    match body.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_i64() {
            Some(asked) => Ok(Some(asked)),
            None => Err(param(
                name,
                "max_tokens must be an integer number of tokens",
            )),
        },
    }
}

/// The caller's output ceiling: `max_completion_tokens` if it used the newer spelling, else
/// `max_tokens`; `null` counts as absent, because SDKs send unset optional fields that way.
fn output_ceiling(body: &Map<String, Value>) -> Result<Option<i64>, GatewayError> {
    for name in ["max_completion_tokens", "max_tokens"] {
        match body.get(name) {
            None | Some(Value::Null) => {}
            Some(value) => match value.as_i64() {
                Some(asked) => return Ok(Some(asked)),
                None => {
                    return Err(param(
                        "max_tokens",
                        "max_tokens must be an integer number of tokens",
                    ));
                }
            },
        }
    }
    Ok(None)
}

/// The caller's attribution: `user`, `metadata` and `service_tier`, bounded the way the
/// usage record bounds them. Writes are free within the bounds — these name the
/// customer's own users, so there is no allowlist — and everything past a bound is a
/// 400, because silently truncating an id would bill it under the wrong name.
fn attribution_of(body: &Map<String, Value>) -> Result<Attribution, GatewayError> {
    let end_user = match body.get("user") {
        None | Some(Value::Null) => None,
        Some(Value::String(user)) if user.len() <= MAX_END_USER => Some(user.clone()),
        Some(Value::String(_)) => {
            return Err(param("user", "user is at most 128 characters"));
        }
        Some(_) => return Err(param("user", "user must be a string")),
    };
    let mut tags = BTreeMap::new();
    match body.get("metadata") {
        None | Some(Value::Null) => {}
        Some(Value::Object(metadata)) => {
            if metadata.len() > MAX_TAGS {
                return Err(param("metadata", "metadata carries at most 10 entries"));
            }
            for (key, value) in metadata {
                if key.is_empty() || key.len() > MAX_TAG {
                    return Err(param("metadata", "a metadata key is 1-64 characters"));
                }
                match value {
                    Value::String(value) if value.len() <= MAX_TAG => {
                        tags.insert(key.clone(), value.clone());
                    }
                    Value::String(_) => {
                        return Err(param(
                            "metadata",
                            "a metadata value is at most 64 characters",
                        ));
                    }
                    _ => return Err(param("metadata", "metadata values must be strings")),
                }
            }
        }
        Some(_) => return Err(param("metadata", "metadata must be an object")),
    }
    let service_tier = match body.get("service_tier") {
        None | Some(Value::Null) => None,
        Some(Value::String(tier)) if tier.len() <= MAX_CONTEXT_NAME => Some(tier.clone()),
        Some(Value::String(_)) => {
            return Err(param(
                "service_tier",
                "service_tier is at most 64 characters",
            ));
        }
        Some(_) => return Err(param("service_tier", "service_tier must be a string")),
    };
    Ok(Attribution {
        end_user,
        tags,
        service_tier,
    })
}

fn invalid(message: impl Into<String>) -> GatewayError {
    GatewayError::Invalid {
        message: message.into(),
        param: None,
    }
}

fn param(which: &'static str, message: impl Into<String>) -> GatewayError {
    GatewayError::Invalid {
        message: message.into(),
        param: Some(which),
    }
}

#[cfg(test)]
mod tests {
    // The tests may unwrap: a panic here is a failing test, which is what a test is for.
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn provider_text_allows_only_exact_disabled_thinking_without_changing_legacy_forwarding() {
        let base = json!({"model":"deepseek-flash","messages":[{"role":"user","content":"OK"}],"max_tokens":32});
        for value in [
            json!({"type":"enabled"}),
            json!({"type":"disabled","extra":true}),
            json!(null),
            json!({}),
            json!(false),
            json!("disabled"),
        ] {
            let mut body = base.clone();
            body["thinking"] = value.clone();
            let parsed = request(body).unwrap();
            assert!(parsed.validate_provider_text().is_err());
            assert_eq!(parsed.forwarded(32)["thinking"], value);
        }
        let mut body = base;
        body["thinking"] = json!({"type":"disabled"});
        let parsed = request(body).unwrap();
        parsed.validate_provider_text().unwrap();
        assert_eq!(parsed.forwarded(32)["thinking"], json!({"type":"disabled"}));
    }

    fn request(body: Value) -> Result<GatewayRequest, GatewayError> {
        GatewayRequest::parse(body, Surface::OpenAi)
    }

    fn messages_request(body: Value) -> Result<GatewayRequest, GatewayError> {
        GatewayRequest::parse(body, Surface::Anthropic)
    }

    /// A Gemini turn as `/v1beta/models/{model}:generateContent` carries it:
    /// the model comes from the path, the streaming choice from the action.
    fn gemini_request(body: Value, streamed: bool) -> Result<GatewayRequest, GatewayError> {
        GatewayRequest::parse_for_model(body, Surface::Gemini { streamed }, "gemini-2.5-flash")
    }

    /// A Responses turn: OpenAI's newer wire, `input` items rather than `messages`.
    fn responses_request(body: Value) -> Result<GatewayRequest, GatewayError> {
        GatewayRequest::parse(body, Surface::Responses)
    }

    #[test]
    fn reads_a_gemini_request() {
        let parsed = gemini_request(
            json!({
                "contents": [{"role": "user", "parts": [{"text": "hi"}]}],
                "systemInstruction": {"parts": [{"text": "be brief"}]},
                "generationConfig": {"maxOutputTokens": 128, "temperature": 0.2},
                "labels": {"team": "search"},
            }),
            false,
        )
        .unwrap();
        assert_eq!(parsed.model, "gemini-2.5-flash");
        // `systemInstruction` counts toward the input bound too.
        assert_eq!(parsed.texts, ["be brief", "hi"]);
        assert_eq!(parsed.max_tokens, Some(128));
        assert!(!parsed.stream);
        assert_eq!(
            parsed.attribution.tags.get("team").map(String::as_str),
            Some("search")
        );
        // The forwarded body writes the bound under generationConfig.
        let forwarded = parsed.forwarded(128);
        assert_eq!(forwarded["generationConfig"]["maxOutputTokens"], 128);
        assert_eq!(forwarded["generationConfig"]["temperature"], 0.2);
        assert!(forwarded.get("max_tokens").is_none());
    }

    /// The action decides streaming — the field does not exist on this wire.
    #[test]
    fn gemini_streams_on_the_action_not_a_field() {
        let parsed = gemini_request(
            json!({"contents": [{"role": "user", "parts": [{"text": "hi"}]}]}),
            true,
        )
        .unwrap();
        assert!(parsed.stream);
        // A body `stream: true` is a refusal: it would call the wrong action.
        let error = gemini_request(
            json!({
                "contents": [{"role": "user", "parts": [{"text": "hi"}]}],
                "stream": true,
            }),
            false,
        )
        .expect_err("stream is not a Gemini field");
        let GatewayError::Invalid { message, .. } = error else {
            panic!("expected an invalid-request error");
        };
        assert!(message.contains("streamGenerateContent"), "{message}");
    }

    /// The model is the path's, and only the path's: a body that names a
    /// different one is contradictory, one that agrees is tolerated.
    #[test]
    fn gemini_model_comes_from_the_path() {
        // A matching body `model` is fine.
        let parsed = gemini_request(
            json!({
                "model": "gemini-2.5-flash",
                "contents": [{"role": "user", "parts": [{"text": "hi"}]}],
            }),
            false,
        )
        .unwrap();
        assert_eq!(parsed.model, "gemini-2.5-flash");
        // A mismatch is refused rather than resolved.
        assert!(
            gemini_request(
                json!({
                    "model": "gemini-2.5-pro",
                    "contents": [{"role": "user", "parts": [{"text": "hi"}]}],
                }),
                false,
            )
            .is_err()
        );
        // An alias rewrites the forwarded body's model the same way any surface does.
        let mut parsed = gemini_request(
            json!({"contents": [{"role": "user", "parts": [{"text": "hi"}]}]}),
            false,
        )
        .unwrap();
        parsed.upstream_model = Some("gemini-2.5-pro".to_owned());
        let forwarded = parsed.forwarded(64);
        assert_eq!(forwarded["model"], "gemini-2.5-pro");
    }

    /// The parts rule mirrors the Anthropic block rule: text contributes its
    /// text, a structured part its serialized JSON, a media part is refused.
    #[test]
    fn gemini_parts_contribute_their_computable_text() {
        let parsed = gemini_request(
            json!({
                "contents": [
                    {"role": "user", "parts": [
                        {"text": "hi"},
                        {"functionCall": {"name": "lookup", "args": {"q": "x"}}},
                    ]},
                    {"role": "model", "parts": null},
                ],
            }),
            false,
        )
        .unwrap();
        let call = json!({"functionCall": {"name": "lookup", "args": {"q": "x"}}});
        assert_eq!(parsed.texts, ["hi", &call.to_string()]);
        // A media part has no computable bound.
        let error = gemini_request(
            json!({
                "contents": [{"role": "user", "parts": [
                    {"inlineData": {"mimeType": "image/png", "data": "…"}},
                ]}],
            }),
            false,
        )
        .expect_err("an inlineData part has no computable input bound");
        let GatewayError::Invalid { message, param } = error else {
            panic!("expected an invalid-request error");
        };
        assert_eq!(param, Some("contents"));
        assert!(message.contains("text-computable"), "{message}");
    }

    #[test]
    fn gemini_refusals_and_bounds() {
        for body in [
            json!("nonsense"),
            json!({"contents": []}),
            json!({"contents": "no"}),
            json!({"contents": [7]}),
            json!({"contents": [{"parts": "no"}]}),
            json!({"contents": [{"parts": [{"text": 7}]}]}),
            json!({"contents": [{"parts": [{"text": "hi"}]}], "generationConfig": {"maxOutputTokens": "a lot"}}),
            json!({"contents": [{"parts": [{"text": "hi"}]}], "labels": {"k": 1}}),
            json!({"contents": [{"parts": [{"text": "hi"}]}], "labels": "x"}),
            json!({"contents": [{"parts": [{"text": "hi"}]}], "stream": "yes"}),
        ] {
            assert!(gemini_request(body, false).is_err());
        }
        // `stream: null` counts as absent.
        let parsed = gemini_request(
            json!({
                "contents": [{"parts": [{"text": "hi"}]}],
                "stream": null,
                "generationConfig": {"maxOutputTokens": null},
            }),
            true,
        )
        .unwrap();
        assert!(parsed.stream);
        assert_eq!(parsed.max_tokens, None);
    }

    // ── the Responses surface (issue #495) ───────────────────────────────────

    /// `input` accepts a plain string; `instructions` counts toward the bound;
    /// the ceiling is `max_output_tokens` and attribution reuses the OpenAI
    /// fields (`user`, `metadata`, `service_tier`) the wire keeps.
    #[test]
    fn reads_a_responses_request() {
        let parsed = responses_request(json!({
            "model": "gpt-5",
            "instructions": "be brief",
            "input": "hi",
            "max_output_tokens": 64,
            "user": "u_42",
            "metadata": {"team": "search"},
            "store": false,
            "previous_response_id": "resp_prev",
        }))
        .unwrap();
        assert_eq!(parsed.model, "gpt-5");
        assert_eq!(parsed.texts, ["be brief", "hi"]);
        assert_eq!(parsed.max_tokens, Some(64));
        assert_eq!(parsed.attribution.end_user.as_deref(), Some("u_42"));
        assert_eq!(
            parsed.attribution.tags.get("team").map(String::as_str),
            Some("search")
        );
        // `store`/`previous_response_id` are pass-through: the forwarded body
        // carries them and the ceiling is `max_output_tokens`.
        let forwarded = parsed.forwarded(64);
        assert_eq!(forwarded["max_output_tokens"], 64);
        assert_eq!(forwarded["store"], false);
        assert_eq!(forwarded["previous_response_id"], "resp_prev");
        assert!(forwarded.get("max_tokens").is_none());
    }

    /// The items list: a message item's `input_text` parts count their text, a
    /// structured item — a function call, its output, a reasoning record —
    /// counts its serialized JSON, like the other surfaces' structured parts.
    #[test]
    fn responses_items_contribute_text_and_serialized_structure() {
        let parsed = responses_request(json!({
            "model": "gpt-5",
            "input": [
                {"type": "message", "role": "user", "content": [
                    {"type": "input_text", "text": "hi"},
                ]},
                // The shorthand a conversation plays back.
                {"role": "assistant", "content": [
                    {"type": "output_text", "text": "earlier"},
                ]},
                {"type": "function_call", "name": "lookup", "arguments": "{\"q\":\"x\"}"},
                {"type": "function_call_output", "call_id": "c1", "output": "42"},
            ],
        }))
        .unwrap();
        let call = json!({"type": "function_call", "name": "lookup", "arguments": "{\"q\":\"x\"}"});
        let output = json!({"type": "function_call_output", "call_id": "c1", "output": "42"});
        assert_eq!(
            parsed.texts,
            ["hi", "earlier", &call.to_string(), &output.to_string()]
        );
    }

    /// A media part has no computable input bound — the refusal every surface
    /// shares. `stream: true` streams on this surface; `stream_options` still
    /// gains `include_usage`.
    #[test]
    fn responses_refusals_and_the_stream_flags() {
        let error = responses_request(json!({
            "model": "gpt-5",
            "input": [{"type": "message", "role": "user", "content": [
                {"type": "input_image", "image_url": "https://example.test/x.png"},
            ]}],
        }))
        .expect_err("an image part has no computable input bound");
        let GatewayError::Invalid { message, param } = error else {
            panic!("expected an invalid-request error");
        };
        assert_eq!(param, Some("input"));
        assert!(message.contains("text-computable"), "{message}");

        for body in [
            json!("nonsense"),
            json!({"model": "gpt-5"}),
            json!({"model": "gpt-5", "input": []}),
            json!({"model": "gpt-5", "input": 7}),
            json!({"model": "gpt-5", "input": [7]}),
            json!({"model": "gpt-5", "input": [{"content": {"x": 1}}]}),
            json!({"model": "gpt-5", "input": "hi", "instructions": 7}),
            json!({"model": "gpt-5", "input": "hi", "max_output_tokens": "a lot"}),
            json!({"model": "gpt-5", "input": "hi", "stream": "yes"}),
        ] {
            assert!(responses_request(body.clone()).is_err(), "{body}");
        }

        let parsed = responses_request(json!({
            "model": "gpt-5",
            "input": "hi",
            "stream": true,
        }))
        .unwrap();
        assert!(parsed.stream);
        let forwarded = parsed.forwarded(32);
        assert_eq!(forwarded["stream_options"]["include_usage"], true);
        assert_eq!(forwarded["max_output_tokens"], 32);
    }

    #[test]
    fn reads_a_plain_request() {
        let parsed = request(json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
        }))
        .unwrap();
        assert_eq!(parsed.model, "m");
        assert!(!parsed.stream);
        assert_eq!(parsed.texts, ["hi"]);
        assert_eq!(parsed.max_tokens, None);
    }

    #[test]
    fn keeps_unknown_fields_for_upstream() {
        let parsed = request(json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "temperature": 0.2,
            "tools": [{"type": "function"}],
        }))
        .unwrap();
        let forwarded = parsed.forwarded(128);
        assert_eq!(forwarded["temperature"], 0.2);
        assert_eq!(forwarded["tools"][0]["type"], "function");
        assert_eq!(forwarded["max_tokens"], 128);
    }

    #[test]
    fn refuses_what_it_cannot_price() {
        assert!(request(json!("nonsense")).is_err());
        assert!(request(json!({"messages": []})).is_err());
        assert!(request(json!({"model": " ", "messages": []})).is_err());
        assert!(request(json!({"model": "m"})).is_err());
        assert!(request(json!({"model": "m", "messages": []})).is_err());
        assert!(request(json!({"model": "m", "messages": [1]})).is_err());
        assert!(
            request(json!({
                "model": "m",
                "messages": [{"role": "user", "content": 7}],
            }))
            .is_err()
        );
        assert!(
            request(json!({
                "model": "m",
                "messages": [{"role": "user", "content": [{"type": "text"}]}],
            }))
            .is_err()
        );
    }

    #[test]
    fn refuses_an_image_because_the_input_bound_would_be_a_guess() {
        let error = request(json!({
            "model": "m",
            "messages": [{
                "role": "user",
                "content": [
                    {"type": "text", "text": "what is this"},
                    {"type": "image_url", "image_url": {"url": "https://example.test/x.png"}},
                ],
            }],
        }))
        .expect_err("an image has no computable input bound");
        let GatewayError::Invalid { message, param } = error else {
            panic!("expected an invalid-request error");
        };
        assert_eq!(param, Some("messages"));
        assert!(message.contains("only text content"), "{message}");
    }

    #[test]
    fn reads_content_parts_and_an_absent_content() {
        let parsed = request(json!({
            "model": "m",
            "messages": [
                {"role": "system", "content": [{"type": "text", "text": "be brief"}]},
                {"role": "assistant", "content": null, "tool_calls": []},
                {"role": "user", "content": "hi"},
            ],
        }))
        .unwrap();
        assert_eq!(parsed.texts, ["be brief", "hi"]);
    }

    #[test]
    fn the_newer_output_ceiling_wins() {
        let parsed = request(json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "max_tokens": 10,
            "max_completion_tokens": 20,
        }))
        .unwrap();
        assert_eq!(parsed.max_tokens, Some(20));
        let forwarded = parsed.forwarded(20);
        assert_eq!(forwarded["max_tokens"], 20);
        assert!(forwarded.get("max_completion_tokens").is_none());
    }

    #[test]
    fn a_stream_asks_upstream_for_usage() {
        let parsed = request(json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true,
            "stream_options": {"other": true},
        }))
        .unwrap();
        assert!(parsed.stream);
        let forwarded = parsed.forwarded(64);
        assert_eq!(forwarded["stream_options"]["include_usage"], true);
        assert_eq!(forwarded["stream_options"]["other"], true);
        assert!(
            request(json!({
                "model": "m",
                "messages": [{"role": "user", "content": "hi"}],
                "stream": "yes",
            }))
            .is_err()
        );
    }

    #[test]
    fn null_counts_as_absent() {
        let parsed = request(json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "max_tokens": null,
            "stream": null,
        }))
        .unwrap();
        assert_eq!(parsed.max_tokens, None);
        assert!(!parsed.stream);
    }

    #[test]
    fn reads_the_callers_attribution() {
        let parsed = request(json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "user": "u_42",
            "metadata": {"team": "search", "env": "prod"},
            "service_tier": "priority",
        }))
        .unwrap();
        assert_eq!(parsed.attribution.end_user.as_deref(), Some("u_42"));
        assert_eq!(parsed.attribution.service_tier.as_deref(), Some("priority"));
        assert_eq!(
            parsed.attribution.tags.get("team").map(String::as_str),
            Some("search")
        );
        // The fields are recorded, not consumed: upstream sees them unchanged.
        let forwarded = parsed.forwarded(64);
        assert_eq!(forwarded["user"], "u_42");
        assert_eq!(forwarded["metadata"]["team"], "search");
        assert_eq!(forwarded["service_tier"], "priority");
    }

    #[test]
    fn refuses_attribution_past_its_bounds() {
        for (field, extra) in [
            ("user", json!({"user": "u".repeat(129)})),
            ("user", json!({"user": 42})),
            ("metadata", json!({"metadata": {"k": "v".repeat(65)}})),
            ("metadata", json!({"metadata": {"k": 1}})),
            ("metadata", json!({"metadata": "x"})),
            ("metadata", json!({"metadata": {"": "v"}})),
            ("service_tier", json!({"service_tier": "s".repeat(65)})),
            ("service_tier", json!({"service_tier": true})),
        ] {
            let mut body = json!({
                "model": "m",
                "messages": [{"role": "user", "content": "hi"}],
            });
            body.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let error = request(body).expect_err("out of bounds");
            let GatewayError::Invalid { param, .. } = error else {
                panic!("expected an invalid-request error");
            };
            assert_eq!(param, Some(field), "{field}");
        }
        // Eleven tags is one too many.
        let metadata: Map<String, Value> = (0..11).map(|i| (format!("k{i}"), json!("v"))).collect();
        assert!(
            request(json!({
                "model": "m",
                "messages": [{"role": "user", "content": "hi"}],
                "metadata": metadata,
            }))
            .is_err()
        );
    }

    #[test]
    fn reads_an_anthropic_request() {
        let parsed = messages_request(json!({
            "model": "claude-x",
            "system": "be brief",
            "messages": [{"role": "user", "content": "hi"}],
            "max_tokens": 64,
            "metadata": {"user_id": "u_42"},
            "temperature": 0.2,
        }))
        .unwrap();
        assert_eq!(parsed.model, "claude-x");
        // `system` counts toward the input bound too.
        assert_eq!(parsed.texts, ["be brief", "hi"]);
        assert_eq!(parsed.max_tokens, Some(64));
        assert_eq!(parsed.attribution.end_user.as_deref(), Some("u_42"));
        let forwarded = parsed.forwarded(64);
        assert_eq!(forwarded["max_tokens"], 64);
        assert_eq!(forwarded["temperature"], 0.2);
        // Anthropic reports usage on every stream; no stream_options is added.
        assert!(forwarded.get("stream_options").is_none());
    }

    #[test]
    fn anthropic_blocks_contribute_their_computable_text() {
        let parsed = messages_request(json!({
            "model": "m",
            "system": [{"type": "text", "text": "sys"}],
            "messages": [
                {"role": "user", "content": [
                    {"type": "text", "text": "hi"},
                    {"type": "tool_use", "name": "lookup", "input": {"q": "x"}},
                ]},
                {"role": "assistant", "content": null},
            ],
        }))
        .unwrap();
        // The text block contributes its text; the tool block its serialized
        // JSON — a computable bound for whatever it carries.
        let tool_use = json!({"type": "tool_use", "name": "lookup", "input": {"q": "x"}});
        assert_eq!(parsed.texts, ["sys", "hi", &tool_use.to_string()]);
    }

    #[test]
    fn an_anthropic_media_block_is_refused() {
        let error = messages_request(json!({
            "model": "m",
            "messages": [{"role": "user", "content": [
                {"type": "image", "source": {"type": "base64", "data": "…"}},
            ]}],
        }))
        .expect_err("an image has no computable input bound");
        let GatewayError::Invalid { message, param } = error else {
            panic!("expected an invalid-request error");
        };
        assert_eq!(param, Some("messages"));
        assert!(message.contains("media block"), "{message}");
    }

    #[test]
    fn anthropic_refusals_and_bounds() {
        for body in [
            json!({"model": "m"}),
            json!({"model": "m", "messages": []}),
            json!({"model": "m", "messages": [{"role": "user", "content": {"x": 1}}]}),
            json!({"model": "m", "system": 7, "messages": [{"content": "hi"}]}),
            json!({"model": "m", "messages": [{"content": "hi"}], "max_tokens": "a lot"}),
            json!({"model": "m", "messages": [{"content": "hi"}], "metadata": {"user_id": "u".repeat(129)}}),
        ] {
            assert!(messages_request(body).is_err());
        }
        // `stream_options` sent on this surface is not ours to strip — but
        // `stream: null` still counts as false.
        let parsed = messages_request(json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "stream": null,
            "max_tokens": null,
        }))
        .unwrap();
        assert!(!parsed.stream);
        assert_eq!(parsed.max_tokens, None);
    }

    #[test]
    fn audio_speech_parses_and_rejects_streaming() {
        let parsed = GatewayRequest::parse_media(
            json!({
                "model": "tts-1",
                "input": "hello world",
                "voice": "alloy",
                "instructions": "warm tone",
                "response_format": "mp3",
                "speed": 1.25,
                "stream_format": "audio",
                "user": "u_speech",
            }),
            Surface::AudioSpeech,
            None,
        )
        .unwrap();
        assert!(!parsed.stream);
        assert!(parsed.media.present());
        assert_eq!(parsed.texts, ["hello world", "warm tone"]);
        assert_eq!(parsed.max_tokens, None);
        assert_eq!(parsed.attribution.end_user.as_deref(), Some("u_speech"));
        let forwarded = parsed.forwarded(32);
        assert!(forwarded.get("max_tokens").is_none());
        assert!(forwarded.get("stream_options").is_none());
        assert_eq!(forwarded["voice"], "alloy");
        for bad in [
            json!({"model": "tts-1", "input": "   ", "voice": "alloy"}),
            json!({"model": "tts-1", "input": "hi"}),
            json!({"model": "tts-1", "input": "hi", "voice": ""}),
            json!({"model": "tts-1", "input": "hi", "voice": "alloy", "stream": true}),
            json!({"model": "tts-1", "input": "hi", "voice": "alloy", "stream_format": "sse"}),
            json!({"model": "tts-1", "input": "hi", "voice": "alloy", "speed": 5.0}),
            json!({"model": "tts-1", "input": "hi", "voice": "alloy", "speed": 0.1}),
        ] {
            assert!(
                GatewayRequest::parse_media(bad.clone(), Surface::AudioSpeech, None).is_err(),
                "expected refusal for {bad}"
            );
        }
    }
}
