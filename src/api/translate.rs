//! Translating between the Anthropic Messages API and Chat Completions.
//!
//! Claude Code and the Anthropic SDK speak Messages; the upstream speaks Chat
//! Completions. Every conversion lives here as a pure function, so the two
//! directions can be tested without a network and a bug is localised to one file
//! rather than spread across the request path.

use serde_json::{Map, Value};

/// The response shape of a Messages error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnthropicErrorKind {
    /// The request itself is malformed.
    InvalidRequest,
    /// The credential is missing or wrong.
    Authentication,
    /// The credential is valid but not allowed.
    Permission,
    /// The route does not exist.
    NotFound,
    /// The caller is going too fast.
    RateLimit,
    /// The gateway or upstream is saturated.
    Overloaded,
    /// Anything else.
    Api,
}

impl AnthropicErrorKind {
    /// The wire name of this kind.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request_error",
            Self::Authentication => "authentication_error",
            Self::Permission => "permission_error",
            Self::NotFound => "not_found_error",
            Self::RateLimit => "rate_limit_error",
            Self::Overloaded => "overloaded_error",
            Self::Api => "api_error",
        }
    }

    /// Maps an HTTP status onto the Messages vocabulary.
    #[must_use]
    pub fn from_status(status: u16) -> Self {
        match status {
            400 | 422 => Self::InvalidRequest,
            401 => Self::Authentication,
            403 => Self::Permission,
            404 => Self::NotFound,
            429 => Self::RateLimit,
            503 | 529 => Self::Overloaded,
            _ => Self::Api,
        }
    }
}

/// Builds a Messages error body.
#[must_use]
pub fn anthropic_error_body(kind: AnthropicErrorKind, message: &str) -> Value {
    serde_json::json!({
        "type": "error",
        "error": {
            "type": kind.as_str(),
            "message": message,
        }
    })
}

/// Reads a string field from a JSON object, mapping anything else to an empty
/// string.
fn field(object: &Map<String, Value>, key: &str) -> String {
    object
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// Reads a string field, mapping anything else to an empty string.
fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// Reads a string field, mapping anything else to an empty string.
fn text_of(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

/// Serialises a tool input, keeping a string argument verbatim.
fn json_text(value: &Value) -> String {
    match value {
        Value::Null => "{}".to_owned(),
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).unwrap_or_else(|_| "{}".to_owned()),
    }
}

/// Parses a tool input into an object.
fn parse_tool_input(value: &Value) -> Value {
    match value {
        Value::Null => Value::Object(Map::new()),
        Value::Object(_) => value.clone(),
        Value::String(s) if s.is_empty() => Value::Object(Map::new()),
        Value::String(s) => {
            serde_json::from_str::<Value>(s).unwrap_or_else(|_| serde_json::json!({"raw": s}))
        }
        other => serde_json::json!({"value": other}),
    }
}

/// Flattens one Anthropic content block into text.
fn block_text(block: &Value) -> String {
    if let Some(direct) = block.get("text").and_then(Value::as_str) {
        return direct.to_owned();
    }
    if let Some(nested) = block.get("content") {
        return content_to_text(nested, None);
    }
    String::new()
}

/// Flattens an Anthropic content value into text.
fn content_to_text(value: &Value, is_error: Option<bool>) -> String {
    let joined = match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                let Some(object) = item.as_object() else {
                    if let Some(s) = item.as_str() {
                        parts.push(s.to_owned());
                    }
                    continue;
                };
                match object.get("type").and_then(Value::as_str).unwrap_or("") {
                    "image" => parts.push(image_part(item).to_string()),
                    "document" => parts.push(document_text(item)),
                    _ => parts.push(block_text(item)),
                }
            }
            parts.join("")
        }
        Value::Object(_) => block_text(value),
        other => text_of(other),
    };
    if is_error == Some(true) {
        return format!("error: {joined}");
    }
    joined
}

/// Turns an Anthropic image block into a Chat Completions `image_url` part.
fn image_part(block: &Value) -> Value {
    let source = block.get("source");
    let url = source.and_then(|s| match text(s, "type").as_str() {
        "base64" => {
            let media = text(s, "media_type");
            let media = if media.is_empty() {
                "image/png".to_owned()
            } else {
                media
            };
            let data = text(s, "data");
            Some(format!("data:{media};base64,{data}"))
        }
        "url" | "file" => {
            let candidate = text(s, "url");
            if candidate.is_empty() {
                text_opt(s, "file_id")
            } else {
                Some(candidate)
            }
        }
        _ => None,
    });
    serde_json::json!({
        "type": "image_url",
        "image_url": {"url": url.unwrap_or_default()},
    })
}

/// Reads an optional string field.
fn text_opt(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// Flattens an Anthropic document block into text.
fn document_text(block: &Value) -> String {
    let title = text(block, "title");
    let source = block.get("source");
    let body = source.map(|s| match text(s, "type").as_str() {
        "text" => text(s, "data"),
        "content" => content_to_text(s.get("content").unwrap_or(&Value::Null), None),
        "base64" => {
            let media = text(s, "media_type");
            let media = if media.is_empty() {
                "application/octet-stream".to_owned()
            } else {
                media
            };
            format!("[document {media} omitted]")
        }
        "url" => text(s, "url"),
        "file" => {
            let candidate = text(s, "file_id");
            if candidate.is_empty() {
                text(s, "url")
            } else {
                candidate
            }
        }
        _ => String::new(),
    });
    if title.is_empty() {
        body.unwrap_or_default()
    } else {
        format!("{title}\n{}", body.unwrap_or_default())
    }
}

/// Maps an Anthropic `tool_choice` onto the `OpenAI` shape.
fn tool_choice(value: &Value) -> Option<Value> {
    match value {
        Value::String(s) => {
            let mapped = match s.as_str() {
                "auto" => "auto",
                "any" | "required" => "required",
                "none" => "none",
                other => other,
            };
            Some(Value::String(mapped.to_owned()))
        }
        Value::Object(object) => match text_of(object.get("type").unwrap_or(&Value::Null)).as_str()
        {
            "auto" => Some(Value::String("auto".to_owned())),
            "any" => Some(Value::String("required".to_owned())),
            "none" => Some(Value::String("none".to_owned())),
            "tool" => {
                let name = object.get("name").and_then(Value::as_str).unwrap_or("");
                Some(serde_json::json!({
                    "type": "function",
                    "function": {"name": name},
                }))
            }
            _ => None,
        },
        _ => None,
    }
}

/// Converts an Anthropic tool list into the `OpenAI` shape.
///
/// Returns the converted tools and the names of the server tools that were
/// skipped, so the caller can tell the model not to call them.
fn tools_to_chat(tools: &Value) -> (Vec<Value>, Vec<String>) {
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    let Some(items) = tools.as_array() else {
        return (out, skipped);
    };
    for item in items {
        let Some(object) = item.as_object() else {
            continue;
        };
        if object.get("function").and_then(Value::as_object).is_some() {
            out.push(item.clone());
            continue;
        }
        let name = text(item, "name");
        let name = if name.is_empty() {
            text(item, "type")
        } else {
            name
        };
        let schema = object
            .get("input_schema")
            .or_else(|| object.get("parameters"));
        let Some(schema) = schema else {
            if !name.is_empty() {
                skipped.push(name);
            }
            continue;
        };
        let mut function = Map::new();
        function.insert("name".to_owned(), Value::String(name));
        if let Some(description) = item.get("description") {
            function.insert("description".to_owned(), description.clone());
        }
        function.insert("parameters".to_owned(), schema.clone());
        out.push(serde_json::json!({"type": "function", "function": function}));
    }
    (out, skipped)
}

/// Derives the reasoning effort a Messages request implies.
fn effort_from_messages(payload: &Value) -> Option<String> {
    if let Some(config) = payload.get("output_config").and_then(Value::as_object) {
        let effort = config.get("effort").and_then(Value::as_str).unwrap_or("");
        if !effort.is_empty() {
            return Some(effort.to_owned());
        }
    }
    let thinking = payload.get("thinking").and_then(Value::as_object)?;
    let kind = thinking.get("type").and_then(Value::as_str).unwrap_or("");
    match kind.to_ascii_lowercase().as_str() {
        "disabled" => Some("none".to_owned()),
        "enabled" => {
            let budget = thinking
                .get("budget_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            if budget <= 0 {
                return None;
            }
            let level = if budget >= 32_000 {
                "xhigh"
            } else if budget >= 16_000 {
                "high"
            } else if budget >= 8_000 {
                "medium"
            } else {
                "low"
            };
            Some(level.to_owned())
        }
        _ => None,
    }
}

/// Converts one Anthropic content array into Chat Completions messages.
fn blocks_to_messages(role: &str, blocks: &[Value]) -> Vec<Value> {
    let mut tool_calls = Vec::new();
    let mut tool_messages = Vec::new();
    let mut parts = Vec::new();
    let mut texts = Vec::new();
    let mut has_non_text = false;

    for block in blocks {
        let Some(object) = block.as_object() else {
            continue;
        };
        match text_of(object.get("type").unwrap_or(&Value::Null)).as_str() {
            "thinking" | "redacted_thinking" => {}
            "tool_use" | "server_tool_use" => tool_calls.push(serde_json::json!({
                "id": text(block, "id"),
                "type": "function",
                "function": {
                    "name": text(block, "name"),
                    "arguments": json_text(block.get("input").unwrap_or(&Value::Null)),
                },
            })),
            "tool_result" => tool_messages.push(serde_json::json!({
                "role": "tool",
                "tool_call_id": text(block, "tool_use_id"),
                "content": tool_result_content(block),
            })),
            "image" => {
                let part = image_part(block);
                let has_url = part
                    .get("image_url")
                    .and_then(|u| u.get("url"))
                    .and_then(Value::as_str)
                    .is_some_and(|url| !url.is_empty());
                if has_url {
                    has_non_text = true;
                    parts.push(part);
                }
            }
            "document" => {
                has_non_text = true;
                let flattened = document_text(block);
                if !flattened.is_empty() {
                    parts.push(serde_json::json!({"type": "text", "text": flattened}));
                }
            }
            _ => {
                let flattened = block_text(block);
                texts.push(flattened.clone());
                parts.push(serde_json::json!({"type": "text", "text": flattened}));
            }
        }
    }

    let mut out = tool_messages;
    if tool_calls.is_empty() && texts.is_empty() && !has_non_text {
        return out;
    }
    let mut message = Map::new();
    message.insert("role".to_owned(), Value::String(role.to_owned()));
    if !tool_calls.is_empty() {
        message.insert("tool_calls".to_owned(), Value::Array(tool_calls));
    }
    if has_non_text {
        message.insert("content".to_owned(), Value::Array(parts));
    } else {
        message.insert("content".to_owned(), Value::String(texts.join("")));
    }
    out.push(Value::Object(message));
    out
}

/// Builds a tool result body without flattening images into base64 text.
fn tool_result_content(block: &Value) -> Value {
    let is_error = block.get("is_error").and_then(Value::as_bool);
    let content = block.get("content").unwrap_or(&Value::Null);
    let Some(items) = content.as_array() else {
        return Value::String(content_to_text(content, is_error));
    };
    let mut parts = Vec::new();
    let mut has_image = false;
    for item in items {
        let Some(object) = item.as_object() else {
            if let Some(s) = item.as_str() {
                parts.push(serde_json::json!({"type": "text", "text": s}));
            }
            continue;
        };
        match text_of(object.get("type").unwrap_or(&Value::Null)).as_str() {
            "image" => {
                let part = image_part(item);
                let has_url = part
                    .get("image_url")
                    .and_then(|u| u.get("url"))
                    .and_then(Value::as_str)
                    .is_some_and(|url| !url.is_empty());
                if has_url {
                    has_image = true;
                    parts.push(part);
                } else {
                    parts.push(
                        serde_json::json!({"type": "text", "text": "[image omitted: no data]"}),
                    );
                }
            }
            "document" => {
                parts.push(serde_json::json!({"type": "text", "text": document_text(item)}));
            }
            _ => {
                let flattened = block_text(item);
                if !flattened.is_empty() {
                    parts.push(serde_json::json!({"type": "text", "text": flattened}));
                }
            }
        }
    }
    if !has_image {
        let joined = parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("");
        return Value::String(if is_error == Some(true) {
            format!("error: {joined}")
        } else {
            joined
        });
    }
    if is_error == Some(true) {
        parts.insert(0, serde_json::json!({"type": "text", "text": "error:"}));
    }
    Value::Array(parts)
}

/// Flattens an Anthropic system prompt into one string.
fn system_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Translates an Anthropic Messages request into a Chat Completions request.
///
/// # Errors
///
/// Returns an error when the payload is not an object, has no model, or carries
/// no messages.
pub fn messages_to_chat(payload: &Value) -> Result<Value, String> {
    let Some(object) = payload.as_object() else {
        return Err("request body must be a JSON object".to_owned());
    };
    let model = field(object, "model");
    if model.trim().is_empty() {
        return Err("model is required".to_owned());
    }
    let Some(messages_in) = object.get("messages").and_then(Value::as_array) else {
        return Err("messages must be a list".to_owned());
    };
    if messages_in.is_empty() {
        return Err("messages must not be empty".to_owned());
    }

    let mut chat = Map::new();
    chat.insert("model".to_owned(), Value::String(model));
    apply_scalars(object, &mut chat);
    apply_tools(object, &mut chat);
    let skipped = tools_to_chat(object.get("tools").unwrap_or(&Value::Null)).1;

    let mut system = system_text(object.get("system").unwrap_or(&Value::Null));
    if !skipped.is_empty() {
        let note = format!(
            "These Anthropic server tools are not available here: {}. Do not call them.",
            skipped.join(", ")
        );
        system = if system.is_empty() {
            note
        } else {
            format!("{system}\n{note}")
        };
    }
    let mut messages = Vec::new();
    if !system.is_empty() {
        messages.push(serde_json::json!({"role": "system", "content": system}));
    }
    for (index, item) in messages_in.iter().enumerate() {
        let Some(_) = item.as_object() else {
            continue;
        };
        let role = text(item, "role");
        let role = if role.is_empty() {
            "user".to_owned()
        } else {
            role
        };
        let content = item.get("content").unwrap_or(&Value::Null);
        if role == "system" || role == "developer" {
            // Claude Code carries system messages inside `messages`; the
            // upstream knows the system role, so the message stays where the
            // client put it rather than failing the whole request.
            let flattened = system_text(content);
            let flattened = if flattened.is_empty() {
                content_to_text(content, None)
            } else {
                flattened
            };
            if !flattened.is_empty() {
                messages.push(serde_json::json!({"role": "system", "content": flattened}));
            }
            continue;
        }
        if role != "user" && role != "assistant" {
            return Err(format!(
                "messages[{index}].role {role:?} must be user or assistant; pass a system prompt in the top-level system field"
            ));
        }
        match content {
            Value::String(_) => messages.push(item.clone()),
            Value::Array(items) => messages.extend(blocks_to_messages(&role, items)),
            Value::Null => {}
            other => {
                let flattened = text_of(other);
                if !flattened.is_empty() {
                    messages.push(serde_json::json!({"role": role, "content": flattened}));
                }
            }
        }
    }
    chat.insert("messages".to_owned(), Value::Array(messages));
    Ok(Value::Object(chat))
}

/// Carries the scalar fields the two protocols share.
fn apply_scalars(object: &Map<String, Value>, chat: &mut Map<String, Value>) {
    for key in ["temperature", "top_p"] {
        if let Some(value) = object.get(key)
            && !value.is_null()
        {
            chat.insert(key.to_owned(), value.clone());
        }
    }
    if let Some(max_tokens) = object.get("max_tokens")
        && !max_tokens.is_null()
    {
        chat.insert("max_tokens".to_owned(), max_tokens.clone());
    }
    if let Some(stream) = object.get("stream")
        && !stream.is_null()
    {
        chat.insert(
            "stream".to_owned(),
            Value::Bool(stream.as_bool().unwrap_or(false)),
        );
    }
    if let Some(stops) = object.get("stop_sequences").and_then(Value::as_array)
        && !stops.is_empty()
    {
        chat.insert("stop".to_owned(), Value::Array(stops.clone()));
    }
    if let Some(metadata) = object.get("metadata").and_then(Value::as_object)
        && let Some(user) = metadata.get("user_id")
        && !user.is_null()
    {
        chat.insert("user".to_owned(), user.clone());
    }
}

/// Carries the tool fields across, mapping both shapes.
fn apply_tools(object: &Map<String, Value>, chat: &mut Map<String, Value>) {
    let (tools, _skipped) = tools_to_chat(object.get("tools").unwrap_or(&Value::Null));
    if !tools.is_empty() {
        chat.insert("tools".to_owned(), Value::Array(tools));
    }
    if let Some(choice) = object.get("tool_choice")
        && let Some(mapped) = tool_choice(choice)
    {
        chat.insert("tool_choice".to_owned(), mapped);
    }
    if let Some(raw) = object.get("tool_choice").and_then(Value::as_object)
        && raw
            .get("disable_parallel_tool_use")
            .and_then(Value::as_bool)
            == Some(true)
    {
        chat.insert("parallel_tool_calls".to_owned(), Value::Bool(false));
    }
    if let Some(effort) = effort_from_messages(&Value::Object(object.clone())) {
        chat.insert("reasoning_effort".to_owned(), Value::String(effort));
    }
}

/// Reads an integer field, mapping anything else to zero.
fn as_int(value: Option<&Value>) -> i64 {
    value.and_then(Value::as_i64).unwrap_or(0)
}

/// Builds the Anthropic usage block from an `OpenAI` usage block.
#[must_use]
pub fn anthropic_usage(usage: Option<&Value>) -> Value {
    let mut out = Map::new();
    out.insert("input_tokens".to_owned(), Value::from(0));
    out.insert("cache_creation_input_tokens".to_owned(), Value::from(0));
    out.insert("cache_read_input_tokens".to_owned(), Value::from(0));
    out.insert("output_tokens".to_owned(), Value::from(0));
    let Some(usage) = usage.and_then(Value::as_object) else {
        return Value::Object(out);
    };
    let prompt = as_int(usage.get("prompt_tokens"));
    out.insert(
        "output_tokens".to_owned(),
        Value::from(as_int(usage.get("completion_tokens"))),
    );
    let cached = usage
        .get("prompt_cache_hit_tokens")
        .or_else(|| {
            usage
                .get("prompt_tokens_details")
                .and_then(|d| d.get("cached_tokens"))
        })
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let cache_creation = as_int(usage.get("prompt_cache_write_tokens"));
    out.insert("cache_read_input_tokens".to_owned(), Value::from(cached));
    out.insert(
        "cache_creation_input_tokens".to_owned(),
        Value::from(cache_creation),
    );
    // The upstream's `prompt_tokens` already counts the cached prefix; echoing it
    // as `input_tokens` would count the cache twice and make the context window
    // look fuller than it is.
    out.insert(
        "input_tokens".to_owned(),
        Value::from((prompt - cached - cache_creation).max(0)),
    );
    if let Some(tier) = usage.get("service_tier").and_then(Value::as_str) {
        out.insert("service_tier".to_owned(), Value::String(tier.to_owned()));
    }
    Value::Object(out)
}

/// Maps an `OpenAI` finish reason onto an Anthropic stop reason.
#[must_use]
pub fn anthropic_stop_reason(finish: Option<&str>) -> &'static str {
    match finish.unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "length" => "max_tokens",
        "tool_calls" | "function_call" => "tool_use",
        "content_filter" | "refusal" => "refusal",
        _ => "end_turn",
    }
}

/// Builds a Messages id from a Chat Completions id.
fn message_id(value: &str) -> String {
    if value.is_empty() {
        format!("msg_{}", uuid::Uuid::new_v4().simple())
    } else if value.starts_with("msg_") {
        value.to_owned()
    } else {
        format!("msg_{value}")
    }
}

/// Folds one Chat Completions object into an Anthropic Messages object.
#[must_use]
pub fn chat_to_messages(object: &Value) -> Value {
    let choices = object.get("choices").and_then(Value::as_array);
    let first = choices.and_then(|c| c.first()).and_then(Value::as_object);
    let message = first
        .and_then(|c| c.get("message"))
        .and_then(Value::as_object);
    let finish = first
        .and_then(|c| c.get("finish_reason"))
        .and_then(Value::as_str)
        .unwrap_or("");

    let mut content = Vec::new();
    if let Some(message) = message {
        // The upstream thinking trace becomes a native thinking block so clients
        // such as Claude Code can render it.
        let reasoning = message
            .get("reasoning_content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if !reasoning.is_empty() {
            content.push(serde_json::json!({"type": "thinking", "thinking": reasoning}));
        }
        let body = message.get("content").unwrap_or(&Value::Null);
        let flattened = match body {
            Value::Array(parts) => parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(""),
            other => text_of(other),
        };
        if !flattened.is_empty() {
            content.push(serde_json::json!({"type": "text", "text": flattened}));
        }
        if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                let function = call.get("function").and_then(Value::as_object);
                let id = text(call, "id");
                let id = if id.is_empty() {
                    format!("toolu_{}", uuid::Uuid::new_v4().simple())
                } else {
                    id
                };
                let name = function
                    .and_then(|f| f.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let input = parse_tool_input(
                    function
                        .and_then(|f| f.get("arguments"))
                        .unwrap_or(&Value::Null),
                );
                content.push(serde_json::json!({
                    "type": "tool_use",
                    "id": id,
                    "name": name,
                    "input": input,
                }));
            }
        }
    }

    serde_json::json!({
        "id": message_id(text(object, "id").as_str()),
        "type": "message",
        "role": "assistant",
        "model": text(object, "model"),
        "content": content,
        "stop_reason": anthropic_stop_reason(Some(finish)),
        "stop_sequence": Value::Null,
        "usage": anthropic_usage(object.get("usage")),
    })
}

/// Estimates the input tokens of a Messages request.
///
/// The upstream has no Anthropic tokenizer, so this is a character estimate, not
/// an official count.
#[must_use]
pub fn estimate_input_tokens(chat: &Value) -> i64 {
    let mut total = 0i64;
    if let Some(messages) = chat.get("messages").and_then(Value::as_array) {
        for message in messages {
            total += estimate_text(&serde_json::to_string(message).unwrap_or_default());
            if let Some(calls) = message.get("tool_calls") {
                total += estimate_text(&serde_json::to_string(calls).unwrap_or_default());
            }
        }
    }
    if let Some(tools) = chat.get("tools") {
        total += estimate_text(&serde_json::to_string(tools).unwrap_or_default());
    }
    total
}

/// Estimates the token count of one text.
fn estimate_text(text: &str) -> i64 {
    if text.is_empty() {
        return 0;
    }
    let total = i64::try_from(text.chars().count()).unwrap_or(i64::MAX);
    let cjk = i64::try_from(text.chars().filter(|c| !c.is_ascii()).count()).unwrap_or(i64::MAX);
    let other = total.saturating_sub(cjk);
    cjk + (other.saturating_mul(10) / 36).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(payload: &str) -> Value {
        let value: Value = serde_json::from_str(payload).unwrap_or(Value::Null);
        messages_to_chat(&value).unwrap_or_else(|err| panic!("{err}"))
    }

    #[test]
    fn a_model_is_required() {
        let value = serde_json::json!({"messages": [{"role": "user", "content": "hi"}]});
        assert!(messages_to_chat(&value).is_err());
    }

    #[test]
    fn messages_are_required() {
        let value = serde_json::json!({"model": "m"});
        assert!(messages_to_chat(&value).is_err());
        let empty = serde_json::json!({"model": "m", "messages": []});
        assert!(messages_to_chat(&empty).is_err());
    }

    #[test]
    fn a_string_system_becomes_a_system_message() {
        let out =
            chat(r#"{"model":"m","system":"be nice","messages":[{"role":"user","content":"hi"}]}"#);
        assert_eq!(out["messages"][0]["role"], "system");
        assert_eq!(out["messages"][0]["content"], "be nice");
    }

    #[test]
    fn an_array_system_is_joined() {
        let out = chat(
            r#"{"model":"m","system":[{"type":"text","text":"a"},{"type":"text","text":"b"}],"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["messages"][0]["content"], "a\nb");
    }

    #[test]
    fn a_system_message_inside_messages_survives() {
        let out = chat(
            r#"{"model":"m","messages":[{"role":"system","content":"mid"},{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["messages"][0]["content"], "mid");
        assert_eq!(out["messages"].as_array().map_or(0, Vec::len), 2);
    }

    #[test]
    fn a_non_user_assistant_role_is_refused() {
        let value =
            serde_json::json!({"model": "m", "messages": [{"role": "tool", "content": "x"}]});
        let err = messages_to_chat(&value)
            .err()
            .unwrap_or_else(|| panic!("expected a refusal"));
        assert!(err.contains("must be user or assistant"), "{err}");
    }

    #[test]
    fn tool_use_becomes_a_tool_call() {
        let out = chat(
            r#"{"model":"m","messages":[{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"f","input":{"a":1}}]}]}"#,
        );
        assert_eq!(out["messages"][0]["tool_calls"][0]["id"], "t1");
        assert_eq!(out["messages"][0]["tool_calls"][0]["function"]["name"], "f");
        assert_eq!(
            out["messages"][0]["tool_calls"][0]["function"]["arguments"],
            "{\"a\":1}"
        );
        assert_eq!(out["messages"][0]["content"], "");
    }

    #[test]
    fn a_string_tool_input_is_kept_verbatim() {
        let out = chat(
            r#"{"model":"m","messages":[{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"f","input":"{\"a\":1}"}]}]}"#,
        );
        assert_eq!(
            out["messages"][0]["tool_calls"][0]["function"]["arguments"],
            "{\"a\":1}"
        );
    }

    #[test]
    fn tool_result_becomes_a_tool_message() {
        let out = chat(
            r#"{"model":"m","messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"done"}]}]}"#,
        );
        assert_eq!(out["messages"][0]["role"], "tool");
        assert_eq!(out["messages"][0]["tool_call_id"], "t1");
        assert_eq!(out["messages"][0]["content"], "done");
    }

    #[test]
    fn an_error_tool_result_is_prefixed() {
        let out = chat(
            r#"{"model":"m","messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"boom","is_error":true}]}]}"#,
        );
        assert_eq!(out["messages"][0]["content"], "error: boom");
    }

    #[test]
    fn a_base64_image_becomes_a_data_url() {
        let out = chat(
            r#"{"model":"m","messages":[{"role":"user","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"QUJD"}}]}]}"#,
        );
        let parts = out["messages"][0]["content"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        assert_eq!(parts[0]["type"], "image_url");
        assert_eq!(parts[0]["image_url"]["url"], "data:image/png;base64,QUJD");
    }

    #[test]
    fn a_url_image_becomes_an_image_url() {
        let out = chat(
            r#"{"model":"m","messages":[{"role":"user","content":[{"type":"image","source":{"type":"url","url":"https://x/y.png"}}]}]}"#,
        );
        assert_eq!(
            out["messages"][0]["content"][0]["image_url"]["url"],
            "https://x/y.png"
        );
    }

    #[test]
    fn a_document_is_flattened_into_text() {
        let out = chat(
            r#"{"model":"m","messages":[{"role":"user","content":[{"type":"document","title":"T","source":{"type":"text","data":"body"}}]}]}"#,
        );
        // A document is non-text content, so the message keeps the structured
        // parts array rather than collapsing to a bare string.
        let parts = out["messages"][0]["content"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0]["type"], "text");
        assert_eq!(parts[0]["text"], "T\nbody");
    }

    #[test]
    fn thinking_blocks_are_dropped() {
        let out = chat(
            r#"{"model":"m","messages":[{"role":"assistant","content":[{"type":"thinking","thinking":"secret"},{"type":"text","text":"hi"}]}]}"#,
        );
        assert_eq!(out["messages"][0]["content"], "hi");
    }

    #[test]
    fn sampling_and_limits_are_carried_over() {
        let out = chat(
            r#"{"model":"m","max_tokens":99,"temperature":0.4,"top_p":0.9,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["max_tokens"], 99);
        assert_eq!(out["temperature"], 0.4);
        assert_eq!(out["top_p"], 0.9);
        assert_eq!(out["stream"], true);
    }

    #[test]
    fn stop_sequences_become_stop() {
        let out = chat(
            r#"{"model":"m","stop_sequences":["END"],"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["stop"], serde_json::json!(["END"]));
    }

    #[test]
    fn a_user_id_in_metadata_becomes_user() {
        let out = chat(
            r#"{"model":"m","metadata":{"user_id":"u9"},"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["user"], "u9");
    }

    #[test]
    fn tools_are_converted() {
        let out = chat(
            r#"{"model":"m","tools":[{"name":"f","description":"d","input_schema":{"type":"object"}}],"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["tools"][0]["type"], "function");
        assert_eq!(out["tools"][0]["function"]["name"], "f");
        assert_eq!(out["tools"][0]["function"]["parameters"]["type"], "object");
    }

    #[test]
    fn an_already_openai_tool_is_left_alone() {
        let out = chat(
            r#"{"model":"m","tools":[{"type":"function","function":{"name":"f","parameters":{}}}],"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["tools"][0]["function"]["name"], "f");
    }

    #[test]
    fn a_server_tool_is_skipped_and_reported() {
        let out = chat(
            r#"{"model":"m","system":"sys","tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert!(out.get("tools").is_none());
        assert!(
            out["messages"][0]["content"]
                .as_str()
                .unwrap_or("")
                .contains("web_search")
        );
    }

    #[test]
    fn tool_choice_strings_are_mapped() {
        for (input, expected) in [
            ("auto", "auto"),
            ("any", "required"),
            ("required", "required"),
            ("none", "none"),
        ] {
            let payload = format!(
                r#"{{"model":"m","tool_choice":"{input}","messages":[{{"role":"user","content":"hi"}}]}}"#
            );
            let out = chat(&payload);
            assert_eq!(out["tool_choice"], expected);
        }
    }

    #[test]
    fn a_named_tool_choice_becomes_a_function() {
        let out = chat(
            r#"{"model":"m","tool_choice":{"type":"tool","name":"f"},"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["tool_choice"]["function"]["name"], "f");
    }

    #[test]
    fn disable_parallel_tool_use_is_carried() {
        let out = chat(
            r#"{"model":"m","tool_choice":{"type":"auto","disable_parallel_tool_use":true},"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["parallel_tool_calls"], false);
    }

    #[test]
    fn a_thinking_budget_maps_to_an_effort() {
        for (budget, expected) in [
            (40_000, "xhigh"),
            (20_000, "high"),
            (9_000, "medium"),
            (100, "low"),
        ] {
            let payload = format!(
                r#"{{"model":"m","thinking":{{"type":"enabled","budget_tokens":{budget}}},"messages":[{{"role":"user","content":"hi"}}]}}"#
            );
            let out = chat(&payload);
            assert_eq!(out["reasoning_effort"], expected);
        }
    }

    #[test]
    fn disabled_thinking_maps_to_none() {
        let out = chat(
            r#"{"model":"m","thinking":{"type":"disabled"},"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["reasoning_effort"], "none");
    }

    #[test]
    fn an_output_config_effort_wins() {
        let out = chat(
            r#"{"model":"m","output_config":{"effort":"high"},"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["reasoning_effort"], "high");
    }

    #[test]
    fn error_kinds_map_from_status() {
        assert_eq!(
            AnthropicErrorKind::from_status(400).as_str(),
            "invalid_request_error"
        );
        assert_eq!(
            AnthropicErrorKind::from_status(401).as_str(),
            "authentication_error"
        );
        assert_eq!(
            AnthropicErrorKind::from_status(403).as_str(),
            "permission_error"
        );
        assert_eq!(
            AnthropicErrorKind::from_status(404).as_str(),
            "not_found_error"
        );
        assert_eq!(
            AnthropicErrorKind::from_status(429).as_str(),
            "rate_limit_error"
        );
        assert_eq!(
            AnthropicErrorKind::from_status(529).as_str(),
            "overloaded_error"
        );
        assert_eq!(AnthropicErrorKind::from_status(500).as_str(), "api_error");
    }

    #[test]
    fn an_error_body_has_the_right_shape() {
        let body = anthropic_error_body(AnthropicErrorKind::RateLimit, "slow down");
        assert_eq!(body["type"], "error");
        assert_eq!(body["error"]["type"], "rate_limit_error");
        assert_eq!(body["error"]["message"], "slow down");
    }

    #[test]
    fn usage_subtracts_the_cached_prefix() {
        let usage = serde_json::json!({
            "prompt_tokens": 100,
            "completion_tokens": 20,
            "prompt_cache_hit_tokens": 60,
        });
        let out = anthropic_usage(Some(&usage));
        assert_eq!(out["input_tokens"], 40);
        assert_eq!(out["output_tokens"], 20);
        assert_eq!(out["cache_read_input_tokens"], 60);
    }

    #[test]
    fn an_absent_usage_is_all_zeroes() {
        let out = anthropic_usage(None);
        assert_eq!(out["input_tokens"], 0);
        assert_eq!(out["output_tokens"], 0);
    }

    #[test]
    fn stop_reasons_map_onto_the_anthropic_vocabulary() {
        assert_eq!(anthropic_stop_reason(Some("length")), "max_tokens");
        assert_eq!(anthropic_stop_reason(Some("tool_calls")), "tool_use");
        assert_eq!(anthropic_stop_reason(Some("content_filter")), "refusal");
        assert_eq!(anthropic_stop_reason(Some("stop")), "end_turn");
        assert_eq!(anthropic_stop_reason(None), "end_turn");
    }

    #[test]
    fn a_chat_object_folds_into_a_message() {
        let object = serde_json::json!({
            "id": "abc",
            "model": "m",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "reasoning_content": "think",
                    "content": "hello",
                    "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "f", "arguments": "{\"a\":1}"}}],
                },
                "finish_reason": "tool_calls",
            }],
            "usage": {"prompt_tokens": 10, "completion_tokens": 3, "total_tokens": 13},
        });
        let message = chat_to_messages(&object);
        assert_eq!(message["id"], "msg_abc");
        assert_eq!(message["role"], "assistant");
        assert_eq!(message["stop_reason"], "tool_use");
        let content = message["content"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(content[0]["type"], "thinking");
        assert_eq!(content[1]["type"], "text");
        assert_eq!(content[2]["type"], "tool_use");
        assert_eq!(content[2]["input"]["a"], 1);
        assert_eq!(message["usage"]["input_tokens"], 10);
    }

    #[test]
    fn an_empty_completion_has_no_content_blocks() {
        let object = serde_json::json!({"id": "", "model": "m", "choices": [{"message": {"role": "assistant", "content": ""}, "finish_reason": "stop"}]});
        let message = chat_to_messages(&object);
        assert_eq!(message["content"].as_array().map_or(0, Vec::len), 0);
        assert!(message["id"].as_str().unwrap_or("").starts_with("msg_"));
    }

    #[test]
    fn a_string_tool_argument_is_parsed() {
        let object = serde_json::json!({
            "id": "x", "model": "m",
            "choices": [{"message": {"role": "assistant", "tool_calls": [{"id": "c", "function": {"name": "f", "arguments": "not json"}}]}, "finish_reason": "tool_calls"}],
        });
        let message = chat_to_messages(&object);
        assert_eq!(message["content"][0]["input"]["raw"], "not json");
    }

    #[test]
    fn input_tokens_are_estimated_when_absent() {
        let chat =
            serde_json::json!({"model": "m", "messages": [{"role": "user", "content": "hello"}]});
        assert!(estimate_input_tokens(&chat) > 0);
        assert_eq!(estimate_input_tokens(&serde_json::json!({})), 0);
    }
}
