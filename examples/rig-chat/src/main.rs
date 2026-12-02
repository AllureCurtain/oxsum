//! Make one billed Chat Completions call through the oxsum consumption gateway.
use std::env;
use std::error::Error;

use rig_core::completion::CompletionRequest;
use rig_core::providers::openai::OpenAIConfig;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let mode = args
        .next()
        .ok_or("usage: oxsum-rig-chat whole|stream PROMPT")?;
    let prompt = args.next().ok_or("provide a quoted prompt")?;
    if args.next().is_some() || !matches!(mode.as_str(), "whole" | "stream") {
        return Err("usage: oxsum-rig-chat whole|stream PROMPT".into());
    }
    let model = OpenAIConfig::new(env::var("OXSUM_API_KEY")?)
        .with_base_url(env::var("OXSUM_BASE_URL")?)
        .client()
        .chat(env::var("OXSUM_MODEL")?);
    let request = CompletionRequest::new(prompt).max_tokens(64);
    let completed = if mode == "stream" {
        model.stream(request)?.finish().await?
    } else {
        model.call(request).await?
    };
    if completed.error.is_some() || completed.aborted.is_some() {
        return Err("oxsum chat did not complete".into());
    }
    println!(
        "{}",
        serde_json::json!({
            "text": completed.text(),
            "inputTokens": completed.usage.input_tokens,
            "outputTokens": completed.usage.output_tokens,
        })
    );
    Ok(())
}
