//! 协议转换：下游 OpenAI Chat / Responses / Anthropic Messages 请求 → Codex responses 请求；
//! 上游 SSE 事件 → 下游流式/非流式响应。全部为纯函数/内存状态，便于单测。

use super::{catalog, discovery};
use crate::core::secret;
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

/// OpenAI 兼容客户端常带、但 Codex Responses 上游会以 HTTP 400 拒绝的字段。
/// 多轮对话的 `messages`、`max_tokens` 等由各转换器映射或丢弃；这里清掉直接透传时残留的。
const UNSUPPORTED_RESPONSES_FIELDS: &[&str] = &[
    "max_tokens",
    "max_completion_tokens",
    "max_output_tokens",
    "metadata",
    "prompt_cache_retention",
    "reasoning_effort",
    "temperature",
    "top_p",
    "presence_penalty",
    "frequency_penalty",
    "logprobs",
    "top_logprobs",
    "n",
    "stop",
    "stream_options",
    "seed",
    "logit_bias",
];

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

fn content_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Array(parts) => {
            let joined = parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n");
            Some(joined)
        }
        Value::Null => None,
        other => Some(other.to_string()),
    }
}

fn stringify_json_field(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// Chat Completions 内容部件 → Responses 内容部件：文本、用户侧图片与文件；
/// 未知部件忽略（与参考实现一致），不因客户端新增块类型整单 400。
fn chat_content_parts(role: &str, content: &Value, parts: &mut Vec<Value>) {
    let text_type = part_type(role);
    match content {
        Value::String(text) => {
            if !text.is_empty() {
                parts.push(json!({"type": text_type, "text": text}));
            }
        }
        Value::Array(items) => {
            for item in items {
                let Some(object) = item.as_object() else {
                    continue;
                };
                match object.get("type").and_then(Value::as_str).unwrap_or("text") {
                    "text" | "input_text" | "output_text" => {
                        if let Some(text) = object.get("text").and_then(Value::as_str) {
                            parts.push(json!({"type": text_type, "text": text}));
                        }
                    }
                    "input_image" => {
                        if role != "assistant" {
                            let url = object.get("image_url").and_then(|image| {
                                image
                                    .as_str()
                                    .or_else(|| image.get("url").and_then(Value::as_str))
                            });
                            if let Some(url) = url {
                                let mut part = json!({"type": "input_image", "image_url": url});
                                if let Some(detail) =
                                    object.get("detail").filter(|value| value.is_string())
                                {
                                    part["detail"] = detail.clone();
                                }
                                parts.push(part);
                            }
                        }
                    }
                    "image_url" if role != "assistant" => {
                        let url = object.get("image_url").and_then(|image| {
                            image
                                .as_str()
                                .or_else(|| image.get("url").and_then(Value::as_str))
                        });
                        if let Some(url) = url {
                            parts.push(json!({"type": "input_image", "image_url": url}));
                        }
                    }
                    "file" if role != "assistant" => {
                        let Some(file) = object.get("file").and_then(Value::as_object) else {
                            continue;
                        };
                        let mut part = serde_json::Map::new();
                        part.insert("type".into(), json!("input_file"));
                        for key in ["file_data", "file_id", "filename"] {
                            if let Some(value) = file.get(key).and_then(Value::as_str) {
                                part.insert(key.into(), json!(value));
                            }
                        }
                        parts.push(Value::Object(part));
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// `response_format` → Responses `text.format`，避免只改文本回复格式的客户端丢失 JSON 模式。
fn map_response_format(payload: &mut Value, response_format: &Value) {
    let Some(format_type) = response_format.get("type").and_then(Value::as_str) else {
        return;
    };
    let mut format = serde_json::Map::new();
    match format_type {
        "text" => {
            format.insert("type".into(), json!("text"));
        }
        "json_schema" => {
            format.insert("type".into(), json!("json_schema"));
            if let Some(schema) = response_format
                .get("json_schema")
                .and_then(Value::as_object)
            {
                for key in ["name", "strict", "schema"] {
                    if let Some(value) = schema.get(key) {
                        format.insert(key.into(), value.clone());
                    }
                }
            }
        }
        _ => return,
    }
    if !payload.get("text").is_some_and(Value::is_object) {
        payload["text"] = json!({});
    }
    payload["text"]["format"] = Value::Object(format);
}

fn map_text_settings(payload: &mut Value, text: &Value) {
    let Some(verbosity) = text.get("verbosity").filter(|value| !value.is_null()) else {
        return;
    };
    if !payload.get("text").is_some_and(Value::is_object) {
        payload["text"] = json!({});
    }
    payload["text"]["verbosity"] = verbosity.clone();
}

fn finish_payload(
    mut payload: Value,
    model: &str,
    effort: &str,
    tier: &str,
) -> Result<Value, ApiError> {
    // 每个模型只接受目录列出的推理强度（如 Codex 新模型不收 none/minimal）；
    // 不支持的取值就近降级，避免把必然 400 的请求发给上游。
    let effort = catalog::clamp_effort(model, effort);
    payload["model"] = json!(model);
    payload["stream"] = json!(true);
    payload["store"] = json!(false);
    payload["reasoning"] = json!({"effort": effort, "summary": "auto"});
    payload["include"] = json!(["reasoning.encrypted_content"]);
    // 上游不接受显式的 default 速度档；非默认档照常转发。
    if tier == "default" {
        if let Some(object) = payload.as_object_mut() {
            object.remove("service_tier");
        }
    } else {
        payload["service_tier"] = json!(tier);
    }
    if discovery::is_lite_model(model) {
        normalize_lite(&mut payload)?;
    }
    Ok(payload)
}

/// 预热请求体：复用反代的同一套归一（Lite 改写、`include`、剔除显式 `default` 速度档），
/// 让预热与反代发往上游的请求保持同形，避免上游协议收紧后其中一处先失效。
pub(crate) fn warmup_payload(model: &str) -> Result<String, ApiError> {
    let payload = json!({
        "model": model,
        "input": [{
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": "hello"}],
        }],
        "text": {"verbosity": "low"},
    });
    finish_payload(payload, model, "low", "default").map(|value| value.to_string())
}

/// Responses Lite：把 tools / instructions 收进 input 前缀，并标记 reasoning.context=all_turns。
/// 新版 Codex 模型（除 gpt-5.5 一类经典模型）在携带 Lite 头时只接受这种请求体。
fn normalize_lite(payload: &mut Value) -> Result<(), ApiError> {
    let Some(object) = payload.as_object_mut() else {
        return Err(ApiError::bad("请求体必须是 JSON 对象。"));
    };
    if object.contains_key("tools") && !object.get("tools").is_some_and(Value::is_array) {
        return Err(ApiError::bad("Responses Lite 的 tools 必须是数组。"));
    }
    if object.contains_key("instructions")
        && !object.get("instructions").is_some_and(Value::is_string)
    {
        return Err(ApiError::bad(
            "Responses Lite 的 instructions 必须是字符串。",
        ));
    }
    let extra_tools = object
        .remove("tools")
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    let instructions = object
        .remove("instructions")
        .and_then(|value| value.as_str().map(str::to_owned))
        .filter(|text| !text.is_empty());
    let mut input = lite_input_items(object.remove("input"))?;
    for item in &mut input {
        prepare_lite_images(item);
    }
    for item in &mut input {
        if item.get("type").and_then(Value::as_str) == Some("additional_tools") {
            if !item.get("tools").is_some_and(Value::is_array) {
                return Err(ApiError::bad(
                    "Responses Lite 的 additional_tools.tools 必须是数组。",
                ));
            }
            if let Some(item) = item.as_object_mut() {
                item.insert("role".into(), json!("developer"));
            }
        }
    }
    let first_is_additional = input
        .first()
        .and_then(Value::as_object)
        .and_then(|item| item.get("type"))
        .and_then(Value::as_str)
        == Some("additional_tools");
    if first_is_additional {
        let tools_are_array = input
            .first()
            .and_then(Value::as_object)
            .and_then(|item| item.get("tools"))
            .is_some_and(Value::is_array);
        if !tools_are_array {
            return Err(ApiError::bad(
                "Responses Lite 的 additional_tools.tools 必须是数组。",
            ));
        }
        if let Some(item) = input.first_mut().and_then(Value::as_object_mut) {
            item.insert("role".into(), json!("developer"));
            if !extra_tools.is_empty()
                && let Some(tools) = item.get_mut("tools").and_then(Value::as_array_mut)
            {
                tools.extend(extra_tools);
            }
        }
    } else {
        input.insert(
            0,
            json!({"type": "additional_tools", "role": "developer", "tools": extra_tools}),
        );
    }
    if let Some(instructions) = instructions {
        input.insert(
            1,
            json!({
                "type": "message",
                "role": "developer",
                "content": [{"type": "input_text", "text": instructions}],
            }),
        );
    }
    if let Some(hosted) = lite_hosted_tool(&input) {
        return Err(ApiError::bad(format!(
            "Responses Lite 不支持 hosted tool 类型 {hosted}；请改用客户端扩展工具。"
        )));
    }
    object.insert("input".into(), Value::Array(input));
    object.insert("parallel_tool_calls".into(), json!(false));
    if !object.contains_key("tool_choice") {
        object.insert("tool_choice".into(), json!("auto"));
    }
    let reasoning = object
        .entry("reasoning".to_owned())
        .or_insert_with(|| json!({}));
    if !reasoning.is_object() {
        *reasoning = json!({});
    }
    if let Some(reasoning) = reasoning.as_object_mut() {
        reasoning.insert("context".into(), json!("all_turns"));
    }
    Ok(())
}

fn lite_input_items(input: Option<Value>) -> Result<Vec<Value>, ApiError> {
    match input {
        Some(Value::Array(items)) => Ok(items),
        Some(Value::String(text)) => Ok(vec![json!({
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": text}],
        })]),
        Some(Value::Null) | None => Ok(Vec::new()),
        Some(_) => Err(ApiError::bad(
            "Responses Lite 的 input 必须是字符串或数组。",
        )),
    }
}

fn lite_hosted_tool(input: &[Value]) -> Option<&str> {
    input
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("additional_tools"))
        .filter_map(|item| item.get("tools").and_then(Value::as_array))
        .flatten()
        .find_map(|tool| {
            let kind = tool.get("type").and_then(Value::as_str)?;
            matches!(
                kind,
                "web_search" | "web_search_preview" | "image_generation"
            )
            .then_some(kind)
        })
}

fn is_remote_url(url: &str) -> bool {
    url.split_once(':').is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    })
}

fn is_data_url(url: &str) -> bool {
    url.get(.."data:".len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
}

/// Lite 对图片输入有限制：远程 URL 不能直接传，data URL 不能带 detail=low，整个 input_image 也不收 detail。
fn prepare_lite_images(value: &mut Value) {
    let remote_image = value.as_object().is_some_and(|object| {
        object.get("type").and_then(Value::as_str) == Some("input_image")
            && object
                .get("image_url")
                .and_then(Value::as_str)
                .is_some_and(is_remote_url)
    });
    if remote_image {
        *value = json!({
            "type": "input_text",
            "text": "image content omitted because remote image URLs are not supported",
        });
        return;
    }
    let low_detail_data = value.as_object().is_some_and(|object| {
        object.get("type").and_then(Value::as_str) == Some("input_image")
            && object
                .get("image_url")
                .and_then(Value::as_str)
                .is_some_and(is_data_url)
            && object
                .get("detail")
                .and_then(Value::as_str)
                .is_some_and(|detail| detail.eq_ignore_ascii_case("low"))
    });
    if low_detail_data {
        *value = json!({
            "type": "input_text",
            "text": "image content omitted because detail 'low' is not supported; use 'high', 'original', or 'auto'",
        });
        return;
    }
    match value {
        Value::Object(object) => {
            if object.get("type").and_then(Value::as_str) == Some("additional_tools") {
                return;
            }
            if object.get("type").and_then(Value::as_str) == Some("input_image") {
                object.remove("detail");
            }
            for child in object.values_mut() {
                prepare_lite_images(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                prepare_lite_images(item);
            }
        }
        _ => {}
    }
}

pub(crate) fn chat_to_responses(body: &Value) -> Result<Value, ApiError> {
    // 部分客户端把 Responses 风格请求发到 Chat 路径，按 Responses 归一化处理。
    if body.get("messages").and_then(Value::as_array).is_none() && body.get("input").is_some() {
        return responses_body(body);
    }
    let (effort, tier) = options(body)?;
    let model = catalog::normalize_model(body.get("model").and_then(Value::as_str));
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty())
        .ok_or_else(|| ApiError::bad("messages 不能为空。"))?;
    let mut input = Vec::new();
    for message in messages {
        let raw_role = message
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user");
        if raw_role == "tool" {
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
        // 只把 Responses 认识的三种角色发给上游；未知角色按 user 处理。
        let role = match raw_role {
            "system" | "developer" => "developer",
            "assistant" => "assistant",
            _ => "user",
        };
        let mut parts = Vec::new();
        if let Some(content) = message.get("content") {
            chat_content_parts(role, content, &mut parts);
        }
        if !parts.is_empty() {
            input.push(json!({"type": "message", "role": role, "content": parts}));
        }
        if raw_role == "assistant"
            && let Some(calls) = message.get("tool_calls").and_then(Value::as_array)
        {
            for call in calls {
                let function = call.get("function").unwrap_or(&Value::Null);
                input.push(json!({
                    "type": "function_call",
                    "call_id": call.get("id").and_then(Value::as_str).unwrap_or_default(),
                    "name": function.get("name").and_then(Value::as_str).unwrap_or_default(),
                    "arguments": stringify_json_field(function.get("arguments").filter(|value| !value.is_null())),
                }));
            }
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
            .filter_map(|tool| {
                if let Some(function) = tool.get("function").filter(|v| v.is_object()) {
                    let name = function
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|name| !name.is_empty())?;
                    let mut out = json!({
                        "type": "function",
                        "name": name,
                        "parameters": function.get("parameters").cloned().unwrap_or(json!({"type": "object", "properties": {}})),
                    });
                    if let Some(description) = function.get("description").and_then(Value::as_str) {
                        out["description"] = json!(description);
                    }
                    if let Some(strict) = function.get("strict").filter(|value| value.is_boolean()) {
                        out["strict"] = strict.clone();
                    }
                    Some(out)
                } else if tool.is_object() {
                    Some(tool.clone())
                } else {
                    None
                }
            })
            .collect();
        if !mapped.is_empty() {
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
    }
    if let Some(format) = body.get("response_format") {
        map_response_format(&mut payload, format);
    }
    if let Some(text) = body.get("text") {
        map_text_settings(&mut payload, text);
    }
    // 上游 Codex Responses 不支持 temperature/top_p 等采样参数（会以 HTTP 400 拒绝），
    // 即使客户端默认携带也不转发。
    finish_payload(payload, &model, &effort, &tier)
}

const ANTHROPIC_BILLING_HEADER_PREFIX: &str = "x-anthropic-billing-header:";

/// Claude Code 会在 system 首行注入计费/客户端标识，不属于模型指令，转发前去掉。
fn strip_anthropic_billing_header(text: &str) -> String {
    if !text.lines().any(|line| {
        line.trim_start()
            .starts_with(ANTHROPIC_BILLING_HEADER_PREFIX)
    }) {
        return text.to_owned();
    }
    text.lines()
        .filter(|line| {
            !line
                .trim_start()
                .starts_with(ANTHROPIC_BILLING_HEADER_PREFIX)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn anthropic_system_text(system: Option<&Value>) -> String {
    match system {
        Some(Value::String(text)) => strip_anthropic_billing_header(text),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .map(strip_anthropic_billing_header)
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn anthropic_image_url(source: Option<&Value>) -> Option<String> {
    let source = source?.as_object()?;
    match source.get("type").and_then(Value::as_str) {
        Some("base64") => {
            let media_type = source
                .get("media_type")
                .and_then(Value::as_str)
                .unwrap_or("application/octet-stream");
            let data = source.get("data").and_then(Value::as_str)?;
            Some(format!("data:{media_type};base64,{data}"))
        }
        Some("url") => source.get("url").and_then(Value::as_str).map(str::to_owned),
        _ => None,
    }
}

fn anthropic_tool_result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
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
    let instructions = anthropic_system_text(body.get("system"));
    let mut input = Vec::new();
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty())
        .ok_or_else(|| ApiError::bad("messages 不能为空。"))?;
    for message in messages {
        let raw_role = message
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user");
        let role = if raw_role == "assistant" {
            "assistant"
        } else {
            "user"
        };
        let mut parts = Vec::new();
        let mut specials = Vec::new();
        match message.get("content") {
            Some(Value::String(text)) => {
                if !text.is_empty() {
                    parts.push(json!({"type": part_type(role), "text": text}));
                }
            }
            Some(Value::Array(blocks)) => {
                for block in blocks {
                    match block.get("type").and_then(Value::as_str).unwrap_or("text") {
                        "text" => {
                            if let Some(text) = block.get("text").and_then(Value::as_str) {
                                parts.push(json!({"type": part_type(role), "text": text}));
                            }
                        }
                        "image" if role == "user" => {
                            if let Some(url) = anthropic_image_url(block.get("source")) {
                                parts.push(json!({"type": "input_image", "image_url": url}));
                            }
                        }
                        "tool_use" if role == "assistant" => specials.push(json!({
                            "type": "function_call",
                            "call_id": block.get("id").and_then(Value::as_str).unwrap_or_default(),
                            "name": block.get("name").and_then(Value::as_str).unwrap_or_default(),
                            "arguments": stringify_json_field(block.get("input")),
                        })),
                        "tool_result" if role == "user" => specials.push(json!({
                            "type": "function_call_output",
                            "call_id": block.get("tool_use_id").and_then(Value::as_str).unwrap_or_default(),
                            "output": anthropic_tool_result_text(block.get("content")),
                        })),
                        "thinking" | "redacted_thinking" => {}
                        // 未知块类型（如 assistant 的历史图片、服务端工具块）忽略而不是整单报错。
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        if !parts.is_empty() {
            input.push(json!({"type": "message", "role": role, "content": parts}));
        }
        input.extend(specials);
    }
    if input.is_empty() {
        return Err(ApiError::bad("messages 没有可用的内容。"));
    }
    let mut payload = json!({"input": input});
    if !instructions.is_empty() {
        payload["instructions"] = json!(instructions);
    }
    if let Some(tools) = body
        .get("tools")
        .and_then(Value::as_array)
        .filter(|t| !t.is_empty())
    {
        let mapped: Vec<Value> = tools
            .iter()
            .filter_map(|tool| {
                let name = tool
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|name| !name.is_empty())?;
                let mut out = json!({
                    "type": "function",
                    "name": name,
                    "parameters": tool.get("input_schema").cloned().unwrap_or(json!({"type": "object"})),
                });
                if let Some(description) = tool.get("description").and_then(Value::as_str) {
                    out["description"] = json!(description);
                }
                Some(out)
            })
            .collect();
        if !mapped.is_empty() {
            payload["tools"] = json!(mapped);
            if let Some(choice) = body.get("tool_choice") {
                let mapped = match choice.get("type").and_then(Value::as_str) {
                    Some("auto") => Some(json!("auto")),
                    Some("any") => Some(json!("required")),
                    Some("none") => Some(json!("none")),
                    Some("tool") => choice
                        .get("name")
                        .and_then(Value::as_str)
                        .map(|name| json!({"type": "function", "name": name})),
                    _ => None,
                };
                if let Some(mapped) = mapped {
                    payload["tool_choice"] = mapped;
                }
            }
        }
    }
    // 采样参数不转发：Codex Responses 上游会以 HTTP 400 拒绝。
    finish_payload(payload, &model, &effort, &tier)
}

pub(crate) fn responses_body(body: &Value) -> Result<Value, ApiError> {
    if !body.is_object() {
        return Err(ApiError::bad("请求体必须是 JSON 对象。"));
    }
    let (effort, tier) = options(body)?;
    let model = catalog::normalize_model(body.get("model").and_then(Value::as_str));
    let mut payload = body.clone();
    if let Some(object) = payload.as_object_mut() {
        // Codex 上游会以 HTTP 400 拒绝这些字段（含 max_output_tokens 与采样参数）；
        // 在 Lite 改写之前先移除。
        for key in UNSUPPORTED_RESPONSES_FIELDS {
            object.remove(*key);
        }
        // 可空字段类型不对时直接丢弃，不把它原样送去换 400。
        if object
            .get("instructions")
            .is_some_and(|value| !value.is_string())
        {
            object.remove("instructions");
        }
        if object.get("tools").is_some_and(|value| !value.is_array()) {
            object.remove("tools");
        }
    }
    if !payload.get("reasoning").is_some_and(Value::is_object) {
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
    finish_payload(payload, &model, &effort, &tier)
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ToolCall {
    pub call_id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Completed {
    pub text: String,
    pub calls: Vec<ToolCall>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub raw: Option<Value>,
}

fn extract_completed(response: &Value) -> Completed {
    let mut text = String::new();
    let mut calls = Vec::new();
    if let Some(output) = response.get("output").and_then(Value::as_array) {
        for item in output {
            match item.get("type").and_then(Value::as_str) {
                Some("message") => {
                    if let Some(content) = item.get("content").and_then(Value::as_array) {
                        for part in content {
                            if part.get("type").and_then(Value::as_str) == Some("output_text")
                                && let Some(piece) = part.get("text").and_then(Value::as_str)
                            {
                                text.push_str(piece);
                            }
                        }
                    }
                }
                Some("function_call") => calls.push(ToolCall {
                    call_id: item
                        .get("call_id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    name: item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    arguments: item
                        .get("arguments")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                }),
                _ => {}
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
        calls,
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

/// Responses 的 usage → OpenAI Chat usage：保留缓存与推理 token 细节，
/// 与参考实现（codex-tools `build_openai_usage`）一致，便于下游客户端统计真实用量。
fn chat_usage(usage: &Value) -> Value {
    let input = usage
        .get("input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output = usage
        .get("output_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let total = usage
        .get("total_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(input + output);
    let mut mapped = json!({
        "prompt_tokens": input,
        "completion_tokens": output,
        "total_tokens": total,
    });
    if let Some(cached) = usage
        .pointer("/input_tokens_details/cached_tokens")
        .and_then(Value::as_u64)
    {
        mapped["prompt_tokens_details"] = json!({"cached_tokens": cached});
    }
    if let Some(reasoning) = usage
        .pointer("/output_tokens_details/reasoning_tokens")
        .and_then(Value::as_u64)
    {
        mapped["completion_tokens_details"] = json!({"reasoning_tokens": reasoning});
    }
    mapped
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

fn parse_tool_arguments(arguments: &str) -> Value {
    if arguments.trim().is_empty() {
        return json!({});
    }
    serde_json::from_str::<Value>(arguments).unwrap_or_else(|_| json!({}))
}

fn anthropic_stop_reason(response: &Value, has_tools: bool, incomplete: bool) -> &'static str {
    if has_tools {
        return "tool_use";
    }
    let max_tokens = response
        .pointer("/incomplete_details/reason")
        .and_then(Value::as_str)
        == Some("max_output_tokens");
    if incomplete
        || max_tokens
        || response.get("status").and_then(Value::as_str) == Some("incomplete")
    {
        "max_tokens"
    } else {
        "end_turn"
    }
}

fn upstream_failure_message(parsed: &Value) -> String {
    let raw = parsed
        .pointer("/response/error/message")
        .and_then(Value::as_str)
        .or_else(|| parsed.pointer("/error/message").and_then(Value::as_str))
        .or_else(|| parsed.get("message").and_then(Value::as_str))
        .unwrap_or("上游未能完成回复。");
    let cleaned = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        "上游未能完成回复。".to_owned()
    } else {
        cleaned.chars().take(200).collect()
    }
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
    pub completed: Option<Completed>,
    pub failed: Option<String>,
    open_text_block: Option<usize>,
    open_tool_block: Option<usize>,
    next_block: usize,
    announced_tool_ids: Vec<String>,
    has_args_delta: bool,
    tool_chunks: usize,
    saw_tool: bool,
    incomplete: bool,
    terminal: bool,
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
            completed: None,
            failed: None,
            open_text_block: None,
            open_tool_block: None,
            next_block: 0,
            announced_tool_ids: Vec::new(),
            has_args_delta: false,
            tool_chunks: 0,
            saw_tool: false,
            incomplete: false,
            terminal: false,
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

    fn chat_delta(&self, delta: Value, finish: Option<&str>, usage: Option<&Value>) -> String {
        let mut chunk = json!({
            "id": self.id, "object": "chat.completion.chunk",
            "created": self.created, "model": self.model,
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]
        });
        if let Some(usage) = usage {
            chunk["usage"] = chat_usage(usage);
        }
        format!("data: {chunk}\n\n")
    }

    fn chat_chunk(&self, content: &str, finish: Option<&str>) -> String {
        let delta = if content.is_empty() && finish.is_some() {
            json!({})
        } else {
            json!({"role": "assistant", "content": content})
        };
        self.chat_delta(delta, finish, None)
    }

    /// OpenAI `stream_options.include_usage` 的官方形态：独立块，`choices` 为空、只带 `usage`。
    /// 与终态块上附带的 `usage` 同时发送，兼顾两类下游客户端的解析方式。
    fn chat_usage_chunk(&self, usage: &Value) -> String {
        let chunk = json!({
            "id": self.id, "object": "chat.completion.chunk",
            "created": self.created, "model": self.model,
            "choices": [],
            "usage": chat_usage(usage),
        });
        format!("data: {chunk}\n\n")
    }

    fn stop_anthropic_text_block(&mut self) -> String {
        self.open_text_block
            .take()
            .map(|index| {
                sse_named(
                    "content_block_stop",
                    &json!({"type": "content_block_stop", "index": index}),
                )
            })
            .unwrap_or_default()
    }

    fn stop_anthropic_tool_block(&mut self) -> String {
        self.open_tool_block
            .take()
            .map(|index| {
                sse_named(
                    "content_block_stop",
                    &json!({"type": "content_block_stop", "index": index}),
                )
            })
            .unwrap_or_default()
    }

    fn ensure_anthropic_text_block(&mut self) -> String {
        if self.open_text_block.is_some() {
            return String::new();
        }
        let mut out = self.stop_anthropic_tool_block();
        let index = self.next_block;
        self.next_block += 1;
        self.open_text_block = Some(index);
        out.push_str(&sse_named(
            "content_block_start",
            &json!({
                "type": "content_block_start", "index": index,
                "content_block": {"type": "text", "text": ""}
            }),
        ));
        out
    }

    fn start_anthropic_tool_block(&mut self, item: &Value, initial_input: Value) -> String {
        let mut out = self.stop_anthropic_tool_block();
        let index = self.next_block;
        self.next_block += 1;
        self.open_tool_block = Some(index);
        self.saw_tool = true;
        self.has_args_delta = false;
        out.push_str(&sse_named(
            "content_block_start",
            &json!({
                "type": "content_block_start", "index": index,
                "content_block": {
                    "type": "tool_use",
                    "id": item.get("call_id").and_then(Value::as_str).unwrap_or_default(),
                    "name": item.get("name").and_then(Value::as_str).unwrap_or_default(),
                    "input": initial_input,
                }
            }),
        ));
        out
    }

    fn take_announced(&mut self, call_id: &str) -> bool {
        if let Some(position) = self.announced_tool_ids.iter().position(|id| id == call_id) {
            self.announced_tool_ids.remove(position);
            true
        } else {
            false
        }
    }

    fn emit_text_delta(&mut self, delta: &str) -> String {
        self.text.push_str(delta);
        if !self.stream || self.kind == Downstream::Responses {
            return String::new();
        }
        match self.kind {
            Downstream::Chat => self.chat_chunk(delta, None),
            Downstream::Anthropic => {
                let start = self.ensure_anthropic_text_block();
                let Some(index) = self.open_text_block else {
                    return start;
                };
                let delta_event = sse_named(
                    "content_block_delta",
                    &json!({
                        "type": "content_block_delta", "index": index,
                        "delta": {"type": "text_delta", "text": delta}
                    }),
                );
                format!("{start}{delta_event}")
            }
            Downstream::Responses => String::new(),
        }
    }

    fn anthropic_terminal(&mut self, response: &Value, stop_override: Option<&str>) -> String {
        let has_tools = self.saw_tool
            || self
                .completed
                .as_ref()
                .is_some_and(|completed| !completed.calls.is_empty());
        let stop_reason = stop_override
            .unwrap_or_else(|| anthropic_stop_reason(response, has_tools, self.incomplete));
        let mut out = self.stop_anthropic_text_block();
        out.push_str(&self.stop_anthropic_tool_block());
        out.push_str(&sse_named(
            "message_delta",
            &json!({
                "type": "message_delta",
                "delta": {"stop_reason": stop_reason, "stop_sequence": null},
                "usage": {"input_tokens": self.input_tokens, "output_tokens": self.output_tokens}
            }),
        ));
        out.push_str(&sse_named("message_stop", &json!({"type": "message_stop"})));
        out
    }

    pub(crate) fn on_event(&mut self, event: &SseEvent) -> String {
        if self.terminal {
            return String::new();
        }
        let name = event.name.as_str();
        match name {
            "response.output_text.delta" => {
                let Ok(data) = serde_json::from_str::<Value>(&event.data) else {
                    return String::new();
                };
                let Some(delta) = data.get("delta").and_then(Value::as_str) else {
                    return String::new();
                };
                self.emit_text_delta(delta)
            }
            "response.output_text.done" => {
                if self.text.is_empty()
                    && let Ok(data) = serde_json::from_str::<Value>(&event.data)
                    && let Some(text) = data.get("text").and_then(Value::as_str)
                {
                    return self.emit_text_delta(text);
                }
                if self.stream && self.kind == Downstream::Anthropic {
                    return self.stop_anthropic_text_block();
                }
                String::new()
            }
            "response.output_item.added" => {
                let Ok(data) = serde_json::from_str::<Value>(&event.data) else {
                    return String::new();
                };
                let Some(item) = data.get("item").filter(|item| {
                    item.get("type").and_then(Value::as_str) == Some("function_call")
                }) else {
                    return String::new();
                };
                let call_id = item
                    .get("call_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                self.saw_tool = true;
                self.has_args_delta = false;
                self.announced_tool_ids.push(call_id.clone());
                if !self.stream || self.kind == Downstream::Responses {
                    return String::new();
                }
                match self.kind {
                    Downstream::Chat => {
                        let index = self.tool_chunks;
                        self.tool_chunks += 1;
                        self.chat_delta(
                            json!({
                                "role": "assistant",
                                "tool_calls": [{
                                    "index": index, "id": call_id, "type": "function",
                                    "function": {"name": name, "arguments": ""}
                                }]
                            }),
                            None,
                            None,
                        )
                    }
                    Downstream::Anthropic => {
                        let mut out = self.stop_anthropic_text_block();
                        out.push_str(&self.start_anthropic_tool_block(item, json!({})));
                        out
                    }
                    Downstream::Responses => String::new(),
                }
            }
            "response.function_call_arguments.delta" => {
                let Ok(data) = serde_json::from_str::<Value>(&event.data) else {
                    return String::new();
                };
                let delta = data
                    .get("delta")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                self.has_args_delta = true;
                if !self.stream || self.kind == Downstream::Responses {
                    return String::new();
                }
                match self.kind {
                    Downstream::Chat => {
                        let Some(index) = self.tool_chunks.checked_sub(1) else {
                            return String::new();
                        };
                        self.chat_delta(
                            json!({"tool_calls": [{"index": index, "function": {"arguments": delta}}]}),
                            None,
                            None,
                        )
                    }
                    Downstream::Anthropic => self
                        .open_tool_block
                        .map(|index| {
                            sse_named(
                                "content_block_delta",
                                &json!({
                                    "type": "content_block_delta", "index": index,
                                    "delta": {"type": "input_json_delta", "partial_json": delta}
                                }),
                            )
                        })
                        .unwrap_or_default(),
                    Downstream::Responses => String::new(),
                }
            }
            "response.function_call_arguments.done" => {
                if !self.stream || self.kind == Downstream::Responses {
                    return String::new();
                }
                let Ok(data) = serde_json::from_str::<Value>(&event.data) else {
                    return String::new();
                };
                let arguments = data
                    .get("arguments")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                match self.kind {
                    Downstream::Chat => {
                        if self.has_args_delta {
                            return String::new();
                        }
                        let Some(index) = self.tool_chunks.checked_sub(1) else {
                            return String::new();
                        };
                        self.chat_delta(
                            json!({"tool_calls": [{"index": index, "function": {"arguments": arguments}}]}),
                            None,
                            None,
                        )
                    }
                    Downstream::Anthropic => {
                        let mut out = String::new();
                        if !self.has_args_delta
                            && let Some(index) = self.open_tool_block
                        {
                            out.push_str(&sse_named(
                                "content_block_delta",
                                &json!({
                                    "type": "content_block_delta", "index": index,
                                    "delta": {"type": "input_json_delta", "partial_json": arguments}
                                }),
                            ));
                        }
                        out.push_str(&self.stop_anthropic_tool_block());
                        out
                    }
                    Downstream::Responses => String::new(),
                }
            }
            "response.output_item.done" => {
                let Ok(data) = serde_json::from_str::<Value>(&event.data) else {
                    return String::new();
                };
                let Some(item) = data.get("item").filter(|item| {
                    item.get("type").and_then(Value::as_str) == Some("function_call")
                }) else {
                    return String::new();
                };
                let call_id = item
                    .get("call_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let arguments = item
                    .get("arguments")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                if !self.stream || self.kind == Downstream::Responses {
                    return String::new();
                }
                match self.kind {
                    Downstream::Chat => {
                        if self.take_announced(&call_id) {
                            return String::new();
                        }
                        let index = self.tool_chunks;
                        self.tool_chunks += 1;
                        self.saw_tool = true;
                        self.chat_delta(
                            json!({
                                "role": "assistant",
                                "tool_calls": [{
                                    "index": index, "id": call_id, "type": "function",
                                    "function": {"name": name, "arguments": arguments}
                                }]
                            }),
                            None,
                            None,
                        )
                    }
                    Downstream::Anthropic => {
                        if self.open_tool_block.is_some() {
                            self.take_announced(&call_id);
                            return self.stop_anthropic_tool_block();
                        }
                        if self.take_announced(&call_id) {
                            // 已由 arguments.done 关闭，避免重复发同 id 的 tool_use 块。
                            return String::new();
                        }
                        let mut out = self.stop_anthropic_text_block();
                        let initial = parse_tool_arguments(&arguments);
                        out.push_str(&self.start_anthropic_tool_block(item, initial));
                        out.push_str(&self.stop_anthropic_tool_block());
                        out
                    }
                    Downstream::Responses => String::new(),
                }
            }
            "response.completed" | "response.done" => {
                let Ok(data) = serde_json::from_str::<Value>(&event.data) else {
                    return String::new();
                };
                let Some(response) = data.get("response") else {
                    self.failed = Some("上游完成事件缺少响应对象。".into());
                    self.terminal = true;
                    return String::new();
                };
                let mut completed = extract_completed(response);
                if completed.text.is_empty() {
                    completed.text = self.text.clone();
                }
                if self.text.is_empty() {
                    self.text = completed.text.clone();
                }
                self.input_tokens = completed.input_tokens;
                self.output_tokens = completed.output_tokens;
                if !completed.calls.is_empty() {
                    self.saw_tool = true;
                }
                self.completed = Some(completed);
                self.terminal = true;
                if !self.stream {
                    return String::new();
                }
                match self.kind {
                    Downstream::Chat => {
                        let finish = if self.saw_tool { "tool_calls" } else { "stop" };
                        // 下游用量统计依赖流里带 usage；上游把它放在 response.completed 的 response 对象里，
                        // 终态块不带就会让客户端把这条记录当成 usage=null（codex-tools 同样在终态块带 usage）。
                        let usage = response.get("usage").filter(|value| value.is_object());
                        let mut out = self.chat_delta(json!({}), Some(finish), usage);
                        if let Some(usage) = usage {
                            out.push_str(&self.chat_usage_chunk(usage));
                        }
                        out.push_str("data: [DONE]\n\n");
                        out
                    }
                    Downstream::Anthropic => self.anthropic_terminal(response, None),
                    Downstream::Responses => String::new(),
                }
            }
            "response.incomplete" => {
                let Ok(data) = serde_json::from_str::<Value>(&event.data) else {
                    return String::new();
                };
                let response = data.get("response").unwrap_or(&data);
                let mut completed = extract_completed(response);
                if completed.text.is_empty() {
                    completed.text = self.text.clone();
                }
                self.input_tokens = completed.input_tokens;
                self.output_tokens = completed.output_tokens;
                if !completed.calls.is_empty() {
                    self.saw_tool = true;
                }
                self.completed = Some(completed);
                self.incomplete = true;
                self.terminal = true;
                if !self.stream {
                    return String::new();
                }
                match self.kind {
                    Downstream::Chat => {
                        let usage = response.get("usage").filter(|value| value.is_object());
                        let mut out = self.chat_delta(json!({}), Some("length"), usage);
                        if let Some(usage) = usage {
                            out.push_str(&self.chat_usage_chunk(usage));
                        }
                        out.push_str("data: [DONE]\n\n");
                        out
                    }
                    Downstream::Anthropic => self.anthropic_terminal(response, Some("max_tokens")),
                    Downstream::Responses => String::new(),
                }
            }
            "response.failed" | "error" | "response.cancelled" | "response.canceled" => {
                let parsed = serde_json::from_str::<Value>(&event.data).unwrap_or(Value::Null);
                let message = upstream_failure_message(&parsed);
                self.failed = Some(message.clone());
                self.terminal = true;
                if !self.stream || self.kind == Downstream::Responses {
                    return String::new();
                }
                match self.kind {
                    Downstream::Chat => {
                        format!(
                            "data: {}\n\n",
                            json!({"error": {"type": "upstream_error", "message": message}})
                        )
                    }
                    Downstream::Anthropic => sse_named(
                        "error",
                        &json!({"type": "error", "error": {"type": "api_error", "message": message}}),
                    ),
                    Downstream::Responses => String::new(),
                }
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
        let calls = self
            .completed
            .as_ref()
            .map(|c| c.calls.clone())
            .unwrap_or_default();
        Ok(match self.kind {
            Downstream::Chat => {
                let mut message = json!({"role": "assistant", "content": if text.is_empty() {
                    Value::Null
                } else {
                    json!(text)
                }});
                if !calls.is_empty() {
                    message["tool_calls"] = json!(
                        calls
                            .iter()
                            .map(|call| json!({
                                "id": call.call_id,
                                "type": "function",
                                "function": {"name": call.name, "arguments": call.arguments}
                            }))
                            .collect::<Vec<_>>()
                    );
                }
                let finish = if self.incomplete {
                    "length"
                } else if !calls.is_empty() {
                    "tool_calls"
                } else {
                    "stop"
                };
                let usage = self
                    .completed
                    .as_ref()
                    .and_then(|completed| completed.raw.as_ref())
                    .and_then(|raw| raw.get("usage"))
                    .filter(|value| value.is_object())
                    .map(chat_usage)
                    .unwrap_or_else(|| {
                        json!({
                            "prompt_tokens": self.input_tokens,
                            "completion_tokens": self.output_tokens,
                            "total_tokens": self.input_tokens + self.output_tokens
                        })
                    });
                json!({
                    "id": self.id, "object": "chat.completion",
                    "created": self.created, "model": self.model,
                    "choices": [{"index": 0, "message": message, "finish_reason": finish}],
                    "usage": usage
                })
                .to_string()
            }
            Downstream::Anthropic => {
                let mut content = Vec::new();
                if !text.is_empty() {
                    content.push(json!({"type": "text", "text": text}));
                }
                for call in &calls {
                    content.push(json!({
                        "type": "tool_use",
                        "id": call.call_id,
                        "name": call.name,
                        "input": parse_tool_arguments(&call.arguments),
                    }));
                }
                let response = self
                    .completed
                    .as_ref()
                    .and_then(|completed| completed.raw.as_ref())
                    .unwrap_or(&Value::Null);
                let stop_reason =
                    anthropic_stop_reason(response, !calls.is_empty(), self.incomplete);
                json!({
                    "id": self.id, "type": "message", "role": "assistant",
                    "model": self.model,
                    "content": content,
                    "stop_reason": stop_reason, "stop_sequence": null,
                    "usage": {"input_tokens": self.input_tokens, "output_tokens": self.output_tokens}
                })
                .to_string()
            }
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
            "tools": [{"type": "function", "function": {"name": "f", "parameters": {"type": "object"}, "strict": true}}],
            "tool_choice": {"type": "function", "function": {"name": "f"}},
            "max_tokens": 100,
            "temperature": 0.7,
            "top_p": 0.9,
            "stream_options": {"include_usage": true}
        });
        let payload = chat_to_responses(&body).unwrap();
        assert_eq!(payload["model"], "gpt-6-sol");
        assert_eq!(payload["stream"], true);
        assert_eq!(payload["store"], false);
        assert_eq!(payload["reasoning"]["effort"], "max");
        assert_eq!(payload["reasoning"]["context"], "all_turns");
        assert_eq!(payload["service_tier"], "priority");
        assert_eq!(payload["parallel_tool_calls"], false);
        assert!(payload.get("max_output_tokens").is_none());
        assert!(payload.get("temperature").is_none());
        assert!(payload.get("top_p").is_none());
        assert!(payload.get("tools").is_none());
        let input = payload["input"].as_array().unwrap();
        assert_eq!(input.len(), 6);
        assert_eq!(input[0]["type"], "additional_tools");
        assert_eq!(input[0]["tools"][0]["name"], "f");
        assert_eq!(input[0]["tools"][0]["strict"], true);
        assert_eq!(input[1]["role"], "developer");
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
            "temperature": 1.0,
            "top_p": 0.95,
            "stream": true
        });
        let payload = anthropic_to_responses(&body).unwrap();
        assert_eq!(payload["model"], "gpt-5.6-sol");
        assert_eq!(payload["reasoning"]["effort"], "high");
        assert_eq!(payload["reasoning"]["context"], "all_turns");
        assert_eq!(payload["parallel_tool_calls"], false);
        assert!(payload.get("max_tokens").is_none());
        assert!(payload.get("temperature").is_none());
        assert!(payload.get("top_p").is_none());
        assert!(payload.get("tools").is_none());
        let input = payload["input"].as_array().unwrap();
        assert_eq!(input[0]["type"], "additional_tools");
        assert_eq!(input[0]["tools"][0]["name"], "lookup");
        assert_eq!(input[1]["role"], "developer");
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
        assert_eq!(payload["tool_choice"]["name"], "lookup");
        assert!(anthropic_to_responses(&json!({"messages": []})).is_err());
    }

    #[test]
    fn sse_parser_handles_split_chunks_and_translator_builds_responses() {
        let raw = b"event: response.output_text.delta\ndata: {\"delta\":\"\xe4\xbd\xa0\"}\n\nevent: response.completed\ndata: {\"response\":{\"id\":\"resp-1\",\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"ok\"}]}],\"usage\":{\"input_tokens\":12,\"output_tokens\":3,\"input_tokens_details\":{\"cached_tokens\":5}}}}\n\n";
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
        // 流式 Chat 的终态块必须带回 usage，否则下游客户端只能记到 null。
        let terminal = out
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .filter_map(|data| serde_json::from_str::<Value>(data).ok())
            .find(|chunk| {
                chunk
                    .pointer("/choices/0/finish_reason")
                    .is_some_and(|value| !value.is_null())
            })
            .expect("终态块");
        assert_eq!(terminal["usage"]["prompt_tokens"], 12);
        assert_eq!(terminal["usage"]["completion_tokens"], 3);
        assert_eq!(terminal["usage"]["total_tokens"], 15);
        assert_eq!(
            terminal["usage"]["prompt_tokens_details"]["cached_tokens"],
            5
        );
        // 同时发送 OpenAI 官方 include_usage 形态：独立块，choices 为空、只带 usage。
        let chunks: Vec<Value> = out
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .filter_map(|data| serde_json::from_str::<Value>(data).ok())
            .collect();
        let usage_chunk = chunks
            .iter()
            .find(|chunk| chunk["choices"] == json!([]))
            .expect("独立 usage 块");
        assert_eq!(usage_chunk["usage"]["prompt_tokens"], 12);
        assert_eq!(usage_chunk["usage"]["completion_tokens"], 3);
        assert_eq!(usage_chunk["usage"]["total_tokens"], 15);
        assert_eq!(
            usage_chunk["usage"]["prompt_tokens_details"]["cached_tokens"],
            5
        );
        let terminal_at = chunks.iter().position(|chunk| *chunk == terminal).unwrap();
        let usage_at = chunks
            .iter()
            .position(|chunk| *chunk == *usage_chunk)
            .unwrap();
        assert!(terminal_at < usage_at, "独立 usage 块应在终态块之后");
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
        let payload = responses_body(&json!({
            "model": "gpt-6.1",
            "input": "hi",
            "max_tokens": 5,
            "max_output_tokens": 100,
            "temperature": 0.2,
            "top_p": 1.0,
            "stream_options": {"include_usage": true},
            "service_tier": "standard"
        }))
        .unwrap();
        assert_eq!(payload["model"], "gpt-6.1-sol");
        assert!(payload.get("max_tokens").is_none());
        assert!(payload.get("max_output_tokens").is_none());
        assert!(payload.get("temperature").is_none());
        assert!(payload.get("top_p").is_none());
        assert!(payload.get("stream_options").is_none());
        assert!(payload.get("service_tier").is_none());
        let input = payload["input"].as_array().unwrap();
        assert_eq!(input[0]["type"], "additional_tools");
        assert_eq!(input[1]["role"], "user");
        assert_eq!(input[1]["content"][0]["text"], "hi");
        assert_eq!(payload["parallel_tool_calls"], false);
        assert_eq!(payload["tool_choice"], "auto");
        assert_eq!(payload["reasoning"]["context"], "all_turns");
        assert!(responses_body(&json!({"model": "gpt-5.6-sol"})).is_err());
    }

    #[test]
    fn lite_request_merges_tools_and_instructions_into_input_prefix() {
        let body = json!({
            "model": "gpt-6.3-astra",
            "instructions": "be brief",
            "input": [
                {"type": "additional_tools", "role": "developer", "tools": [{"type": "function", "name": "a"}]},
                {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]}
            ],
            "tools": [{"type": "function", "name": "b"}],
            "reasoning": {"effort": "high"}
        });
        let payload = responses_body(&body).unwrap();
        assert_eq!(payload["model"], "gpt-6.3-astra");
        assert_eq!(payload["parallel_tool_calls"], false);
        assert_eq!(payload["tool_choice"], "auto");
        assert_eq!(payload["reasoning"]["effort"], "high");
        assert_eq!(payload["reasoning"]["context"], "all_turns");
        assert!(payload.get("tools").is_none());
        assert!(payload.get("instructions").is_none());
        let input = payload["input"].as_array().unwrap();
        assert_eq!(input.len(), 3);
        assert_eq!(input[0]["type"], "additional_tools");
        assert_eq!(input[0]["role"], "developer");
        let tools = input[0]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0]["name"], "a");
        assert_eq!(tools[1]["name"], "b");
        assert_eq!(input[1]["role"], "developer");
        assert_eq!(input[1]["content"][0]["text"], "be brief");
        assert_eq!(input[2]["role"], "user");
    }

    #[test]
    fn classic_model_keeps_standard_responses_shape() {
        let body = json!({
            "model": "gpt-5.5",
            "input": "hi",
            "max_output_tokens": 10,
            "tools": [{"type": "function", "name": "f"}]
        });
        let payload = responses_body(&body).unwrap();
        assert!(payload.get("max_output_tokens").is_none());
        assert!(payload.get("service_tier").is_none());
        assert_eq!(payload["input"], "hi");
        assert_eq!(payload["tools"][0]["name"], "f");
        assert!(payload.get("parallel_tool_calls").is_none());
        assert!(payload["reasoning"].get("context").is_none());
    }

    #[test]
    fn clamps_model_specific_reasoning_efforts() {
        let lite = |effort: &str| {
            let payload = responses_body(&json!({
                "model": "gpt-6.3-astra",
                "input": "hi",
                "reasoning_effort": effort
            }))
            .unwrap();
            (
                payload["reasoning"]["effort"].as_str().unwrap().to_owned(),
                payload["reasoning"]["context"].clone(),
            )
        };
        assert_eq!(lite("none"), ("low".into(), json!("all_turns")));
        assert_eq!(lite("minimal"), ("low".into(), json!("all_turns")));
        assert_eq!(lite("high"), ("high".into(), json!("all_turns")));
        assert_eq!(lite("ultra"), ("max".into(), json!("all_turns")));
        let classic = responses_body(&json!({
            "model": "gpt-5.5",
            "input": "hi",
            "reasoning_effort": "max"
        }))
        .unwrap();
        assert_eq!(classic["reasoning"]["effort"], "xhigh");
        let chat = chat_to_responses(&json!({
            "model": "gpt-6-sol",
            "reasoning_effort": "minimal",
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .unwrap();
        assert_eq!(chat["reasoning"]["effort"], "low");
        let anthropic = anthropic_to_responses(&json!({
            "model": "gpt-6.3-astra",
            "reasoning_effort": "none",
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .unwrap();
        assert_eq!(anthropic["reasoning"]["effort"], "low");
    }

    #[test]
    fn chat_request_parts_images_unknown_roles_and_formats() {
        let payload = chat_to_responses(&json!({
            "model": "gpt-5.5",
            "messages": [
                {"role": "system", "content": "rules"},
                {"role": "weird", "content": [
                    {"type": "text", "text": "look"},
                    {"type": "image_url", "image_url": {"url": "https://example.com/a.png"}},
                    {"type": "file", "file": {"filename": "a.txt", "file_data": "ZGF0YQ=="}},
                    {"type": "unknown_part", "x": 1}
                ]},
                {"role": "assistant", "content": "", "tool_calls": [
                    {"id": "c1", "function": {"name": "f", "arguments": {"a": 1}}}
                ]},
                {"role": "tool", "tool_call_id": "c1", "content": [{"type": "text", "text": "ok"}]}
            ],
            "tools": [
                {"type": "function", "function": {"parameters": {"type": "object"}}},
                {"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}}
            ],
            "response_format": {"type": "json_schema", "json_schema": {"name": "out", "strict": true, "schema": {"type": "object"}}},
            "text": {"verbosity": "low"}
        }))
        .unwrap();
        assert_eq!(payload["model"], "gpt-5.5");
        let input = payload["input"].as_array().unwrap();
        assert_eq!(input[0]["role"], "developer");
        assert_eq!(input[1]["role"], "user");
        let kinds: Vec<&str> = input[1]["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|part| part["type"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["input_text", "input_image", "input_file"]);
        assert_eq!(
            input[1]["content"][1]["image_url"],
            "https://example.com/a.png"
        );
        assert_eq!(input[1]["content"][2]["filename"], "a.txt");
        let call = input
            .iter()
            .find(|item| item["type"] == "function_call")
            .unwrap();
        assert_eq!(call["arguments"], "{\"a\":1}");
        let tool = input
            .iter()
            .find(|item| item["type"] == "function_call_output")
            .unwrap();
        assert_eq!(tool["output"], "ok");
        let tools = payload["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1, "缺少名称的工具定义应跳过");
        assert_eq!(tools[0]["name"], "f");
        assert_eq!(payload["text"]["format"]["type"], "json_schema");
        assert_eq!(payload["text"]["format"]["name"], "out");
        assert_eq!(payload["text"]["verbosity"], "low");
        // 响应式请求误发到 Chat 路径也能转换。
        let cursor = chat_to_responses(&json!({
            "model": "gpt-5.5",
            "input": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]}]
        }))
        .unwrap();
        assert_eq!(cursor["model"], "gpt-5.5");
        assert_eq!(cursor["input"][0]["content"][0]["text"], "hi");
        assert!(cursor.get("temperature").is_none());
    }

    #[test]
    fn anthropic_request_keeps_images_drops_unknown_blocks_and_billing_header() {
        let payload = anthropic_to_responses(&json!({
            "model": "gpt-5.5",
            "system": "x-anthropic-billing-header: cc_version=1\nrules",
            "messages": [
                {"role": "user", "content": [
                    {"type": "text", "text": "look"},
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "aGk="}},
                    {"type": "document", "source": {"type": "base64", "data": "eA=="}}
                ]},
                {"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "..."},
                    {"type": "tool_use", "id": "t1", "name": "f", "input": {"a": 1}}
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "t1", "content": "ok"}
                ]}
            ],
            "tools": [
                {"description": "missing name"},
                {"name": "f", "input_schema": {"type": "object"}}
            ],
            "tool_choice": {"type": "unknown"}
        }))
        .unwrap();
        assert_eq!(payload["instructions"], "rules");
        let input = payload["input"].as_array().unwrap();
        let kinds: Vec<&str> = input[0]["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|part| part["type"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["input_text", "input_image"]);
        let call = input
            .iter()
            .find(|item| item["type"] == "function_call")
            .unwrap();
        assert_eq!(call["arguments"], "{\"a\":1}");
        let tool = input
            .iter()
            .find(|item| item["type"] == "function_call_output")
            .unwrap();
        assert_eq!(tool["output"], "ok");
        assert_eq!(payload["tools"].as_array().unwrap().len(), 1);
        assert!(payload.get("tool_choice").is_none());
    }

    #[test]
    fn translator_streams_tool_calls_and_terminal_errors() {
        fn event(data: Value) -> SseEvent {
            SseEvent {
                name: data["type"].as_str().unwrap_or("").to_owned(),
                data: data.to_string(),
            }
        }
        let added = event(json!({
            "type": "response.output_item.added",
            "item": {"type": "function_call", "call_id": "c1", "name": "f", "arguments": ""}
        }));
        let delta = event(json!({
            "type": "response.function_call_arguments.delta",
            "delta": "{\"a\":"
        }));
        let args_done = event(json!({
            "type": "response.function_call_arguments.done",
            "arguments": "{\"a\":1}"
        }));
        let item_done = event(json!({
            "type": "response.output_item.done",
            "item": {"type": "function_call", "call_id": "c1", "name": "f", "arguments": "{\"a\":1}"}
        }));
        let completed = event(json!({
            "type": "response.completed",
            "response": {
                "id": "resp-1", "status": "completed",
                "output": [{"type": "function_call", "call_id": "c1", "name": "f", "arguments": "{\"a\":1}"}],
                "usage": {"input_tokens": 10, "output_tokens": 4}
            }
        }));

        let mut chat = Translator::new(Downstream::Chat, "gpt-6.3-astra", true);
        let mut out = String::new();
        for item in [&added, &delta, &args_done, &item_done, &completed] {
            out.push_str(&chat.on_event(item));
        }
        assert_eq!(
            out.matches("\"id\":\"c1\"").count(),
            1,
            "工具调用只声明一次：{out}"
        );
        assert!(out.contains("\"name\":\"f\""));
        assert!(out.contains("\"arguments\":\"{\\\"a\\\":"));
        assert!(out.contains("\"finish_reason\":\"tool_calls\""));
        assert!(out.ends_with("data: [DONE]\n\n"));

        let mut chat_plain = Translator::new(Downstream::Chat, "gpt-6.3-astra", false);
        for item in [&added, &delta, &args_done, &item_done, &completed] {
            chat_plain.on_event(item);
        }
        let body: Value = serde_json::from_str(&chat_plain.finish_non_stream().unwrap()).unwrap();
        assert_eq!(body["choices"][0]["finish_reason"], "tool_calls");
        let calls = body["choices"][0]["message"]["tool_calls"]
            .as_array()
            .unwrap();
        assert_eq!(calls[0]["id"], "c1");
        assert_eq!(calls[0]["function"]["arguments"], "{\"a\":1}");
        assert!(body["choices"][0]["message"]["content"].is_null());

        let mut anthropic = Translator::new(Downstream::Anthropic, "gpt-6.3-astra", true);
        let mut out = anthropic.start_stream();
        for item in [&added, &delta, &args_done, &item_done, &completed] {
            out.push_str(&anthropic.on_event(item));
        }
        assert_eq!(
            out.matches("event: content_block_start").count(),
            1,
            "{out}"
        );
        assert!(out.contains("\"type\":\"tool_use\""));
        assert!(out.contains("\"type\":\"input_json_delta\""));
        assert!(out.contains("\"partial_json\":\"{\\\"a\\\":\""));
        assert_eq!(out.matches("event: content_block_stop").count(), 1, "{out}");
        assert!(out.contains("\"stop_reason\":\"tool_use\""));
        assert!(out.contains("event: message_stop"));

        let mut anthropic_plain = Translator::new(Downstream::Anthropic, "gpt-6.3-astra", false);
        for item in [&added, &delta, &args_done, &item_done, &completed] {
            anthropic_plain.on_event(item);
        }
        let body: Value =
            serde_json::from_str(&anthropic_plain.finish_non_stream().unwrap()).unwrap();
        assert_eq!(body["stop_reason"], "tool_use");
        assert_eq!(body["content"][0]["type"], "tool_use");
        assert_eq!(body["content"][0]["input"]["a"], 1);

        let failed = event(json!({
            "type": "response.failed",
            "response": {"error": {"message": "boom"}}
        }));
        let mut chat = Translator::new(Downstream::Chat, "gpt-6.3-astra", true);
        let out = chat.on_event(&failed);
        assert!(out.contains("\"error\"") && out.contains("boom"), "{out}");
        assert!(!out.contains("finish_reason"));

        let incomplete = event(json!({
            "type": "response.incomplete",
            "response": {"status": "incomplete", "incomplete_details": {"reason": "max_output_tokens"}, "usage": {"input_tokens": 1, "output_tokens": 2}}
        }));
        let mut chat = Translator::new(Downstream::Chat, "gpt-6.3-astra", true);
        let out = chat.on_event(&incomplete);
        assert!(out.contains("\"finish_reason\":\"length\""), "{out}");
        assert!(
            out.lines()
                .filter_map(|line| line.strip_prefix("data: "))
                .filter_map(|data| serde_json::from_str::<Value>(data).ok())
                .any(|chunk| chunk["choices"] == json!([])
                    && chunk["usage"]["prompt_tokens"] == 1
                    && chunk["usage"]["completion_tokens"] == 2),
            "incomplete 也应发独立 usage 块：{out}"
        );
        let mut anthropic = Translator::new(Downstream::Anthropic, "gpt-6.3-astra", true);
        anthropic.start_stream();
        let out = anthropic.on_event(&incomplete);
        assert!(out.contains("\"stop_reason\":\"max_tokens\""), "{out}");
    }

    #[test]
    fn lite_rejects_hosted_tools_and_adjusts_image_parts() {
        let hosted =
            json!({"model": "gpt-6.3-astra", "input": "hi", "tools": [{"type": "web_search"}]});
        assert!(
            responses_body(&hosted)
                .unwrap_err()
                .message
                .contains("web_search")
        );
        let images = json!({
            "model": "gpt-6.3-astra",
            "input": [{"type": "message", "role": "user", "content": [
                {"type": "input_image", "image_url": "https://example.com/a.png"},
                {"type": "input_image", "image_url": "data:image/png;base64,AAAA", "detail": "low"},
                {"type": "input_image", "image_url": "data:image/png;base64,AAAA", "detail": "high"}
            ]}]
        });
        let payload = responses_body(&images).unwrap();
        let parts = payload["input"][1]["content"].as_array().unwrap();
        assert_eq!(parts[0]["type"], "input_text");
        assert_eq!(parts[1]["type"], "input_text");
        assert_eq!(parts[2]["type"], "input_image");
        assert!(parts[2].get("detail").is_none());
    }
}
