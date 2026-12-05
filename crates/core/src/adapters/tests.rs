//! Unit tests for usage adapters.

// The tests may unwrap: a panic here is a failing test, which is what a test is for.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::json;

use super::*;

fn openai() -> &'static dyn UsageAdapter {
    adapter_for(OPENAI).expect("the OpenAI adapter is registered")
}

fn anthropic() -> &'static dyn UsageAdapter {
    adapter_for(ANTHROPIC).expect("the Anthropic adapter is registered")
}

fn gemini() -> &'static dyn UsageAdapter {
    adapter_for(GEMINI).expect("the Gemini adapter is registered")
}

#[test]
fn the_registry_resolves_by_protocol_name() {
    assert_eq!(openai().protocol(), "openai");
    assert_eq!(anthropic().protocol(), "anthropic");
    assert_eq!(gemini().protocol(), "gemini");
    assert!(adapter_for("grok").is_none());
    assert!(known_protocol("openai").is_ok());
    assert!(known_protocol("anthropic").is_ok());
    assert!(known_protocol("gemini").is_ok());
    assert!(known_protocol("grok").is_err());
}

#[test]
fn only_a_payload_with_a_token_count_is_a_report() {
    assert!(
        openai()
            .usage(&json!({"choices": [], "usage": null}))
            .is_none()
    );
    assert!(openai().usage(&json!({"choices": []})).is_none());
    assert!(openai().usage(&json!({"usage": {}})).is_none());
    // A partial report is still a report: what upstream counted beats an estimate.
    let partial = openai()
        .usage(&json!({"usage": {"prompt_tokens": 3}}))
        .expect("partial usage");
    assert_eq!(partial.input_tokens, 3);
    assert_eq!(partial.output_tokens, 0);
}

#[test]
fn the_openai_shape_fills_its_dimensions_and_keeps_the_raw_report() {
    let usage = openai()
        .usage(&json!({
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 20,
                "total_tokens": 120,
                "prompt_tokens_details": {"cached_tokens": 80},
                "completion_tokens_details": {"reasoning_tokens": 5},
            },
        }))
        .expect("a detailed report carries usage");
    // The subsets stay subsets: prompt_tokens already includes the cached part.
    assert_eq!(usage.input_tokens, 100);
    assert_eq!(usage.cached_tokens, 80);
    assert_eq!(usage.reasoning_tokens, 5);
    assert_eq!(
        usage.usage_details.as_ref().unwrap()["provider_raw"]["prompt_tokens"],
        100
    );
}

/// The OpenAI-compatible providers drift on the usage object's spelling
/// (issue #441): sglang/vLLM report `reasoning_tokens` at the top level
/// instead of inside `completion_tokens_details` — bifrost's
/// `NormalizeReasoningTokens` exists for exactly this — and the nested
/// object wins when both spellings land.
#[test]
fn a_top_level_reasoning_count_fills_the_nested_spelling() {
    // sglang's shape: flat `reasoning_tokens` on usage.
    let usage = openai()
        .usage(&json!({
            "usage": {
                "prompt_tokens": 1200,
                "completion_tokens": 300,
                "total_tokens": 1500,
                "reasoning_tokens": 180,
            },
        }))
        .expect("a flat reasoning report carries usage");
    assert_eq!(usage.reasoning_tokens, 180);

    // The nested detail still wins when both are present — the canonical
    // spelling outranks the alias it tolerates.
    let nested_wins = openai()
        .usage(&json!({
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 40,
                "completion_tokens_details": {"reasoning_tokens": 30},
                "reasoning_tokens": 7,
            },
        }))
        .expect("a doubly-spelled report carries usage");
    assert_eq!(nested_wins.reasoning_tokens, 30);
}

/// DeepSeek reports the cached count as `prompt_cache_hit_tokens` (and some
/// providers flatten `cached_tokens` onto `usage` itself); the nested
/// `prompt_tokens_details.cached_tokens` wins when both spellings land.
#[test]
fn cache_hit_aliases_fill_the_cached_column() {
    let deepseek = openai()
        .usage(&json!({
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 20,
                "prompt_cache_hit_tokens": 64,
            },
        }))
        .expect("a cache-hit report carries usage");
    assert_eq!(deepseek.cached_tokens, 64);

    let flattened = openai()
        .usage(&json!({
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 20,
                "cached_tokens": 40,
            },
        }))
        .expect("a flattened cached report carries usage");
    assert_eq!(flattened.cached_tokens, 40);

    // Nested wins over every alias — the detail object is the canonical home.
    let nested_wins = openai()
        .usage(&json!({
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 20,
                "prompt_tokens_details": {"cached_tokens": 80},
                "prompt_cache_hit_tokens": 5,
                "cached_tokens": 5,
            },
        }))
        .expect("a doubly-spelled report carries usage");
    assert_eq!(nested_wins.cached_tokens, 80);
}

/// A stream's last `usage` can carry only `total_tokens` and one side: the
/// missing side is the remainder, clamped at zero. `total_tokens` alone
/// names a sum it cannot split and stays no-report.
#[test]
fn one_side_plus_the_total_derives_the_missing_side() {
    let completion_only = openai()
        .usage(&json!({
            "usage": {"completion_tokens": 30, "total_tokens": 130},
        }))
        .expect("a completion-and-total report carries usage");
    assert_eq!(completion_only.input_tokens, 100);
    assert_eq!(completion_only.output_tokens, 30);

    let prompt_only = openai()
        .usage(&json!({
            "usage": {"prompt_tokens": 100, "total_tokens": 130},
        }))
        .expect("a prompt-and-total report carries usage");
    assert_eq!(prompt_only.input_tokens, 100);
    assert_eq!(prompt_only.output_tokens, 30);

    // An inconsistent total — sides summing past it — clamps the derived
    // side at zero rather than going negative.
    let overshot = openai()
        .usage(&json!({
            "usage": {"prompt_tokens": 200, "total_tokens": 100},
        }))
        .expect("an over-summed report still carries usage");
    assert_eq!(overshot.output_tokens, 0);

    // `total_tokens` alone names no split: it stays no-report, never a
    // guessed 100/0 division.
    assert!(
        openai()
            .usage(&json!({"usage": {"total_tokens": 150}}))
            .is_none()
    );
}

/// Audio counts land in their own columns — inside the side's total like the
/// other details — so the price book's fail-closed check can flag them rather
/// than have them vanish into `provider_raw` (issue #110).
#[test]
fn audio_counts_name_their_own_columns() {
    let usage = openai()
        .usage(&json!({
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 20,
                "prompt_tokens_details": {"audio_tokens": 60},
                "completion_tokens_details": {"audio_tokens": 15},
            },
        }))
        .expect("an audio report carries usage");
    assert_eq!(usage.audio_input_tokens, 60);
    assert_eq!(usage.audio_output_tokens, 15);
    // A report without audio leaves the columns at zero.
    let quiet = openai()
        .usage(&json!({"usage": {"prompt_tokens": 100, "completion_tokens": 20}}))
        .expect("a plain report carries usage");
    assert_eq!(quiet.audio_input_tokens, 0);
    assert_eq!(quiet.audio_output_tokens, 0);
}

#[test]
fn a_bad_report_is_clamped_or_refused_never_guessed() {
    // A subset reported past its total is clamped, not rejected: the counts are
    // still better than an estimate.
    let clamped = openai()
        .usage(&json!({
            "usage": {
                "prompt_tokens": 10,
                "prompt_tokens_details": {"cached_tokens": 40},
            },
        }))
        .expect("an over-subset report still carries usage");
    assert_eq!(clamped.cached_tokens, 10);
    // A negative count is no usable report at all.
    assert!(
        openai()
            .usage(&json!({"usage": {"prompt_tokens": -1}}))
            .is_none()
    );
}

/// Anthropic's `input_tokens` excludes both cache counts, so the normalized
/// record folds them back in — the record's own invariant that every input
/// subset sits inside `input_tokens`.
#[test]
fn the_anthropic_shape_folds_cache_counts_into_the_input_total() {
    let usage = anthropic()
        .usage(&json!({
            "usage": {
                "input_tokens": 100,
                "output_tokens": 20,
                "cache_read_input_tokens": 60,
                "cache_creation_input_tokens": 40,
                "cache_creation": {
                    "ephemeral_5m_input_tokens": 30,
                    "ephemeral_1h_input_tokens": 10,
                },
            },
        }))
        .expect("an anthropic report carries usage");
    assert_eq!(usage.input_tokens, 200);
    assert_eq!(usage.output_tokens, 20);
    assert_eq!(usage.cached_tokens, 60);
    assert_eq!(usage.cache_write_5m_tokens, 30);
    assert_eq!(usage.cache_write_1h_tokens, 10);
    assert_eq!(
        usage.usage_details.as_ref().unwrap()["provider_raw"]["input_tokens"],
        100
    );
}

/// A `cache_creation_input_tokens` lump with no tier split counts toward the
/// 5-minute tier — the common case, and never billed at zero.
#[test]
fn an_unsplit_cache_write_lump_lands_in_the_five_minute_tier() {
    let usage = anthropic()
        .usage(&json!({
            "usage": {
                "input_tokens": 100,
                "cache_creation_input_tokens": 40,
            },
        }))
        .expect("a lump cache write still carries usage");
    assert_eq!(usage.input_tokens, 140);
    assert_eq!(usage.cache_write_5m_tokens, 40);
    assert_eq!(usage.cache_write_1h_tokens, 0);
}

/// The two stream events each carry a partial report: `message_start` knows
/// the input side, `message_delta` the cumulative output side. Neither is a
/// complete record alone — the relay merges them.
#[test]
fn the_anthropic_stream_events_report_their_halves() {
    let start = anthropic()
        .usage(&json!({
            "type": "message_start",
            "message": {"usage": {"input_tokens": 50, "output_tokens": 1}},
        }))
        .expect("message_start carries the input side");
    assert_eq!(start.input_tokens, 50);
    assert_eq!(start.output_tokens, 1);
    let delta = anthropic()
        .usage(&json!({
            "type": "message_delta",
            "usage": {"output_tokens": 42},
        }))
        .expect("message_delta carries the output side");
    assert_eq!(delta.output_tokens, 42);
    // A frame with no usage object at all is no report.
    assert!(
        anthropic()
            .usage(&json!({"type": "content_block_delta", "delta": {"text": "hi"}}))
            .is_none()
    );
    assert!(
        anthropic()
            .usage(&json!({"type": "message_stop"}))
            .is_none()
    );
}

#[test]
fn anthropic_text_comes_from_deltas_and_text_blocks() {
    assert_eq!(
        anthropic().answer_text(&json!({
            "type": "content_block_delta",
            "delta": {"type": "text_delta", "text": "hel"},
        })),
        "hel"
    );
    assert_eq!(
        anthropic().answer_text(&json!({
            "type": "content_block_delta",
            "delta": {"type": "input_json_delta", "partial_json": "{\"x\":"},
        })),
        "{\"x\":"
    );
    assert_eq!(
        anthropic().answer_text(&json!({
            "content": [
                {"type": "text", "text": "one"},
                {"type": "tool_use", "name": "t"},
                {"type": "text", "text": "two"},
            ],
        })),
        "onetwo"
    );
    assert_eq!(anthropic().answer_text(&json!({"type": "ping"})), "");
}

#[test]
fn each_protocol_knows_its_own_stream_close() {
    assert!(openai().ends_stream("[DONE]"));
    assert!(!openai().ends_stream("{\"choices\":[]}"));
    assert_eq!(openai().closing_frame(), b"data: [DONE]\n\n");
    assert!(anthropic().ends_stream("{\"type\":\"message_stop\"}"));
    assert!(anthropic().ends_stream("{\"type\":\"error\"}"));
    assert!(!anthropic().ends_stream("{\"type\":\"ping\"}"));
    assert!(!anthropic().ends_stream("[DONE]"));
    assert_eq!(
        anthropic().closing_frame(),
        b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
}

// ── the Gemini adapter (issue #494) ──────────────────────────────────────

/// Gemini's report folds its own spellings into the record's invariants:
/// `candidatesTokenCount` excludes the thinking share, so `thoughtsTokenCount`
/// is added back into `output_tokens`, and `toolUsePromptTokenCount` sits
/// outside `promptTokenCount`, so it is added into `input_tokens`.
#[test]
fn the_gemini_shape_folds_tool_and_thoughts_into_the_side_totals() {
    let usage = gemini()
        .usage(&json!({
            "usageMetadata": {
                "promptTokenCount": 100,
                "toolUsePromptTokenCount": 30,
                "candidatesTokenCount": 20,
                "thoughtsTokenCount": 7,
                "cachedContentTokenCount": 60,
                "totalTokenCount": 157,
            },
        }))
        .expect("a gemini report carries usage");
    assert_eq!(usage.input_tokens, 130);
    assert_eq!(usage.output_tokens, 27);
    assert_eq!(usage.cached_tokens, 60);
    assert_eq!(usage.reasoning_tokens, 7);
    assert_eq!(
        usage.usage_details.as_ref().unwrap()["provider_raw"]["promptTokenCount"],
        100
    );
}

/// A report with no token counts at all is no report: the turn settles
/// estimated rather than pricing a zero reading.
#[test]
fn an_empty_usage_metadata_is_no_report() {
    assert!(gemini().usage(&json!({"usageMetadata": {}})).is_none());
    assert!(gemini().usage(&json!({"candidates": []})).is_none());
    assert!(gemini().usage(&json!({"usageMetadata": null})).is_none());
}

/// Modality detail rows name an audio share per side; they land in the
/// audio columns, inside their side's total like every other detail.
#[test]
fn gemini_modality_details_name_the_audio_columns() {
    let usage = gemini()
        .usage(&json!({
            "usageMetadata": {
                "promptTokenCount": 100,
                "candidatesTokenCount": 20,
                "promptTokensDetails": [
                    {"modality": "AUDIO", "tokenCount": 40},
                    {"modality": "TEXT", "tokenCount": 60},
                ],
                "candidatesTokensDetails": [
                    {"modality": "AUDIO", "tokenCount": 5},
                ],
            },
        }))
        .expect("a modality-detailed report carries usage");
    assert_eq!(usage.audio_input_tokens, 40);
    assert_eq!(usage.audio_output_tokens, 5);
}

/// A negative count is no usable report, the same as on every adapter.
#[test]
fn a_gemini_report_with_a_negative_count_is_refused() {
    assert!(
        gemini()
            .usage(&json!({"usageMetadata": {"promptTokenCount": -3}}))
            .is_none()
    );
}

/// Answer text is every part's `text` across candidates — parts carrying
/// a `functionCall` or `inlineData` instead contribute nothing.
#[test]
fn gemini_text_comes_from_candidate_parts() {
    assert_eq!(
        gemini().answer_text(&json!({
            "candidates": [{
                "content": {"role": "model", "parts": [
                    {"text": "he"},
                    {"functionCall": {"name": "lookup", "args": {}}},
                    {"text": "llo"},
                ]},
            }],
        })),
        "hello"
    );
    assert_eq!(gemini().answer_text(&json!({"candidates": []})), "");
    assert_eq!(gemini().answer_text(&json!({"promptFeedback": {}})), "");
}

/// The stream's own end is a candidate's `finishReason`, not a sentinel:
/// a chunk without one means more events follow, and `[DONE]` is not
/// Gemini's spelling.
#[test]
fn gemini_ends_on_a_finish_reason() {
    assert!(!gemini().ends_stream("[DONE]"));
    assert!(!gemini().ends_stream("{\"candidates\": []}"));
    assert!(!gemini().ends_stream("not json"));
    assert!(gemini().ends_stream(
            "{\"candidates\":[{\"finishReason\":\"STOP\",\"content\":{\"role\":\"model\",\"parts\":[]}}]}"
        ));
    assert_eq!(gemini().closing_frame(), b"");
}

// ── the OpenAI Responses adapter (issue #495) ────────────────────────────

fn responses() -> &'static dyn UsageAdapter {
    adapter_for_endpoint(OPENAI, "responses").expect("the responses adapter is registered")
}

/// A whole `response` body reports `input_tokens`/`output_tokens` — the
/// Responses spellings — with the cached and reasoning subsets already
/// inside their sides, exactly the record's invariants.
#[test]
fn the_responses_shape_reads_its_own_usage_spellings() {
    let usage = responses()
        .usage(&json!({
            "id": "resp_1",
            "object": "response",
            "output": [],
            "usage": {
                "input_tokens": 120,
                "output_tokens": 40,
                "total_tokens": 160,
                "input_tokens_details": {"cached_tokens": 80},
                "output_tokens_details": {"reasoning_tokens": 15},
            },
        }))
        .expect("a responses report carries usage");
    assert_eq!(usage.input_tokens, 120);
    assert_eq!(usage.output_tokens, 40);
    assert_eq!(usage.cached_tokens, 80);
    assert_eq!(usage.reasoning_tokens, 15);
    assert_eq!(
        usage.usage_details.as_ref().unwrap()["provider_raw"]["input_tokens"],
        120
    );
}

/// A streamed turn's usage rides the terminal event's `response` object —
/// `response.completed` carries the same usage block a whole body does.
#[test]
fn a_terminal_stream_event_carries_the_usage_block() {
    let usage = responses()
        .usage(&json!({
            "type": "response.completed",
            "response": {
                "id": "resp_1",
                "usage": {"input_tokens": 10, "output_tokens": 5},
            },
        }))
        .expect("a completed event carries usage");
    assert_eq!(usage.input_tokens, 10);
    assert_eq!(usage.output_tokens, 5);
    // A delta event has no usage object and is no report.
    assert!(
        responses()
            .usage(&json!({"type": "response.output_text.delta", "delta": "hi"}))
            .is_none()
    );
    // Neither side named is no report, never a guessed split.
    assert!(
        responses()
            .usage(&json!({"usage": {"total_tokens": 40}}))
            .is_none()
    );
    assert!(responses().usage(&json!({"usage": {}})).is_none());
}

/// A negative count is refused by the record's own rules, like on every
/// other adapter.
#[test]
fn a_responses_report_with_a_negative_count_is_refused() {
    assert!(
        responses()
            .usage(&json!({"usage": {"input_tokens": -4, "output_tokens": 2}}))
            .is_none()
    );
}

/// Answer text is a delta's `delta` string on the stream, and the
/// `output[]` items' `output_text` parts on a whole body or a
/// `response.completed` event.
#[test]
fn responses_text_comes_from_deltas_and_output_items() {
    assert_eq!(
        responses().answer_text(&json!({
            "type": "response.output_text.delta",
            "delta": "hel",
        })),
        "hel"
    );
    assert_eq!(
        responses().answer_text(&json!({
            "output": [
                {"type": "reasoning", "summary": []},
                {"type": "message", "content": [
                    {"type": "output_text", "text": "one"},
                    {"type": "refusal", "refusal": "no"},
                    {"type": "output_text", "text": "two"},
                ]},
                {"type": "function_call", "name": "lookup", "arguments": "{}"},
            ],
        })),
        "onetwo"
    );
    // A terminal event's response object reads the same way.
    assert_eq!(
        responses().answer_text(&json!({
            "type": "response.completed",
            "response": {"output": [
                {"type": "message", "content": [{"type": "output_text", "text": "done"}]},
            ]},
        })),
        "done"
    );
    assert_eq!(
        responses().answer_text(&json!({"type": "response.created"})),
        ""
    );
}

/// There is no `[DONE]` on this wire: the terminal events are
/// `response.completed`, `response.failed` and `response.incomplete`.
#[test]
fn responses_ends_on_the_terminal_events() {
    assert!(responses().ends_stream("{\"type\":\"response.completed\"}"));
    assert!(responses().ends_stream("{\"type\":\"response.failed\"}"));
    assert!(responses().ends_stream("{\"type\":\"response.incomplete\"}"));
    assert!(!responses().ends_stream("[DONE]"));
    assert!(!responses().ends_stream("{\"type\":\"response.output_text.delta\"}"));
    assert!(!responses().ends_stream("not json"));
    assert_eq!(responses().closing_frame(), b"");
}

// ── the task-relay adapter (issue #503) ──────────────────────────────────

fn tasks() -> &'static dyn UsageAdapter {
    adapter_for(TASKS).expect("the tasks adapter is registered")
}

/// A terminal task answer's `usage` object reads like the Responses
/// spellings: the sides plus their cached/reasoning subsets, with the raw
/// report kept for the reconciliation window.
#[test]
fn the_tasks_shape_reads_its_usage_spellings() {
    let usage = tasks()
        .usage(&json!({
            "id": "task_1",
            "status": "succeeded",
            "usage": {
                "input_tokens": 60,
                "output_tokens": 25,
                "input_tokens_details": {"cached_tokens": 40},
                "output_tokens_details": {"reasoning_tokens": 8},
            },
        }))
        .expect("a task report carries usage");
    assert_eq!(usage.input_tokens, 60);
    assert_eq!(usage.output_tokens, 25);
    assert_eq!(usage.cached_tokens, 40);
    assert_eq!(usage.reasoning_tokens, 8);
    assert_eq!(
        usage.usage_details.as_ref().unwrap()["provider_raw"]["input_tokens"],
        60
    );

    // The flat spellings stand in when upstream reports no detail objects.
    let flat = tasks()
        .usage(&json!({
            "usage": {
                "input_tokens": 10,
                "output_tokens": 5,
                "cached_tokens": 3,
                "reasoning_tokens": 2,
            },
        }))
        .expect("a flat task report carries usage");
    assert_eq!(flat.cached_tokens, 3);
    assert_eq!(flat.reasoning_tokens, 2);
}

/// A task-shaped report counts units, not tokens — `image_count`,
/// `seconds`, `unit_count`. No token column fills, the raw object still
/// rides `provider_raw`, and it is a report: a `cost_per_request` price
/// itemizes off it.
#[test]
fn a_task_report_without_token_columns_is_still_a_report() {
    let usage = tasks()
        .usage(&json!({
            "status": "succeeded",
            "usage": {"image_count": 2, "seconds": 6},
        }))
        .expect("a unit-shaped report carries usage");
    assert_eq!(usage.input_tokens, 0);
    assert_eq!(usage.output_tokens, 0);
    assert_eq!(
        usage.usage_details.unwrap()["provider_raw"]["image_count"],
        2
    );
}

/// No `usage` object is no report: the settle falls back to a zero-count
/// record, which still charges a flat `cost_per_request` price. A missing
/// side reports zero — the task surface never guesses a split, and a
/// negative count clamps away like on every other adapter.
#[test]
fn a_task_body_without_usage_is_no_report() {
    assert!(tasks().usage(&json!({"status": "succeeded"})).is_none());
    assert!(tasks().usage(&json!({"status": "failed"})).is_none());
    // `usage: null` is still a report of zeros — the JSON null is a
    // present-but-empty reading, the same shape an empty object gives.
    // `usage: {}` is still a report — upstream answered, just counted
    // nothing token-shaped; the flat rate still applies.
    let empty = tasks()
        .usage(&json!({"usage": {}}))
        .expect("an empty usage object is upstream's own report");
    assert_eq!(empty.input_tokens, 0);
    assert_eq!(empty.output_tokens, 0);

    let one_sided = tasks()
        .usage(&json!({"usage": {"output_tokens": 9}}))
        .expect("a one-sided report carries usage");
    assert_eq!(one_sided.input_tokens, 0);
    assert_eq!(one_sided.output_tokens, 9);

    // A negative side is still a report: the subsets clamp into it and the
    // price book's fail-closed check flags the impossible count.
    let negative = tasks()
        .usage(&json!({"usage": {"input_tokens": -5}}))
        .expect("a negative count is still a report");
    assert_eq!(negative.input_tokens, -5);
    // A subset past its side clamps into it, like on every adapter.
    let clamped = tasks()
        .usage(&json!({"usage": {"input_tokens": 10, "cached_tokens": 40}}))
        .expect("an over-subset report carries usage");
    assert_eq!(clamped.cached_tokens, 10);
}

/// The task surface never opens a stream: the SSE-facing methods exist only
/// to satisfy the trait, and their fixed answers assert nothing routes
/// stream bytes through them.
#[test]
fn the_tasks_adapter_has_no_stream_side() {
    assert_eq!(
        adapter_for_endpoint(TASKS, "tasks")
            .unwrap()
            .upstream_path(),
        "tasks"
    );
    assert!(!tasks().ends_stream("[DONE]"));
    assert!(!tasks().ends_stream("{\"status\":\"succeeded\"}"));
    assert_eq!(tasks().closing_frame(), b"");
    assert_eq!(tasks().answer_text(&json!({"result": {"text": "hi"}})), "");
}

// ── the input-only endpoints (issue #170) ────────────────────────────────

#[test]
fn the_endpoint_registry_pairs_protocols_and_paths() {
    assert_eq!(
        adapter_for_endpoint(OPENAI, "chat/completions")
            .unwrap()
            .upstream_path(),
        "chat/completions"
    );
    assert_eq!(
        adapter_for_endpoint(OPENAI, "responses")
            .unwrap()
            .upstream_path(),
        "responses"
    );
    assert_eq!(
        adapter_for_endpoint(OPENAI, "embeddings")
            .unwrap()
            .upstream_path(),
        "embeddings"
    );
    assert_eq!(
        adapter_for_endpoint(OPENAI, "rerank")
            .unwrap()
            .upstream_path(),
        "rerank"
    );
    assert_eq!(
        adapter_for_endpoint(ANTHROPIC, "messages")
            .unwrap()
            .upstream_path(),
        "messages"
    );
    assert_eq!(
        adapter_for_endpoint(GEMINI, "generateContent")
            .unwrap()
            .upstream_path(),
        "generateContent"
    );
    // Crossed pairings name nothing this build meters.
    assert!(adapter_for_endpoint(ANTHROPIC, "embeddings").is_none());
    assert!(adapter_for_endpoint(OPENAI, "messages").is_none());
    assert!(adapter_for_endpoint(GEMINI, "embeddings").is_none());
}

#[test]
fn embeddings_usage_reads_the_prompt_count() {
    let adapter = adapter_for_endpoint(OPENAI, "embeddings").unwrap();
    let usage = adapter
        .usage(&json!({
            "object": "list",
            "data": [{"object": "embedding", "index": 0, "embedding": [0.1]}],
            "model": "text-embedding-3-small",
            "usage": {"prompt_tokens": 25, "total_tokens": 25},
        }))
        .expect("an embeddings answer reports usage");
    assert_eq!(usage.input_tokens, 25);
    assert_eq!(usage.output_tokens, 0);
    // The provider's raw report rides usage_details for the anomalies view.
    assert_eq!(
        usage.usage_details.unwrap()["provider_raw"]["total_tokens"],
        25
    );

    // `total_tokens` stands in when `prompt_tokens` is absent — some
    // providers report only the total.
    assert_eq!(
        adapter
            .usage(&json!({"usage": {"total_tokens": 9}}))
            .unwrap()
            .input_tokens,
        9
    );
    // No usage object is no report: the turn settles estimated.
    assert!(adapter.usage(&json!({"data": []})).is_none());
    // Vectors are not answer text — nothing to estimate an answer from.
    assert_eq!(adapter.answer_text(&json!({"data": []})), "");
}

#[test]
fn rerank_usage_reads_the_total_count() {
    let adapter = adapter_for_endpoint(OPENAI, "rerank").unwrap();
    let usage = adapter
        .usage(&json!({
            "model": "rerank-v3.5",
            "results": [{"index": 0, "relevance_score": 0.9}],
            "usage": {"total_tokens": 42},
        }))
        .expect("a rerank answer reports usage");
    assert_eq!(usage.input_tokens, 42);
    assert_eq!(usage.output_tokens, 0);
    assert!(adapter.usage(&json!({"results": []})).is_none());
    assert_eq!(adapter.answer_text(&json!({"results": []})), "");
}
