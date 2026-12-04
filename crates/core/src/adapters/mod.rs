//! Reading each upstream protocol's usage report into the normalized [`UsageRecord`].
//!
//! The gateway relays bytes; the adapter is the one place that knows what a usage
//! report looks like on a given protocol. Every adapter maps its wire shape into the
//! same record, so the pricing and ledger layers never see a protocol (D9,
//! docs/decisions.md): adding Anthropic means adding an implementation here, nothing
//! else.
//!
//! The invariant every adapter upholds is the record's own: `input_tokens` *includes*
//! the cached subset and `output_tokens` *includes* the reasoning subset. OpenAI,
//! DeepSeek and Gemini already report it that way; Anthropic does not — its
//! `cache_read_input_tokens` and `cache_creation_input_tokens` sit outside
//! `input_tokens` and its adapter adds them in.

use serde_json::Value;

use crate::error::WalletError;
use crate::usage::UsageRecord;

/// The protocol a channel speaks when none is named: the OpenAI chat-completions
/// wire format.
pub const OPENAI: &str = "openai";

/// The second protocol this build knows: Anthropic's Messages API.
pub const ANTHROPIC: &str = "anthropic";

/// The third protocol: Google's Gemini `generateContent` API (issue #494).
pub const GEMINI: &str = "gemini";

/// AWS Bedrock runtime/Mantle provider routed through Agentgateway.
pub const BEDROCK: &str = "bedrock";

/// Google Cloud Vertex AI provider routed through Agentgateway.
pub const VERTEX: &str = "vertex";

/// Azure OpenAI / AI Services / Foundry provider routed through Agentgateway.
pub const AZURE: &str = "azure";

/// The task-relay protocol (issue #503): a channel whose `POST {baseUrl}/tasks`
/// submits a long-running job and `GET {baseUrl}/tasks/{id}` reports it. The
/// surface is `/v1/tasks`, and the terminal answer's `usage` is read by
/// `TaskUsage`.
pub const TASKS: &str = "tasks";

/// What one protocol's usage report becomes: the normalized record.
pub trait UsageAdapter: Send + Sync {
    /// The name a channel's `protocol` column carries.
    fn protocol(&self) -> &'static str;

    /// The path under the channel's `base_url` the surface POSTs to —
    /// `chat/completions` for OpenAI, `messages` for Anthropic.
    fn upstream_path(&self) -> &'static str;

    /// The usage report in one upstream payload — a whole body, or one streamed
    /// chunk's JSON — normalized, or `None` when it carries no usable report.
    ///
    /// An adapter never fails: a payload that is not a report is simply no report,
    /// and a report with a negative count or a subset past its total is upstream
    /// being wrong, clamped or refused by the record's own rules.
    ///
    /// A protocol may report usage across several stream events — Anthropic's
    /// `message_start` knows the input side and `message_delta` the output side —
    /// so the relay folds successive reports into one record with
    /// [`UsageRecord::merge_report`].
    fn usage(&self, body: &Value) -> Option<UsageRecord>;

    /// The answer text one payload carries — a streamed chunk's delta or a whole
    /// body's message — the material a local estimate is priced from when no
    /// usage report arrives.
    fn answer_text(&self, body: &Value) -> String;

    /// Whether one `data:` payload is the stream's own terminator — OpenAI's
    /// `[DONE]` sentinel, Anthropic's `message_stop` (or `error`) event.
    fn ends_stream(&self, payload: &str) -> bool;

    /// The frame the relay emits when upstream ended without terminating its
    /// stream, so the client sees its protocol's own close either way.
    fn closing_frame(&self) -> &'static [u8];
}

/// Resolves a channel's declared protocol to its adapter.
///
/// `None` names a protocol this build has no adapter for: a channel written that way
/// cannot serve, so the name is refused at write time rather than at the request.
#[must_use]
pub fn adapter_for(protocol: &str) -> Option<&'static dyn UsageAdapter> {
    match protocol {
        OPENAI | AZURE => Some(&OpenAiChat),
        ANTHROPIC | BEDROCK => Some(&AnthropicMessages),
        GEMINI | VERTEX => Some(&GeminiGenerate),
        TASKS => Some(&TaskUsage),
        _ => None,
    }
}

/// Resolves the upstream endpoint a request is relayed to — one protocol can
/// carry several: OpenAI-shaped channels answer chat completions, embeddings
/// and rerank, and each endpoint reports usage in its own shape (issue #170).
///
/// `endpoint` is the surface's own path spelling — `chat/completions`,
/// `messages`, `embeddings`, `rerank` — which the adapters also report through
/// [`UsageAdapter::upstream_path`]. `None` names a pairing this build cannot
/// meter: a surface never reaches one, because its own path is in the list.
#[must_use]
pub fn adapter_for_endpoint(protocol: &str, endpoint: &str) -> Option<&'static dyn UsageAdapter> {
    match (protocol, endpoint) {
        (OPENAI | AZURE, "chat/completions") => Some(&OpenAiChat),
        (OPENAI | AZURE, "responses") => Some(&OpenAiResponses),
        (OPENAI | AZURE, "images/generations" | "audio/transcriptions" | "audio/speech") => {
            Some(&OpenAiMedia)
        }
        (OPENAI | AZURE, "embeddings") => Some(&OpenAiEmbeddings),
        (OPENAI | AZURE, "rerank") => Some(&OpenAiRerank),
        (ANTHROPIC | BEDROCK, "messages") => Some(&AnthropicMessages),
        (GEMINI | VERTEX, "generateContent") => Some(&GeminiGenerate),
        (TASKS, "tasks") => Some(&TaskUsage),
        _ => None,
    }
}

/// The adapter a write must name: a protocol this build does not know is refused
/// before the row exists, because a channel that cannot normalize its own usage
/// reports cannot serve.
///
/// # Errors
///
/// [`WalletError::InvalidInput`] naming the unknown protocol.
pub fn known_protocol(protocol: &str) -> Result<(), WalletError> {
    if adapter_for(protocol).is_none() {
        return Err(WalletError::InvalidInput(format!(
            "unknown protocol: {protocol}"
        )));
    }
    Ok(())
}

mod anthropic;
mod gemini;
mod openai;
mod tasks;
#[cfg(test)]
mod tests;

use anthropic::AnthropicMessages;
use gemini::GeminiGenerate;
use openai::{OpenAiChat, OpenAiEmbeddings, OpenAiMedia, OpenAiRerank, OpenAiResponses};
use tasks::TaskUsage;
