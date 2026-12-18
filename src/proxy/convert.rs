//! 协议转换：下游 OpenAI Chat / Responses / Anthropic Messages 请求 → Codex responses 请求；
//! 上游 SSE 事件 → 下游流式/非流式响应。全部为纯函数/内存状态，便于单测。

use super::catalog;
use crate::core::secret;
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Downstream {
    Chat,
    Anthropic,
    Responses,
}

#[derive(Clone, Debug)]
pub(crate) struct ApiError {
    pub status: u16,
    pub message: String,
}

impl ApiError {
    pub(crate) fn bad(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            message: message.into(),
        }
    }
    pub(crate) fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}

fn options(body: &Value) -> Result<(String, String), ApiError> {
    let effort = catalog::reasoning_effort(body).map_err(ApiError::bad)?;
    let tier = catalog::service_tier(body).map_err(ApiError::bad)?;
    Ok((effort, tier))
}

fn part_type(role: &str) -> &'static str {
    if role == "assistant" {
        "output_text"
    } else {
        "input_text"
    }
}

fn message_item(role: &str, texts: Vec<String>) -> Option<Value> {
    if texts.is_empty() {
        return None;
    }
    let content: Vec<Value> = texts
        .into_iter()
        .map(|text| json!({"type": part_type(role), "text": text}))
        .collect();
    Some(json!({"type": "message", "role": role, "content": content}))
}

fn content_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Array(parts) => {
            let mut joined = String::new();
            for part in parts {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    joined.push_str(text);
                }
            }
            Some(joined)
        }
        _ => None,
    }
}

fn finish_payload(mut payload: Value, model: &str, effort: &str, tier: &str) -> Value {
    payload["model"] = json!(model);
    payload["stream"] = json!(true);
    payload["store"] = json!(false);
    payload["reasoning"] = json!({"effort": effort, "summary": "auto"});
    payload["service_tier"] = json!(tier);
    payload["include"] = json!(["reasoning.encrypted_content"]);
    payload
}

pub(crate) fn chat_to_responses(body: &Value) -> Result<Value, ApiError> {
    let (effort, tier) = options(body)?;
    let model = catalog::normalize_model(body.get("model").and_then(Value::as_str));
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty())
        .ok_or_else(|| ApiError::bad("messages 不能为空。"))?;
    let mut input = Vec::new();
    for message in messages {
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user");
        if role == "tool" {
            let call_id = message
                .get("tool_call_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let output =
                content_text(message.get("content").unwrap_or(&Value::Null)).unwrap_or_default();
            input.push(
                json!({"type": "function_call_output", "call_id": call_id, "output": output}),
            );
            continue;
        }
        let texts = match message.get("content") {
            Some(Value::String(text)) => vec![text.clone()],
            Some(Value::Array(parts)) => {
                let mut texts = Vec::new();
                for part in parts {
                    let kind = part.get("type").and_then(Value::as_str).unwrap_or("text");
                    if kind == "text" || kind == "input_text" || kind == "output_text" {
                        if let Some(text) = part.get("text").and_then(Value::as_str) {
                            texts.push(text.to_owned());
                        }
                    } else {
                        return Err(ApiError::bad("目前只支持文本内容。"));
                    }
                }
                texts
            }
            _ => Vec::new(),
        };
        if let Some(item) = message_item(role, texts) {
            input.push(item);
        }
        if role == "assistant"
            && let Some(calls) = message.get("tool_calls").and_then(Value::as_array)
        {
            for call in calls {
                let function = call.get("function").unwrap_or(&Value::Null);
                let arguments = function
                    .get("arguments")
                    .and_then(Value::as_str)
                    .unwrap_or("{}");
                input.push(json!({
                    "type": "function_call",
                    "call_id": call.get("id").and_then(Value::as_str).unwrap_or_default(),
                    "name": function.get("name").and_then(Value::as_str).unwrap_or_default(),
                    "arguments": arguments,
                }));
            }
        }
    }
    if input.is_empty() {
        return Err(ApiError::bad("messages 没有可用的文本内容。"));
    }
    let mut payload = json!({"input": input});
    if let Some(tools) = body
        .get("tools")
        .and_then(Value::as_array)
        .filter(|t| !t.is_empty())
    {
        let mapped: Vec<Value> = tools
            .iter()
            .map(|tool| {
                if let Some(function) = tool.get("function").filter(|v| v.is_object()) {
                    let mut out = json!({
                        "type": "function",
                        "name": function.get("name").and_then(Value::as_str).unwrap_or_default(),
                        "parameters": function.get("parameters").cloned().unwrap_or(json!({"type": "object", "properties": {}})),
                    });
                    if let Some(description) = function.get("description").and_then(Value::as_str) {
                        out["description"] = json!(description);
                    }
                    out
                } else {
                    tool.clone()
                }
            })
            .collect();
        payload["tools"] = json!(mapped);
        if let Some(choice) = body.get("tool_choice") {
            let mapped =
                if let Some(name) = choice.pointer("/function/name").and_then(Value::as_str) {
                    json!({"type": "function", "name": name})
                } else {
                    choice.clone()
                };
            payload["tool_choice"] = mapped;
        }
    }
    for key in ["temperature", "top_p"] {
        if let Some(value) = body.get(key).filter(|v| v.is_number()) {
            payload[key] = value.clone();
        }
    }
    Ok(finish_payload(payload, &model, &effort, &tier))
}

pub(crate) fn anthropic_to_responses(body: &Value) -> Result<Value, ApiError> {
    let (mut effort, tier) = options(body)?;
    let explicit_effort = body.get("reasoning_effort").is_some()
        || body.pointer("/reasoning/effort").is_some()
        || body.pointer("/output_config/effort").is_some();
    if !explicit_effort && body.pointer("/thinking/type").and_then(Value::as_str) == Some("enabled")
    {
        effort = "high".into();
    }
    let model = catalog::normalize_model(body.get("model").and_then(Value::as_str));
    let mut input = Vec::new();
    if let Some(system) = body.get("system") {
        let text = content_text(system).unwrap_or_default();
        if !text.is_empty()
            && let Some(item) = message_item("system", vec![text])
        {
            input.push(item);
        }
    }
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty())
        .ok_or_else(|| ApiError::bad("messages 不能为空。"))?;
    for message in messages {
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user");
        match message.get("content") {
            Some(Value::String(text)) => {
                if let Some(item) = message_item(role, vec![text.clone()]) {
                    input.push(item);
                }
            }
            Some(Value::Array(blocks)) => {
                let mut texts = Vec::new();
                let mut tool_items = Vec::new();
                for block in blocks {
                    match block.get("type").and_then(Value::as_str).unwrap_or("text") {
                        "text" => {
                            if let Some(text) = block.get("text").and_then(Value::as_str) {
                                texts.push(text.to_owned());
                            }
                        }
                        "tool_use" => tool_items.push(json!({
                            "type": "function_call",
                            "call_id": block.get("id").and_then(Value::as_str).unwrap_or_default(),
                            "name": block.get("name").and_then(Value::as_str).unwrap_or_default(),
                            "arguments": block.get("input").map(Value::to_string).unwrap_or_else(|| "{}".into()),
                        })),
                        "tool_result" => tool_items.push(json!({
                            "type": "function_call_output",
                            "call_id": block.get("tool_use_id").and_then(Value::as_str).unwrap_or_default(),
                            "output": content_text(block.get("content").unwrap_or(&Value::Null)).unwrap_or_default(),
                        })),
                        "thinking" | "redacted_thinking" => {}
                        _ => return Err(ApiError::bad("目前只支持文本与工具块。")),
                    }
                }
                if let Some(item) = message_item(role, texts) {
                    input.push(item);
                }
                input.extend(tool_items);
            }
            _ => {}
        }
    }
    if input.is_empty() {
        return Err(ApiError::bad("messages 没有可用的内容。"));
    }
    let mut payload = json!({"input": input});
    if let Some(tools) = body
        .get("tools")
        .and_then(Value::as_array)
        .filter(|t| !t.is_empty())
    {
        let mapped: Vec<Value> = tools
            .iter()
            .map(|tool| {
                let mut out = json!({
                    "type": "function",
                    "name": tool.get("name").and_then(Value::as_str).unwrap_or_default(),
                    "parameters": tool.get("input_schema").cloned().unwrap_or(json!({"type": "object", "properties": {}})),
                });
                if let Some(description) = tool.get("description").and_then(Value::as_str) {
                    out["description"] = json!(description);
                }
                out
            })
            .collect();
        payload["tools"] = json!(mapped);
        if let Some(choice) = body.get("tool_choice") {
            let mapped = match choice.get("type").and_then(Value::as_str) {
                Some("auto") => json!("auto"),
                Some("any") => json!("required"),
                Some("none") => json!("none"),
                Some("tool") => json!({
                    "type": "function",
                    "name": choice.get("name").and_then(Value::as_str).unwrap_or_default()
                }),
                _ => choice.clone(),
            };
            payload["tool_choice"] = mapped;
        }
    }
    for key in ["temperature", "top_p"] {
        if let Some(value) = body.get(key).filter(|v| v.is_number()) {
            payload[key] = value.clone();
        }
    }
    Ok(finish_payload(payload, &model, &effort, &tier))
}

pub(crate) fn responses_body(body: &Value) -> Result<Value, ApiError> {
    if !body.is_object() {
        return Err(ApiError::bad("请求体必须是 JSON 对象。"));
    }
    let (effort, tier) = options(body)?;
    let model = catalog::normalize_model(body.get("model").and_then(Value::as_str));
    let mut payload = body.clone();
    if let Some(object) = payload.as_object_mut() {
        object.remove("reasoning_effort");
        object.remove("max_tokens");
        object.remove("max_completion_tokens");
    }
    if payload.get("reasoning").is_none() {
        payload["reasoning"] = json!({"effort": effort, "summary": "auto"});
    } else {
        payload["reasoning"]["effort"] = json!(effort);
        if payload["reasoning"].get("summary").is_none() {
            payload["reasoning"]["summary"] = json!("auto");
        }
    }
    if payload.get("input").is_none() && payload.get("instructions").is_none() {
        return Err(ApiError::bad("input 不能为空。"));
    }
    Ok(finish_payload(payload, &model, &effort, &tier))
}

pub(crate) fn wants_stream(body: &Value) -> bool {
    body.get("stream").and_then(Value::as_bool).unwrap_or(false)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SseEvent {
    pub name: String,
    pub data: String,
}

#[derive(Default)]
pub(crate) struct SseParser {
    pending: Vec<u8>,
    event: String,
    data: Vec<String>,
}

impl SseParser {
    fn complete(&mut self) -> Option<SseEvent> {
        if self.event.is_empty() && self.data.is_empty() {
            return None;
        }
        let name = std::mem::take(&mut self.event);
        let data = std::mem::take(&mut self.data).join("\n");
        let name = if name.is_empty() {
            serde_json::from_str::<Value>(&data)
                .ok()
                .and_then(|v| v.get("type").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_default()
        } else {
            name
        };
        Some(SseEvent { name, data })
    }

    fn line(&mut self, raw: &[u8]) -> Option<SseEvent> {
        let text = String::from_utf8_lossy(raw);
        let line = text.trim_end_matches('\r');
        if line.is_empty() {
            return self.complete();
        }
        if line.starts_with(':') {
            return None;
        }
        if let Some(name) = line.strip_prefix("event:") {
            self.event = name.trim().to_owned();
        } else if let Some(data) = line.strip_prefix("data:") {
            self.data.push(data.trim_start().to_owned());
        }
        None
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        self.pending.extend_from_slice(bytes);
        let mut events = Vec::new();
        while let Some(position) = self.pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=position).collect();
            if let Some(event) = self.line(&line[..line.len() - 1]) {
                events.push(event);
            }
        }
        events
    }

    pub(crate) fn finish(&mut self) -> Option<SseEvent> {
        if !self.pending.is_empty() {
            let line = std::mem::take(&mut self.pending);
            if let Some(event) = self.line(&line) {
                return Some(event);
            }
        }
        self.complete()
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Completed {
    pub text: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub raw: Option<Value>,
}

fn extract_completed(response: &Value) -> Completed {
    let mut text = String::new();
    if let Some(output) = response.get("output").and_then(Value::as_array) {
        for item in output {
            if item.get("type").and_then(Value::as_str) == Some("message")
                && let Some(content) = item.get("content").and_then(Value::as_array)
            {
                for part in content {
                    if let Some(piece) = part.get("text").and_then(Value::as_str) {
                        text.push_str(piece);
                    }
                }
            }
        }
    }
    let usage = response.get("usage").unwrap_or(&Value::Null);
    let input_tokens = usage
        .get("input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output_tokens = usage
        .get("output_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Completed {
        text,
        input_tokens,
        output_tokens,
        raw: Some(response.clone()),
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn random_id(prefix: &str) -> String {
    let suffix = secret::random_hex(12).unwrap_or_else(|_| format!("{:x}", now_secs()));
    format!("{prefix}{suffix}")
}

pub(crate) fn error_body(kind: Downstream, message: &str) -> String {
    match kind {
        Downstream::Anthropic => json!({
            "type": "error",
            "error": {"type": "invalid_request_error", "message": message}
        })
        .to_string(),
        _ => json!({"error": {"message": message, "type": "invalid_request_error"}}).to_string(),
    }
}

fn sse_named(name: &str, data: &Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

pub(crate) struct Translator {
    pub kind: Downstream,
    pub model: String,
    pub stream: bool,
    id: String,
    created: u64,
    text: String,
    input_tokens: u64,
    output_tokens: u64,
    anthropic_block: bool,
    pub completed: Option<Completed>,
    pub failed: Option<String>,
}

impl Translator {
    pub(crate) fn new(kind: Downstream, model: &str, stream: bool) -> Self {
        let prefix = match kind {
            Downstream::Chat => "chatcmpl-",
            Downstream::Anthropic => "msg_",
            Downstream::Responses => "resp_",
        };
        Self {
            kind,
            model: model.to_owned(),
            stream,
            id: random_id(prefix),
            created: now_secs(),
            text: String::new(),
            input_tokens: 0,
            output_tokens: 0,
            anthropic_block: false,
            completed: None,
            failed: None,
        }
    }

    /// Anthropic 流式需要在回复前先发 message_start。
    pub(crate) fn start_stream(&mut self) -> String {
        if !(self.stream && self.kind == Downstream::Anthropic) {
            return String::new();
        }
        sse_named(
            "message_start",
            &json!({
                "type": "message_start",
                "message": {
                    "id": self.id, "type": "message", "role": "assistant",
                    "model": self.model, "content": [], "stop_reason": null,
                    "stop_sequence": null, "usage": {"input_tokens": 0, "output_tokens": 0}
                }
            }),
        )
    }

    fn chat_chunk(&self, content: &str, finish: Option<&str>) -> String {
        let delta = if content.is_empty() && finish.is_some() {
            json!({})
        } else {
            json!({"content": content})
        };
        format!(
            "data: {}\n\n",
            json!({
                "id": self.id, "object": "chat.completion.chunk",
                "created": self.created, "model": self.model,
                "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]
            })
        )
    }

    fn ensure_anthropic_block(&mut self) -> String {
        if self.anthropic_block {
            return String::new();
        }
        self.anthropic_block = true;
        sse_named(
            "content_block_start",
            &json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        )
    }

    pub(crate) fn on_event(&mut self, event: &SseEvent) -> String {
        let name = event.name.as_str();
        match name {
            "response.output_text.delta" => {
                let Ok(data) = serde_json::from_str::<Value>(&event.data) else {
                    return String::new();
                };
                let Some(delta) = data.get("delta").and_then(Value::as_str) else {
                    return String::new();
                };
                self.text.push_str(delta);
                if !self.stream {
                    return String::new();
                }
                match self.kind {
                    Downstream::Chat => self.chat_chunk(delta, None),
                    Downstream::Anthropic => {
                        let start = self.ensure_anthropic_block();
                        let delta_event = sse_named(
                            "content_block_delta",
                            &json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": delta}}),
                        );
                        format!("{start}{delta_event}")
                    }
                    Downstream::Responses => String::new(),
                }
            }
            "response.output_text.done" => {
                if self.text.is_empty()
                    && let Ok(data) = serde_json::from_str::<Value>(&event.data)
                    && let Some(text) = data.get("text").and_then(Value::as_str)
                {
                    let fake = SseEvent {
                        name: "response.output_text.delta".into(),
                        data: json!({"delta": text}).to_string(),
                    };
                    return self.on_event(&fake);
                }
                String::new()
            }
            "response.completed" | "response.done" => {
                let Ok(data) = serde_json::from_str::<Value>(&event.data) else {
                    return String::new();
                };
                let Some(mut completed) = data.get("response").map(extract_completed) else {
                    self.failed = Some("上游完成事件缺少响应对象。".into());
                    return String::new();
                };
                if completed.text.is_empty() {
                    completed.text = self.text.clone();
                }
                self.input_tokens = completed.input_tokens;
                self.output_tokens = completed.output_tokens;
                if self.text.is_empty() {
                    self.text = completed.text.clone();
                }
                self.completed = Some(completed);
                if !self.stream {
                    return String::new();
                }
                match self.kind {
                    Downstream::Chat => format!(
                        "{}{}",
                        self.chat_chunk("", Some("stop")),
                        "data: [DONE]\n\n"
                    ),
                    Downstream::Anthropic => {
                        let start = self.ensure_anthropic_block();
                        let stop = sse_named(
                            "content_block_stop",
                            &json!({"type": "content_block_stop", "index": 0}),
                        );
                        let delta = sse_named(
                            "message_delta",
                            &json!({
                                "type": "message_delta",
                                "delta": {"stop_reason": "end_turn", "stop_sequence": null},
                                "usage": {"output_tokens": self.output_tokens}
                            }),
                        );
                        let end = sse_named("message_stop", &json!({"type": "message_stop"}));
                        format!("{start}{stop}{delta}{end}")
                    }
                    Downstream::Responses => String::new(),
                }
            }
            "response.failed" | "response.incomplete" | "error" => {
                self.failed = Some("上游未能完成回复。".into());
                if self.stream && self.kind == Downstream::Anthropic {
                    return sse_named(
                        "error",
                        &json!({"type": "error", "error": {"type": "api_error", "message": "上游未能完成回复。"}}),
                    );
                }
                String::new()
            }
            _ => String::new(),
        }
    }

    pub(crate) fn finish_non_stream(&mut self) -> Result<String, ApiError> {
        if let Some(failed) = &self.failed {
            return Err(ApiError::new(502, failed.clone()));
        }
        let text = self
            .completed
            .as_ref()
            .map(|c| c.text.clone())
            .unwrap_or_else(|| self.text.clone());
        if self.completed.is_none() && text.is_empty() {
            return Err(ApiError::new(502, "上游没有返回完整的回复。"));
        }
        Ok(match self.kind {
            Downstream::Chat => json!({
                "id": self.id, "object": "chat.completion",
                "created": self.created, "model": self.model,
                "choices": [{
                    "index": 0,
                    "message": {"role": "assistant", "content": text},
                    "finish_reason": "stop"
                }],
                "usage": {
                    "prompt_tokens": self.input_tokens,
                    "completion_tokens": self.output_tokens,
                    "total_tokens": self.input_tokens + self.output_tokens
                }
            })
            .to_string(),
            Downstream::Anthropic => json!({
                "id": self.id, "type": "message", "role": "assistant",
                "model": self.model,
                "content": [{"type": "text", "text": text}],
                "stop_reason": "end_turn", "stop_sequence": null,
                "usage": {"input_tokens": self.input_tokens, "output_tokens": self.output_tokens}
            })
            .to_string(),
            Downstream::Responses => self
                .completed
                .as_ref()
                .and_then(|c| c.raw.as_ref())
                .map(Value::to_string)
                .unwrap_or_else(|| {
                    json!({"error": {"message": "上游未返回响应对象。"}}).to_string()
                }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_request_maps_messages_tools_and_options() {
        let body = json!({
            "model": "gpt-6-sol",
            "reasoning_effort": "ultra",
            "service_tier": "fast",
            "messages": [
                {"role": "system", "content": "be brief"},
                {"role": "user", "content": [{"type": "text", "text": "hi"}]},
                {"role": "assistant", "content": "ok", "tool_calls": [{"id": "call-1", "function": {"name": "f", "arguments": "{}"}}]},
                {"role": "tool", "tool_call_id": "call-1", "content": "result"}
            ],
            "tools": [{"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}}],
            "tool_choice": {"type": "function", "function": {"name": "f"}},
            "max_tokens": 100
        });
        let payload = chat_to_responses(&body).unwrap();
        assert_eq!(payload["model"], "gpt-6-sol");
        assert_eq!(payload["stream"], true);
        assert_eq!(payload["store"], false);
        assert_eq!(payload["reasoning"]["effort"], "max");
        assert_eq!(payload["service_tier"], "priority");
        assert!(payload.get("max_output_tokens").is_none());
        assert_eq!(payload["input"].as_array().unwrap().len(), 5);
        assert_eq!(payload["tools"][0]["name"], "f");
        assert_eq!(payload["tool_choice"]["name"], "f");
        assert!(chat_to_responses(&json!({"messages": []})).is_err());
        assert!(chat_to_responses(&json!({"reasoning_effort": "turbo", "messages": [{"role": "user", "content": "x"}]})).is_err());
    }

    #[test]
    fn anthropic_request_maps_system_tool_blocks_and_ignores_max_tokens() {
        let body = json!({
            "model": "gpt-5.6",
            "system": [{"type": "text", "text": "rules"}],
            "messages": [
                {"role": "user", "content": "hello"},
                {"role": "assistant", "content": [{"type": "text", "text": "calling"}, {"type": "tool_use", "id": "tool-1", "name": "lookup", "input": {"q": 1}}]},
                {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "tool-1", "content": [{"type": "text", "text": "answer"}]}]}
            ],
            "tools": [{"name": "lookup", "input_schema": {"type": "object"}}],
            "tool_choice": {"type": "tool", "name": "lookup"},
            "thinking": {"type": "enabled"},
            "max_tokens": 1024,
            "stream": true
        });
        let payload = anthropic_to_responses(&body).unwrap();
        assert_eq!(payload["model"], "gpt-5.6-sol");
        assert_eq!(payload["reasoning"]["effort"], "high");
        assert!(payload.get("max_tokens").is_none());
        let input = payload["input"].as_array().unwrap();
        assert_eq!(input[0]["role"], "system");
        assert!(
            input
                .iter()
                .any(|item| item["type"] == "function_call" && item["call_id"] == "tool-1")
        );
        assert!(
            input
                .iter()
                .any(|item| item["type"] == "function_call_output" && item["output"] == "answer")
        );
        assert_eq!(payload["tools"][0]["name"], "lookup");
        assert_eq!(payload["tool_choice"]["name"], "lookup");
        assert!(anthropic_to_responses(&json!({"messages": []})).is_err());
    }

    #[test]
    fn sse_parser_handles_split_chunks_and_translator_builds_responses() {
        let raw = b"event: response.output_text.delta\ndata: {\"delta\":\"\xe4\xbd\xa0\"}\n\nevent: response.completed\ndata: {\"response\":{\"id\":\"resp-1\",\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"ok\"}]}],\"usage\":{\"input_tokens\":12,\"output_tokens\":3}}}\n\n";
        let mut parser = SseParser::default();
        let mut events = Vec::new();
        for chunk in raw.chunks(7) {
            events.extend(parser.push(chunk));
        }
        if let Some(event) = parser.finish() {
            events.push(event);
        }
        assert_eq!(events.len(), 2);
        let mut translator = Translator::new(Downstream::Chat, "gpt-5.6-sol", true);
        let mut out = String::new();
        for event in &events {
            out.push_str(&translator.on_event(event));
        }
        assert!(out.contains("\"content\":\"你\""));
        assert!(out.contains("\"finish_reason\":\"stop\""));
        assert!(out.ends_with("data: [DONE]\n\n"));
        let completed = translator.completed.as_ref().unwrap();
        assert_eq!((completed.input_tokens, completed.output_tokens), (12, 3));

        let mut non_stream = Translator::new(Downstream::Anthropic, "gpt-5.6-sol", false);
        for event in &events {
            non_stream.on_event(event);
        }
        let body: Value = serde_json::from_str(&non_stream.finish_non_stream().unwrap()).unwrap();
        assert_eq!(body["type"], "message");
        assert_eq!(body["content"][0]["text"], "ok");
        assert_eq!(body["usage"]["input_tokens"], 12);

        let mut responses = Translator::new(Downstream::Responses, "gpt-5.6-sol", false);
        for event in &events {
            responses.on_event(event);
        }
        let body: Value = serde_json::from_str(&responses.finish_non_stream().unwrap()).unwrap();
        assert_eq!(body["id"], "resp-1");
    }

    #[test]
    fn responses_body_normalizes_model_and_keeps_input() {
        let payload = responses_body(&json!({"model": "gpt-6.1", "input": "hi", "max_tokens": 5, "service_tier": "standard"})).unwrap();
        assert_eq!(payload["model"], "gpt-6.1-sol");
        assert_eq!(payload["service_tier"], "default");
        assert!(payload.get("max_tokens").is_none());
        assert_eq!(payload["input"], "hi");
        assert!(responses_body(&json!({"model": "gpt-5.6-sol"})).is_err());
    }
}
