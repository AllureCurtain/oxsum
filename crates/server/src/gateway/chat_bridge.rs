//! Bounded Chat-to-Messages translation. Supplier bytes remain the billing input.

use axum::body::Bytes;
use serde_json::{Value, json};

use super::error::GatewayError;

fn invalid(message: &str) -> GatewayError {
    GatewayError::Invalid {
        message: format!("Chat-to-Messages: {message}"),
        param: Some("messages"),
    }
}

fn fields(value: &Value, allowed: &[&str]) -> Result<(), GatewayError> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid("expected an object"))?;
    if let Some(name) = object.keys().find(|name| !allowed.contains(&name.as_str())) {
        return Err(invalid(&format!("unsupported field {name}")));
    }
    Ok(())
}

fn text(value: &Value) -> Result<String, GatewayError> {
    if let Some(text) = value.as_str() {
        return Ok(text.into());
    }
    let parts = value
        .as_array()
        .ok_or_else(|| invalid("content must be text"))?;
    let mut result = String::new();
    for part in parts {
        fields(part, &["type", "text"])?;
        if part["type"] != "text" {
            return Err(invalid("only text content is supported"));
        }
        result.push_str(
            part["text"]
                .as_str()
                .ok_or_else(|| invalid("invalid text part"))?,
        );
    }
    Ok(result)
}

/// Translate an admitted Chat document; no unmapped option is silently discarded.
pub(super) fn request(body: &Value) -> Result<Value, GatewayError> {
    fields(
        body,
        &[
            "model",
            "messages",
            "max_tokens",
            "stream",
            "stream_options",
            "temperature",
            "top_p",
            "stop",
            "tools",
            "tool_choice",
            "parallel_tool_calls",
            "user",
            "metadata",
            "n",
        ],
    )?;
    if body.get("n").is_some_and(|v| v.as_u64() != Some(1)) {
        return Err(invalid("only one choice is supported"));
    }
    if let Some(options) = body.get("stream_options") {
        fields(options, &["include_usage"])?;
        if options["include_usage"] != true {
            return Err(invalid("stream_options must request usage"));
        }
    }
    if body
        .get("parallel_tool_calls")
        .is_some_and(|v| !v.is_boolean())
    {
        return Err(invalid("parallel_tool_calls must be boolean"));
    }
    let mut messages = Vec::<Value>::new();
    let mut system = Vec::new();
    let mut pending_tools = std::collections::BTreeSet::new();
    for message in body["messages"]
        .as_array()
        .ok_or_else(|| invalid("messages must be an array"))?
    {
        fields(message, &["role", "content", "tool_calls", "tool_call_id"])?;
        let role = message["role"]
            .as_str()
            .ok_or_else(|| invalid("missing role"))?;
        let mut blocks = Vec::new();
        let upstream_role = match role {
            "system" | "developer" => {
                if !messages.is_empty()
                    || message.get("tool_calls").is_some()
                    || message.get("tool_call_id").is_some()
                {
                    return Err(invalid("system messages must precede the conversation"));
                }
                system.push(json!({"type":"text","text":text(&message["content"])?}));
                continue;
            }
            "tool" => {
                let id = message["tool_call_id"]
                    .as_str()
                    .ok_or_else(|| invalid("tool result needs tool_call_id"))?;
                if !pending_tools.remove(id) || message.get("tool_calls").is_some() {
                    return Err(invalid("tool result does not match an outstanding call"));
                }
                blocks.push(json!({"type":"tool_result","tool_use_id":id,"content":text(&message["content"])?}));
                "user"
            }
            "user" | "assistant" => {
                if !pending_tools.is_empty() || message.get("tool_call_id").is_some() {
                    return Err(invalid("tool results must immediately follow tool calls"));
                }
                if !message["content"].is_null() {
                    blocks.push(json!({"type":"text","text":text(&message["content"])?}));
                }
                if let Some(calls) = message.get("tool_calls") {
                    if role != "assistant" {
                        return Err(invalid("only assistants call tools"));
                    }
                    for call in calls
                        .as_array()
                        .ok_or_else(|| invalid("tool_calls must be an array"))?
                    {
                        fields(call, &["id", "type", "function"])?;
                        fields(&call["function"], &["name", "arguments"])?;
                        let id = call["id"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| invalid("tool call needs an id"))?;
                        let name = call["function"]["name"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| invalid("tool call needs a name"))?;
                        if call["type"] != "function" || !pending_tools.insert(id.to_owned()) {
                            return Err(invalid("invalid or duplicate tool call"));
                        }
                        let input: Value = serde_json::from_str(
                            call["function"]["arguments"]
                                .as_str()
                                .ok_or_else(|| invalid("tool arguments must be a JSON string"))?,
                        )
                        .map_err(|_| invalid("tool arguments must be valid JSON"))?;
                        if !input.is_object() {
                            return Err(invalid("tool arguments must be an object"));
                        }
                        blocks.push(json!({"type":"tool_use","id":id,"name":name,"input":input}));
                    }
                }
                role
            }
            _ => return Err(invalid("unsupported message role")),
        };
        if blocks.is_empty() {
            return Err(invalid("empty conversation message"));
        }
        if let Some(previous) = messages.last_mut().filter(|m| m["role"] == upstream_role) {
            previous["content"]
                .as_array_mut()
                .ok_or(GatewayError::Internal)?
                .extend(blocks);
        } else {
            messages.push(json!({"role":upstream_role,"content":blocks}));
        }
    }
    if messages.is_empty() || messages[0]["role"] != "user" || !pending_tools.is_empty() {
        return Err(invalid(
            "conversation must start with a user and resolve tool calls",
        ));
    }
    if body.get("temperature").is_some() && body.get("top_p").is_some() {
        return Err(invalid("choose temperature or top_p, not both"));
    }
    let mut result = json!({"model":body["model"],"messages":messages,"max_tokens":body["max_tokens"],"stream":body["stream"].as_bool().unwrap_or(false)});
    if !system.is_empty() {
        result["system"] = json!(system);
    }
    for field in ["temperature", "top_p"] {
        if let Some(value) = body.get(field) {
            let max = 1.0;
            if !value.as_f64().is_some_and(|v| (0.0..=max).contains(&v)) {
                return Err(invalid(&format!("{field} must be between 0 and 1")));
            }
            result[field] = value.clone();
        }
    }
    if let Some(stop) = body.get("stop").filter(|v| !v.is_null()) {
        let stops = if stop.is_string() {
            vec![stop.clone()]
        } else {
            stop.as_array()
                .ok_or_else(|| invalid("invalid stop sequences"))?
                .clone()
        };
        if stops.iter().any(|v| v.as_str().is_none_or(str::is_empty)) {
            return Err(invalid("invalid stop sequence"));
        }
        result["stop_sequences"] = json!(stops);
    }
    if let Some(tools) = body.get("tools") {
        let mut converted = Vec::new();
        for tool in tools
            .as_array()
            .ok_or_else(|| invalid("tools must be an array"))?
        {
            fields(tool, &["type", "function"])?;
            let function = &tool["function"];
            fields(function, &["name", "description", "parameters"])?;
            if tool["type"] != "function"
                || !function["name"].is_string()
                || !function["parameters"].is_object()
            {
                return Err(invalid(
                    "only function tools with object schemas are supported",
                ));
            }
            let mut converted_tool =
                json!({"name":function["name"],"input_schema":function["parameters"]});
            if let Some(description) = function.get("description") {
                if !description.is_string() {
                    return Err(invalid("invalid tool description"));
                }
                converted_tool["description"] = description.clone();
            }
            converted.push(converted_tool);
        }
        result["tools"] = json!(converted);
    }
    let mut choice = match body.get("tool_choice") {
        None => json!({"type":"auto"}),
        Some(Value::String(s)) if matches!(s.as_str(), "auto" | "none" | "required") => {
            json!({"type":if s == "required" { "any" } else { s.as_str() }})
        }
        Some(value) => {
            fields(value, &["type", "function"])?;
            fields(&value["function"], &["name"])?;
            if value["type"] != "function" || !value["function"]["name"].is_string() {
                return Err(invalid("unsupported tool choice"));
            }
            json!({"type":"tool","name":value["function"]["name"]})
        }
    };
    if let Some(parallel) = body.get("parallel_tool_calls") {
        choice["disable_parallel_tool_use"] = json!(!parallel.as_bool().unwrap_or(true));
    }
    if result.get("tools").is_some() {
        result["tool_choice"] = choice;
    } else if body.get("tool_choice").is_some() || body.get("parallel_tool_calls").is_some() {
        return Err(invalid("tool options require tools"));
    }
    // user/metadata are oxsum attribution, retained on the original admitted request.
    Ok(result)
}

fn finish(reason: &Value) -> Result<&'static str, &'static str> {
    match reason.as_str() {
        Some("end_turn" | "stop_sequence") => Ok("stop"),
        Some("max_tokens") => Ok("length"),
        Some("tool_use") => Ok("tool_calls"),
        _ => Err("unsupported_anthropic_finish"),
    }
}

fn usage(value: &Value) -> Option<Value> {
    let input = value.get("input_tokens")?.as_u64()?;
    let output = value.get("output_tokens")?.as_u64()?;
    let cached = value
        .get("cache_read_input_tokens")
        .map_or(Some(0), Value::as_u64)?;
    let written = value
        .get("cache_creation_input_tokens")
        .map_or(Some(0), Value::as_u64)?;
    let prompt = input.checked_add(cached)?.checked_add(written)?;
    Some(
        json!({"prompt_tokens":prompt,"completion_tokens":output,"total_tokens":prompt.checked_add(output)?,"prompt_tokens_details":{"cached_tokens":cached}}),
    )
}

/// Translate a complete response after the raw response has been metered.
pub(super) fn response(value: &Value, model: &str) -> Result<Value, &'static str> {
    if value["type"] != "message"
        || value["id"]
            .as_str()
            .is_none_or(|id| id.is_empty() || id.len() > 200)
    {
        return Err("invalid_anthropic_message");
    }
    let mut content = String::new();
    let mut calls = Vec::new();
    for block in value["content"]
        .as_array()
        .ok_or("invalid_anthropic_content")?
    {
        match block["type"].as_str() {
            Some("text") => content.push_str(block["text"].as_str().ok_or("invalid_anthropic_text")?),
            Some("tool_use") if block["input"].is_object() && block["name"].is_string() && block["id"].is_string() => calls.push(json!({"id":block["id"],"type":"function","function":{"name":block["name"],"arguments":block["input"].to_string()}})),
            _ => return Err("unsupported_anthropic_content"),
        }
    }
    let mut message = json!({"role":"assistant","content":content});
    if !calls.is_empty() {
        message["tool_calls"] = json!(calls);
    }
    let mut reply = json!({"id":value["id"],"object":"chat.completion","created":time::OffsetDateTime::now_utc().unix_timestamp(),"model":model,"choices":[{"index":0,"message":message,"finish_reason":finish(&value["stop_reason"])?}]});
    if let Some(usage) = usage(&value["usage"]) {
        reply["usage"] = usage;
    }
    Ok(reply)
}

/// Incremental output mapping; only raw supplier events feed the accounting adapter.
pub(super) struct Stream {
    model: String,
    id: Option<String>,
    created: i64,
    block: Option<(u64, Option<usize>)>,
    next_block: u64,
    tools: usize,
    tool_arguments: String,
    initial_tool_input: bool,
    finished: bool,
    stop_reason: Option<&'static str>,
    stopped: bool,
    usage: Value,
}

impl Stream {
    pub fn new(model: &str) -> Self {
        Self {
            model: model.into(),
            id: None,
            created: time::OffsetDateTime::now_utc().unix_timestamp(),
            block: None,
            next_block: 0,
            tools: 0,
            tool_arguments: String::new(),
            initial_tool_input: false,
            finished: false,
            stop_reason: None,
            stopped: false,
            usage: json!({}),
        }
    }

    fn chunk(&self, delta: Value, finish: Option<&str>) -> Value {
        json!({"id":self.id,"object":"chat.completion.chunk","created":self.created,"model":self.model,"choices":[{"index":0,"delta":delta,"finish_reason":finish}]})
    }

    /// Validate event order and preserve incremental text and tool argument fragments.
    pub fn event(&mut self, raw: &[u8]) -> Result<Bytes, &'static str> {
        let text = std::str::from_utf8(raw).map_err(|_| "invalid_anthropic_utf8")?;
        let data = text
            .lines()
            .filter_map(|line| line.strip_prefix("data:").map(str::trim))
            .collect::<Vec<_>>()
            .join("\n");
        if data.is_empty() {
            return Ok(Bytes::new());
        }
        let value: Value = serde_json::from_str(&data).map_err(|_| "invalid_anthropic_json")?;
        if self.stopped {
            return Err("anthropic_event_after_stop");
        }
        let kind = value["type"].as_str().ok_or("invalid_anthropic_event")?;
        if kind == "ping" {
            return Ok(Bytes::new());
        }
        if kind == "error" {
            return Err("anthropic_stream_error");
        }
        if kind != "message_start" && self.id.is_none() {
            return Err("missing_anthropic_start");
        }
        let reply = match kind {
            "message_start" => {
                let message = &value["message"];
                if self.id.is_some()
                    || message["role"] != "assistant"
                    || message["type"] != "message"
                {
                    return Err("invalid_anthropic_start");
                }
                self.id = Some(
                    message["id"]
                        .as_str()
                        .filter(|s| !s.is_empty() && s.len() <= 200)
                        .ok_or("invalid_anthropic_id")?
                        .into(),
                );
                self.usage = message["usage"]
                    .as_object()
                    .map_or_else(|| json!({}), |v| json!(v));
                self.chunk(json!({"role":"assistant","content":""}), None)
            }
            "content_block_start" => {
                let index = value["index"].as_u64().ok_or("invalid_anthropic_index")?;
                if self.finished || self.block.is_some() || index != self.next_block || index >= 128
                {
                    return Err("invalid_anthropic_block_order");
                }
                self.next_block += 1;
                let block = &value["content_block"];
                match block["type"].as_str() {
                    Some("text") => {
                        self.block = Some((index, None));
                        self.chunk(json!({"content":block["text"].as_str().ok_or("invalid_anthropic_text")?}), None)
                    }
                    Some("tool_use")
                        if block["input"].is_object()
                            && block["name"].is_string()
                            && block["id"].is_string() =>
                    {
                        let tool = self.tools;
                        self.tools += 1;
                        self.block = Some((index, Some(tool)));
                        let args = if block["input"] == json!({}) {
                            String::new()
                        } else {
                            block["input"].to_string()
                        };
                        self.tool_arguments = args.clone();
                        self.initial_tool_input = !args.is_empty();
                        self.chunk(json!({"tool_calls":[{"index":tool,"id":block["id"],"type":"function","function":{"name":block["name"],"arguments":args}}]}), None)
                    }
                    _ => return Err("unsupported_anthropic_block"),
                }
            }
            "content_block_delta" => {
                let (index, tool) = self.block.ok_or("anthropic_delta_without_block")?;
                if value["index"].as_u64() != Some(index) {
                    return Err("invalid_anthropic_index");
                }
                let delta = &value["delta"];
                match (tool, delta["type"].as_str()) {
                    (None, Some("text_delta")) => self.chunk(
                        json!({"content":delta["text"].as_str().ok_or("invalid_anthropic_text")?}),
                        None,
                    ),
                    (Some(tool), Some("input_json_delta")) => {
                        let fragment = delta["partial_json"]
                            .as_str()
                            .ok_or("invalid_anthropic_tool_delta")?;
                        if self.initial_tool_input
                            || self.tool_arguments.len() + fragment.len() > 256 * 1024
                        {
                            return Err("invalid_anthropic_tool_arguments");
                        }
                        self.tool_arguments.push_str(fragment);
                        self.chunk(json!({"tool_calls":[{"index":tool,"function":{"arguments":fragment}}]}), None)
                    }
                    _ => return Err("unsupported_anthropic_delta"),
                }
            }
            "content_block_stop" => {
                let (index, tool) = self.block.take().ok_or("anthropic_stop_without_block")?;
                if value["index"].as_u64() != Some(index) {
                    return Err("invalid_anthropic_index");
                }
                if let Some(tool) = tool {
                    if self.tool_arguments.is_empty() {
                        return Ok(format!("data: {}\n\n", self.chunk(json!({"tool_calls":[{"index":tool,"function":{"arguments":"{}"}}]}), None)).into());
                    }
                    if !serde_json::from_str::<Value>(&self.tool_arguments)
                        .is_ok_and(|v| v.is_object())
                    {
                        return Err("invalid_anthropic_tool_arguments");
                    }
                }
                return Ok(Bytes::new());
            }
            "message_delta" => {
                if self.block.is_some() {
                    return Err("invalid_anthropic_finish_order");
                }
                self.finished = true;
                if let Some(fields) = value["usage"].as_object() {
                    for (key, value) in fields {
                        self.usage[key] = value.clone();
                    }
                }
                if value["delta"]["stop_reason"].is_null() {
                    return Ok(Bytes::new());
                }
                let reason = finish(&value["delta"]["stop_reason"])?;
                if let Some(previous) = self.stop_reason {
                    if previous != reason {
                        return Err("conflicting_anthropic_stop_reason");
                    }
                    return Ok(Bytes::new());
                }
                self.stop_reason = Some(reason);
                self.chunk(json!({}), Some(reason))
            }
            "message_stop" => {
                if self.stop_reason.is_none() || self.block.is_some() {
                    return Err("anthropic_stop_without_finish");
                }
                self.stopped = true;
                let mut bytes = String::new();
                if let Some(usage) = usage(&self.usage) {
                    bytes.push_str(&format!("data: {}\n\n", json!({"id":self.id,"object":"chat.completion.chunk","created":self.created,"model":self.model,"choices":[],"usage":usage})));
                }
                bytes.push_str("data: [DONE]\n\n");
                return Ok(bytes.into());
            }
            _ => return Err("unsupported_anthropic_event"),
        };
        Ok(format!("data: {reply}\n\n").into())
    }

    pub fn complete(&self) -> bool {
        self.stopped
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn tools_system_and_results_preserve_meaning_and_reject_unknown_options() {
        let body = json!({"model":"supplier","max_tokens":25,"stream":true,"stream_options":{"include_usage":true},"messages":[
            {"role":"system","content":"Rules"},
            {"role":"user","content":[{"type":"text","text":"Weather"}]},
            {"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"weather","arguments":"{\"city\":\"Paris\"}"}}]},
            {"role":"tool","tool_call_id":"call_1","content":"Sunny"}
        ],"tools":[{"type":"function","function":{"name":"weather","description":"Look up weather","parameters":{"type":"object"}}}],"tool_choice":"required","parallel_tool_calls":false,"stop":["stop here"]});
        let converted = request(&body).unwrap();
        assert_eq!(converted["system"][0]["text"], "Rules");
        assert_eq!(
            converted["messages"][1]["content"][0]["input"]["city"],
            "Paris"
        );
        assert_eq!(
            converted["messages"][2]["content"][0]["tool_use_id"],
            "call_1"
        );
        assert_eq!(
            converted["tool_choice"],
            json!({"type":"any","disable_parallel_tool_use":true})
        );
        assert!(converted.get("stream_options").is_none());
        for (name, value) in [
            ("response_format", json!({"type":"json_object"})),
            ("logprobs", json!(false)),
            ("temperature", json!(1.5)),
            ("n", json!(2)),
            ("parallel_tool_calls", json!("true")),
        ] {
            let mut changed = body.clone();
            changed[name] = value;
            assert!(request(&changed).is_err(), "{name}");
        }
        let mut invalid = body.clone();
        invalid["messages"][3]["tool_call_id"] = json!("unknown");
        assert!(request(&invalid).is_err());
        let mut strict = body;
        strict["tools"][0]["function"]["strict"] = json!(true);
        assert!(request(&strict).is_err());
    }

    #[test]
    fn stream_orders_tools_usage_and_terminal_without_interpreting_partial_json() {
        let mut stream = Stream::new("public-model");
        let events = [
            json!({"type":"message_start","message":{"type":"message","role":"assistant","id":"msg_x","content":[],"usage":{"input_tokens":5,"output_tokens":0,"cache_read_input_tokens":2}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"tool_x","name":"weather","input":{}}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"city\":"}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"北京\"}"}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"message_delta","delta":{},"usage":{"output_tokens":2}}),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":3}}),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":3}}),
            json!({"type":"message_stop"}),
        ];
        let mut output = String::new();
        for event in events {
            output.push_str(
                std::str::from_utf8(
                    &stream
                        .event(
                            format!(
                                "event: {}\r\ndata: {event}\r\n\r\n",
                                event["type"].as_str().unwrap()
                            )
                            .as_bytes(),
                        )
                        .unwrap(),
                )
                .unwrap(),
            );
        }
        assert!(output.contains("北京"));
        assert!(output.contains("\"prompt_tokens\":7"));
        assert!(output.contains("\"completion_tokens\":3"));
        assert!(output.contains("\"model\":\"public-model\""));
        assert_eq!(output.matches("[DONE]").count(), 1);
        assert!(stream.complete());
        assert!(
            Stream::new("x")
                .event(b"data: {\"type\":\"message_stop\"}\n\n")
                .is_err()
        );
    }

    #[test]
    fn whole_response_maps_cache_totals_and_refuses_unknown_stop_and_content() {
        let mut raw = json!({"type":"message","id":"msg_1","content":[{"type":"text","text":"hello"}],"stop_reason":"max_tokens","usage":{"input_tokens":2,"output_tokens":3,"cache_creation_input_tokens":4,"cache_read_input_tokens":5}});
        let converted = response(&raw, "public").unwrap();
        assert_eq!(converted["choices"][0]["finish_reason"], "length");
        assert_eq!(converted["usage"]["prompt_tokens"], 11);
        raw["content"][0]["type"] = json!("thinking");
        assert!(response(&raw, "public").is_err());
        raw["content"][0]["type"] = json!("text");
        raw["stop_reason"] = json!("pause_turn");
        assert!(response(&raw, "public").is_err());
    }
}
