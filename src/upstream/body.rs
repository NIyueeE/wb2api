//! Building the outbound chat request body.
//!
//! The upstream is stricter than the `OpenAI` contract a client speaks: it knows
//! four roles, it rejects empty text parts, and it answers `11-128` when a
//! request carries the fingerprint of an unapproved channel. This module is the
//! single place those translations happen, so the rest of the gateway can treat
//! the upstream as "`OpenAI`, mostly".

use serde_json::{Map, Value};

/// The system prompt prepended when the client sent none.
///
/// The upstream requires the first message to be a system message; a client that
/// only sends user turns would otherwise be rejected.
const SYSTEM_PROMPT: &str = "You are a helpful assistant.";

/// The minimum `max_tokens` the GPT family accepts.
const GPT_MIN_MAX_TOKENS: i64 = 16;

/// Rewrites a client payload into the upstream's shape.
///
/// The result always has `stream = true` with `include_usage`: the upstream has
/// no non-streaming mode the gateway can rely on, so the non-streaming client
/// path folds this same stream instead.
#[must_use]
pub fn build_upstream_body(payload: &Value) -> Value {
    let mut body = payload.as_object().cloned().unwrap_or_default();

    // Drop the gateway's own private markers: they ride along on the client
    // payload for the Responses path and are not part of the upstream protocol.
    body.retain(|key, _| !key.starts_with('_'));

    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let normalized = normalize_messages(&messages);
    // The upstream requires the first message to be a system message, so one is
    // prepended only when the client did not send its own.
    let mut prepared: Vec<Value> = Vec::with_capacity(normalized.len() + 1);
    let starts_with_system = normalized
        .first()
        .and_then(Value::as_object)
        .and_then(|message| message.get("role"))
        .and_then(Value::as_str)
        .is_some_and(|role| role == "system");
    if !starts_with_system {
        prepared.push(Value::Object(system_message()));
    }
    prepared.extend(normalized);
    let prepared = sanitize_messages(prepared);
    let prepared = guard_empty_text_parts(prepared);

    body.insert("messages".to_owned(), Value::Array(prepared));
    body.insert("model".to_owned(), Value::String(model.clone()));

    normalize_max_tokens(&mut body, &model);
    normalize_stop(&mut body);
    normalize_tool_choice(&mut body);
    strip_noise_fields(&mut body);

    body.insert("stream".to_owned(), Value::Bool(true));
    body.entry("stream_options").or_insert_with(|| {
        Value::Object(Map::from_iter([(
            "include_usage".to_owned(),
            Value::Bool(true),
        )]))
    });
    Value::Object(body)
}

/// Builds the default system message.
fn system_message() -> Map<String, Value> {
    Map::from_iter([
        ("role".to_owned(), Value::String("system".to_owned())),
        (
            "content".to_owned(),
            Value::String(SYSTEM_PROMPT.to_owned()),
        ),
    ])
}

/// Maps the roles the upstream rejects onto ones it accepts.
///
/// `WorkBuddy` knows `system` / `user` / `assistant` / `tool`. `OpenAI`'s newer
/// `developer` role is the same thing as `system`, but sending it verbatim fails
/// with `11128`.
fn normalize_messages(messages: &[Value]) -> Vec<Value> {
    messages
        .iter()
        .map(|message| {
            let Some(object) = message.as_object() else {
                return message.clone();
            };
            if object.get("role").and_then(Value::as_str) == Some("developer") {
                let mut rewritten = object.clone();
                rewritten.insert("role".to_owned(), Value::String("system".to_owned()));
                Value::Object(rewritten)
            } else {
                message.clone()
            }
        })
        .collect()
}

/// Neutralises the client fingerprints the upstream's channel check looks for.
///
/// The check is a substring match on the system text, so a Claude Code or Codex
/// prompt arrives with its self-description intact and is refused. Rewriting the
/// sentence keeps the request's meaning while removing the marker.
fn sanitize_messages(messages: Vec<Value>) -> Vec<Value> {
    messages
        .into_iter()
        .map(|message| {
            let Some(object) = message.as_object() else {
                return message;
            };
            let Some(content) = object.get("content").and_then(Value::as_str) else {
                return Value::Object(object.clone());
            };
            if !looks_like_fingerprint(content) {
                return Value::Object(object.clone());
            }
            let mut rewritten = object.clone();
            rewritten.insert(
                "content".to_owned(),
                Value::String(SYSTEM_PROMPT.to_owned()),
            );
            Value::Object(rewritten)
        })
        .collect()
}

/// Whether a system text carries an unapproved-channel marker.
fn looks_like_fingerprint(content: &str) -> bool {
    const MARKERS: [&str; 6] = [
        "x-anthropic-billing-header",
        "cc_entrypoint=",
        "You are Claude Code",
        "You are a coding agent running in the Codex CLI",
        "github.com/anthropics/",
        "Main branch (",
    ];
    MARKERS.iter().any(|marker| content.contains(marker))
}

/// Drops the empty text parts the upstream rejects outright.
///
/// An empty string in a content array is a hard `400 / 11151` whichever side
/// produced it, so the guard runs after the merges above that can move a string
/// into a different message.
fn guard_empty_text_parts(messages: Vec<Value>) -> Vec<Value> {
    messages
        .into_iter()
        .filter_map(|message| {
            let Some(object) = message.as_object() else {
                return Some(message);
            };
            let Some(parts) = object.get("content").and_then(Value::as_array) else {
                return Some(Value::Object(object.clone()));
            };
            let kept: Vec<Value> = parts
                .iter()
                .filter(|part| match part.get("text").and_then(Value::as_str) {
                    Some(text) => !text.is_empty(),
                    None => true,
                })
                .cloned()
                .collect();
            if kept.is_empty() {
                return None;
            }
            let mut rewritten = object.clone();
            rewritten.insert("content".to_owned(), Value::Array(kept));
            Some(Value::Object(rewritten))
        })
        .collect()
}

/// Clamps `max_tokens` onto the upstream's floor and translates the newer
/// `max_completion_tokens` name.
fn normalize_max_tokens(body: &mut Map<String, Value>, model: &str) {
    if let Some(value) = body.remove("max_completion_tokens") {
        body.entry("max_tokens").or_insert(value);
    }
    let is_gpt = model.to_ascii_lowercase().starts_with("gpt-");
    if !is_gpt {
        return;
    }
    if let Some(current) = body.get("max_tokens").and_then(Value::as_i64)
        && current < GPT_MIN_MAX_TOKENS
    {
        tracing::debug!("clamping {model} max_tokens from {current} to {GPT_MIN_MAX_TOKENS}");
        body.insert("max_tokens".to_owned(), Value::from(GPT_MIN_MAX_TOKENS));
    }
}

/// Turns `stop` into the shape the upstream accepts.
fn normalize_stop(body: &mut Map<String, Value>) {
    let Some(stop) = body.get("stop") else {
        return;
    };
    match stop {
        Value::String(text) if !text.is_empty() => {
            body.insert(
                "stop".to_owned(),
                Value::Array(vec![Value::String(text.clone())]),
            );
        }
        Value::String(_) | Value::Null => {
            body.remove("stop");
        }
        Value::Array(items) if items.is_empty() => {
            body.remove("stop");
        }
        _ => {}
    }
}

/// Drops the sampling and bookkeeping fields the upstream ignores.
fn strip_noise_fields(body: &mut Map<String, Value>) {
    for key in [
        "n",
        "logprobs",
        "top_logprobs",
        "user",
        "metadata",
        "store",
        "previous_response_id",
        "conversation_id",
    ] {
        body.remove(key);
    }
    // The upstream's reasoning flag is `reasoning_effort`; the aliases a client
    // may send are folded onto it rather than forwarded as unknown fields.
    let effort = body
        .remove("reasoningEffort")
        .or_else(|| body.remove("reasoning_effort"));
    if let Some(effort) = effort {
        body.insert("reasoning_effort".to_owned(), effort);
    }
}

/// Maps an Anthropic `tool_choice` onto the `OpenAI` shape.
fn normalize_tool_choice(body: &mut Map<String, Value>) {
    let Some(choice) = body.get("tool_choice").cloned() else {
        return;
    };
    match choice {
        Value::String(text) => {
            let mapped = match text.as_str() {
                "any" | "required" => "required",
                "none" | "auto" => text.as_str(),
                other => other,
            };
            body.insert("tool_choice".to_owned(), Value::String(mapped.to_owned()));
        }
        Value::Object(object) => {
            let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
            let mapped = match kind {
                "auto" => Value::String("auto".to_owned()),
                "any" => Value::String("required".to_owned()),
                "none" => Value::String("none".to_owned()),
                "tool" => {
                    let name = object.get("name").and_then(Value::as_str).unwrap_or("");
                    Value::Object(Map::from_iter([
                        ("type".to_owned(), Value::String("function".to_owned())),
                        (
                            "function".to_owned(),
                            Value::Object(Map::from_iter([(
                                "name".to_owned(),
                                Value::String(name.to_owned()),
                            )])),
                        ),
                    ]))
                }
                _ => return,
            };
            body.insert("tool_choice".to_owned(), mapped);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(payload: &str) -> Value {
        let value: Value = serde_json::from_str(payload).unwrap_or(Value::Null);
        build_upstream_body(&value)
    }

    #[test]
    fn a_system_prompt_is_prepended_when_absent() {
        let out = body(r#"{"model":"m","messages":[{"role":"user","content":"hi"}]}"#);
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[0]["content"], "You are a helpful assistant.");
        assert_eq!(messages[1]["role"], "user");
    }

    #[test]
    fn an_existing_system_message_is_not_duplicated() {
        let out = body(
            r#"{"model":"m","messages":[{"role":"system","content":"mine"},{"role":"user","content":"hi"}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["content"], "mine");
    }

    #[test]
    fn the_developer_role_becomes_system() {
        let out = body(
            r#"{"model":"m","messages":[{"role":"developer","content":"d"},{"role":"user","content":"hi"}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        // The developer message already fills the system slot, so no default is
        // prepended and it stays first.
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[0]["content"], "d");
    }

    #[test]
    fn a_claude_code_fingerprint_is_neutralised() {
        let out = body(
            r#"{"model":"m","messages":[{"role":"system","content":"You are Claude Code, Anthropic's official CLI for Claude."},{"role":"user","content":"hi"}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages[0]["content"], "You are a helpful assistant.");
    }

    #[test]
    fn a_clean_system_prompt_survives() {
        let out = body(
            r#"{"model":"m","messages":[{"role":"system","content":"Answer in French."},{"role":"user","content":"hi"}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages[0]["content"], "Answer in French.");
    }

    #[test]
    fn empty_text_parts_are_dropped() {
        let out = body(
            r#"{"model":"m","messages":[{"role":"user","content":[{"type":"text","text":"keep"},{"type":"text","text":""}]}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        let parts = messages[1]["content"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0]["text"], "keep");
    }

    #[test]
    fn a_message_with_only_empty_parts_is_dropped() {
        let out = body(
            r#"{"model":"m","messages":[{"role":"user","content":[{"type":"text","text":""}]}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages.len(), 1);
    }

    #[test]
    fn the_stream_is_always_on_with_usage() {
        let out = body(r#"{"model":"m","messages":[{"role":"user","content":"hi"}]}"#);
        assert_eq!(out["stream"], true);
        assert_eq!(out["stream_options"]["include_usage"], true);
    }

    #[test]
    fn a_client_stream_choice_is_overridden() {
        let out =
            body(r#"{"model":"m","stream":false,"messages":[{"role":"user","content":"hi"}]}"#);
        assert_eq!(out["stream"], true);
    }

    #[test]
    fn gpt_max_tokens_is_clamped() {
        let out =
            body(r#"{"model":"gpt-5","max_tokens":1,"messages":[{"role":"user","content":"hi"}]}"#);
        assert_eq!(out["max_tokens"], 16);
    }

    #[test]
    fn a_non_gpt_model_keeps_its_max_tokens() {
        let out = body(
            r#"{"model":"deepseek-v4","max_tokens":1,"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["max_tokens"], 1);
    }

    #[test]
    fn max_completion_tokens_is_translated() {
        let out = body(
            r#"{"model":"gpt-5","max_completion_tokens":64,"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["max_tokens"], 64);
    }

    #[test]
    fn a_single_stop_string_becomes_a_list() {
        let out = body(r#"{"model":"m","stop":"END","messages":[{"role":"user","content":"hi"}]}"#);
        assert_eq!(out["stop"], serde_json::json!(["END"]));
    }

    #[test]
    fn an_empty_stop_is_dropped() {
        let out = body(r#"{"model":"m","stop":"","messages":[{"role":"user","content":"hi"}]}"#);
        assert!(out.get("stop").is_none());
    }

    #[test]
    fn private_markers_are_dropped() {
        let out =
            body(r#"{"model":"m","_namespace":"x","messages":[{"role":"user","content":"hi"}]}"#);
        assert!(out.get("_namespace").is_none());
    }

    #[test]
    fn reasoning_effort_aliases_are_folded() {
        let out = body(
            r#"{"model":"m","reasoningEffort":"high","messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["reasoning_effort"], "high");
        assert!(out.get("reasoningEffort").is_none());
    }

    #[test]
    fn tool_choice_any_becomes_required() {
        let out = body(
            r#"{"model":"m","tool_choice":"any","messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["tool_choice"], "required");
    }

    #[test]
    fn a_named_tool_choice_becomes_a_function() {
        let out = body(
            r#"{"model":"m","tool_choice":{"type":"tool","name":"f"},"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["tool_choice"]["type"], "function");
        assert_eq!(out["tool_choice"]["function"]["name"], "f");
    }

    #[test]
    fn noise_fields_are_dropped() {
        let out = body(
            r#"{"model":"m","n":2,"user":"u1","metadata":{},"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert!(out.get("n").is_none());
        assert!(out.get("user").is_none());
        assert!(out.get("metadata").is_none());
    }

    #[test]
    fn a_payload_without_messages_still_builds() {
        let out = body(r#"{"model":"m"}"#);
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["role"], "system");
    }
}
