//! Building the outbound chat request body.
//!
//! The upstream is stricter than the `OpenAI` contract a client speaks: it knows
//! four roles, it rejects empty text parts, it requires tool declarations and
//! tool history in a specific shape, and it answers `11-128` when a request
//! carries the fingerprint of an unapproved channel. This module is the single
//! place those translations happen, so the rest of the gateway can treat the
//! upstream as "`OpenAI`, mostly".

use serde_json::{Map, Value};

use super::sanitize::{sanitize_messages, sanitize_tools};

/// The reasoning levels a model family accepts.
///
/// Taken from the upstream catalogue's own `reasoning` block; a level the model
/// does not list is rejected upstream with `11150`, so a client with a fixed
/// picker is mapped to the model's default instead of being sent a level that
/// cannot run.
///
/// The table mirrors the bundled China snapshot (`crate::catalog::bundled`) as
/// refreshed on 2027-01-02. A consistency test iterates that snapshot and fails
/// when the two disagree, so a future refresh cannot silently leave dispatch
/// behind.
#[derive(Debug, Clone, Copy)]
struct ReasoningSpec {
    /// The levels the model accepts, when it is selectable.
    supported: &'static [&'static str],
    /// The level used when the client's choice is unsupported.
    default: Option<&'static str>,
    /// A fixed level for a model that always reasons at one level.
    fixed: Option<&'static str>,
    /// Whether the model allows turning thinking off at all.
    can_disable: Option<bool>,
}

impl ReasoningSpec {
    /// The fallback level for an unsupported request.
    fn fallback(&self) -> Option<&'static str> {
        self.default
            .or_else(|| self.supported.first().copied())
            .or(self.fixed)
    }
}

const HY4: ReasoningSpec = ReasoningSpec {
    supported: &["high"],
    default: Some("high"),
    fixed: None,
    can_disable: Some(false),
};
const HY3: ReasoningSpec = ReasoningSpec {
    supported: &["low", "high"],
    default: Some("high"),
    fixed: None,
    can_disable: Some(false),
};
const DEEPSEEK_FLASH: ReasoningSpec = ReasoningSpec {
    supported: &["low", "high", "max"],
    default: Some("high"),
    fixed: None,
    can_disable: Some(true),
};
const DEEPSEEK_PRO: ReasoningSpec = ReasoningSpec {
    supported: &["high", "xhigh"],
    default: Some("high"),
    fixed: None,
    can_disable: Some(true),
};
const GLM_53: ReasoningSpec = ReasoningSpec {
    supported: &["low", "high", "max"],
    default: Some("high"),
    fixed: None,
    can_disable: Some(false),
};
const GLM_54: ReasoningSpec = ReasoningSpec {
    supported: &["low", "high", "max"],
    default: Some("high"),
    fixed: None,
    can_disable: Some(true),
};
const KIMI_K3_2_FLASH: ReasoningSpec = ReasoningSpec {
    supported: &["low", "medium", "high", "xhigh", "max"],
    default: Some("high"),
    fixed: None,
    can_disable: Some(false),
};
const KIMI_K3_1_PRO: ReasoningSpec = ReasoningSpec {
    supported: &["low", "high", "max"],
    default: Some("high"),
    fixed: None,
    can_disable: Some(false),
};
const KIMI_K3_2: ReasoningSpec = ReasoningSpec {
    supported: &["low", "high", "max"],
    default: Some("high"),
    fixed: None,
    can_disable: Some(true),
};
const MINIMAX: ReasoningSpec = ReasoningSpec {
    supported: &["low", "medium", "high", "xhigh", "max"],
    default: Some("high"),
    fixed: None,
    can_disable: Some(false),
};
const MINIMAX_M31_FLASH: ReasoningSpec = ReasoningSpec {
    supported: &["low", "medium", "high", "xhigh", "max"],
    default: Some("max"),
    fixed: None,
    can_disable: Some(false),
};
const QWEN4_MAX: ReasoningSpec = ReasoningSpec {
    supported: &["low", "high", "xhigh"],
    default: Some("high"),
    fixed: None,
    can_disable: Some(false),
};
const STEP_5: ReasoningSpec = ReasoningSpec {
    supported: &["low", "medium", "high", "xhigh", "max"],
    default: Some("high"),
    fixed: None,
    can_disable: Some(false),
};
const KIMI_K28: ReasoningSpec = ReasoningSpec {
    supported: &["low", "high", "max"],
    default: Some("high"),
    fixed: None,
    can_disable: Some(true),
};
// Historical contracts kept for clients that still name retired ids: the
// advertised list is a display filter, so an old id can still be called.
const GLM_52: ReasoningSpec = ReasoningSpec {
    supported: &["high", "xhigh"],
    default: Some("high"),
    fixed: None,
    can_disable: Some(true),
};
const KIMI_K3: ReasoningSpec = ReasoningSpec {
    supported: &["low", "high", "xhigh"],
    default: Some("high"),
    fixed: None,
    can_disable: Some(true),
};
const FIXED_MEDIUM: ReasoningSpec = ReasoningSpec {
    supported: &[],
    default: None,
    fixed: Some("medium"),
    can_disable: None,
};
const FIXED_HIGH: ReasoningSpec = ReasoningSpec {
    supported: &[],
    default: None,
    fixed: Some("high"),
    can_disable: None,
};

/// The known reasoning contract of one model, when the catalogue knows it.
///
/// The first block is the 2027-01-02 bundled catalogue (25 ids); the second
/// keeps the historical ids clients may still call. Current ids must match the
/// snapshot metadata exactly — see `the_reasoning_map_matches_the_bundled_catalogue`.
fn reasoning_spec(model: &str) -> Option<&'static ReasoningSpec> {
    let name = model.trim().to_ascii_lowercase();
    let spec = match name.as_str() {
        // Current bundled catalogue (2027-01-02). Historical ids that share a
        // contract are merged into the same arm so the table has one owner per
        // behaviour rather than duplicate arms.
        "fast-model"
        | "balanced-model"
        | "deep-model"
        | "glm-5.1"
        | "glm-5.0-turbo"
        | "glm-5v-turbo"
        | "glm-4.6v"
        | "kimi-k2.7"
        | "kimi-k2.6"
        | "kimi-k2.5"
        | "kimi-k2-thinking"
        | "hunyuan-2.0-instruct" => &FIXED_MEDIUM,
        "mimo-v2.6-pro" => &FIXED_HIGH,
        "hy4std" | "hy4.1-flash" | "hy4.1-flash-paid" | "hy4free" | "hy4-preview"
        | "hy4-preview-f" | "hy4-preview-x" => &HY4,
        "deepseek-v4.1-flash" | "deepseek-v4.1-flash-paid" => &DEEPSEEK_FLASH,
        "deepseek-v4-pro" | "deepseek-v4-flash" => &DEEPSEEK_PRO,
        "glm-5.3" | "glm-5.3-flash" | "glm-5.3-flash-paid" | "glm-5.3-flashx" => &GLM_53,
        "glm-5.4" => &GLM_54,
        "kimi-k3.2-flash" => &KIMI_K3_2_FLASH,
        "kimi-k3.1-pro" | "kimi-k3.1-pro-highspeed" => &KIMI_K3_1_PRO,
        "kimi-k3-2" => &KIMI_K3_2,
        "kimi-k2.8-preview" => &KIMI_K28,
        "minimax-m3.1-flash" => &MINIMAX_M31_FLASH,
        "minimax-m4" | "minimax-m4-highspeed" => &MINIMAX,
        "qwen4-max" => &QWEN4_MAX,
        "step-5" => &STEP_5,
        // Historical ids, not in the 2027-01-02 catalogue.
        "hy3" | "hy3-x" => &HY3,
        "glm-5.2" => &GLM_52,
        "kimi-k3-1" => &KIMI_K3,
        // Any other minimax id still accepts the five published levels; the
        // old fixed-medium wildcard would silently downgrade valid choices.
        _ if name.starts_with("minimax-") => &MINIMAX,
        _ => return None,
    };
    Some(spec)
}

/// Maps an unsupported reasoning level onto the model's default.
///
/// Only the value changes; the key keeps the spelling the client used. A
/// request that turns thinking off is left alone when the model allows it.
fn map_reasoning_effort(body: &mut Map<String, Value>, model: &str) {
    let Some(spec) = reasoning_spec(model) else {
        return;
    };
    let Some(key) = ["reasoning_effort", "reasoningEffort"]
        .into_iter()
        .find(|key| body.contains_key(*key))
    else {
        return;
    };
    let Some(requested) = body.get(key).and_then(Value::as_str) else {
        return;
    };
    let requested = requested.trim();
    if requested.is_empty() {
        return;
    }
    let unsupported = if is_thinking_off(requested) {
        spec.can_disable == Some(false)
    } else if !spec.supported.is_empty() {
        !spec
            .supported
            .iter()
            .any(|level| level.eq_ignore_ascii_case(requested))
    } else if let Some(fixed) = spec.fixed {
        !fixed.eq_ignore_ascii_case(requested)
    } else {
        false
    };
    if !unsupported {
        return;
    }
    if let Some(fallback) = spec.fallback() {
        body.insert(key.to_owned(), Value::String(fallback.to_owned()));
    }
}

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
    map_reasoning_effort(&mut body, &model);
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let thinking_enabled = deepseek_thinking_enabled(&body, &model);
    let mut prepared = normalize_messages(&messages);
    prepared = sanitize_messages(prepared);
    prepared = backfill_reasoning_content(prepared, &model, thinking_enabled);
    prepared = merge_adjacent_tool_calls(prepared);
    prepared = repack_tool_result_blocks(prepared);
    prepared = cleanup_orphan_tool_calls(prepared);
    prepared = guard_empty_text_parts(prepared);
    prepared = mirror_upstream_reasoning(prepared, &model);
    // The upstream requires the first message to be a system message with
    // content. Cleaning and repair can remove a header-only system turn, and a
    // client can send an empty one; both would otherwise leave an empty turn
    // the upstream rejects on every replay. This runs after the cleaning steps
    // for the same reason it did before: prepending earlier would leave a
    // request with a cleaned-out system message still in front.
    prepared = ensure_system_prompt(prepared);

    body.insert("messages".to_owned(), Value::Array(prepared));
    body.insert("model".to_owned(), Value::String(model.clone()));

    normalize_max_tokens(&mut body, &model);
    normalize_stop(&mut body);
    normalize_tool_choice(&mut body);
    normalize_tools(&mut body, &model);
    apply_deepseek_thinking(&mut body, &model);
    ensure_explicit_effort(&mut body, &model);
    strip_noise_fields(&mut body);

    body.insert("stream".to_owned(), Value::Bool(true));
    let options = body
        .entry("stream_options")
        .or_insert_with(|| Value::Object(Map::new()));
    if !options.is_object() {
        *options = Value::Object(Map::new());
    }
    if let Some(options) = options.as_object_mut() {
        options.insert("include_usage".to_owned(), Value::Bool(true));
    }
    Value::Object(body)
}

/// The system prompt prepended when the client sent none.
const DEFAULT_SYSTEM_PROMPT: &str = "You are a helpful assistant.";

/// Builds the default system message.
fn system_message() -> Map<String, Value> {
    Map::from_iter([
        ("role".to_owned(), Value::String("system".to_owned())),
        (
            "content".to_owned(),
            Value::String(DEFAULT_SYSTEM_PROMPT.to_owned()),
        ),
    ])
}

/// Ensures the first message is a non-empty system prompt.
///
/// Missing system turns get the default prompt, and an existing first system
/// turn whose content was emptied by cleaning or sent empty by the client is
/// repaired in place. The prompt is the only thing the upstream needs; an empty
/// or missing string would make every later turn of the conversation fail.
fn ensure_system_prompt(mut messages: Vec<Value>) -> Vec<Value> {
    let Some(first) = messages.first_mut().and_then(Value::as_object_mut) else {
        messages.insert(0, Value::Object(system_message()));
        return messages;
    };
    if first.get("role").and_then(Value::as_str) != Some("system") {
        messages.insert(0, Value::Object(system_message()));
        return messages;
    }
    let empty = match first.get("content") {
        Some(Value::String(text)) => text.trim().is_empty(),
        Some(Value::Array(parts)) => parts.is_empty(),
        _ => true,
    };
    if empty {
        first.insert(
            "content".to_owned(),
            Value::String(DEFAULT_SYSTEM_PROMPT.to_owned()),
        );
    }
    messages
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

/// Whether an effective request is thinking on a `DeepSeek` model.
///
/// Upstream requires every assistant turn to carry a reasoning trace while
/// thinking is on (`11155` when it is missing). The flag is true for an enabled
/// `thinking` object, or for an effort level the client asked for. With neither
/// the gateway does not turn reasoning on by itself: that would spend the
/// caller's output budget on a mode it did not request.
fn deepseek_thinking_enabled(body: &Map<String, Value>, model: &str) -> bool {
    if !is_deepseek(model) {
        return false;
    }
    let thinking = body
        .get("thinking")
        .and_then(Value::as_object)
        .and_then(|object| object.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if thinking.eq_ignore_ascii_case("disabled") {
        return false;
    }
    if thinking.eq_ignore_ascii_case("enabled") {
        return true;
    }
    effective_effort(body).is_some_and(|effort| !is_thinking_off(effort))
}

/// Whether a model name is a `DeepSeek` one.
fn is_deepseek(model: &str) -> bool {
    model.trim().to_ascii_lowercase().starts_with("deepseek")
}

/// The effort level the client asked for, under either spelling.
fn effective_effort(body: &Map<String, Value>) -> Option<&str> {
    body.get("reasoning_effort")
        .or_else(|| body.get("reasoningEffort"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|effort| !effort.is_empty())
}

/// Whether an effort value means "no reasoning".
fn is_thinking_off(effort: &str) -> bool {
    matches!(
        effort.to_ascii_lowercase().as_str(),
        "off" | "none" | "disabled" | "disable"
    )
}

/// Fills the reasoning trace `DeepSeek` requires on every assistant turn.
///
/// A trace present anywhere in the history proves the conversation is a
/// thinking one, even when the current request left `thinking` out. In that
/// case every assistant turn gets a `reasoning_content` string and a non-empty
/// `reasoning` mirror; an empty trace is not accepted by the upstream's length
/// check. A non-string value counts as missing.
fn backfill_reasoning_content(
    messages: Vec<Value>,
    model: &str,
    thinking_enabled: bool,
) -> Vec<Value> {
    if !is_deepseek(model) {
        return messages;
    }
    let has_trace = messages.iter().any(|message| {
        message
            .get("reasoning")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty())
            || message.get("reasoning_content").is_some()
    });
    if !thinking_enabled && !has_trace {
        return messages;
    }
    messages
        .into_iter()
        .map(|message| {
            let Some(object) = message.as_object() else {
                return message;
            };
            if object.get("role").and_then(Value::as_str) != Some("assistant") {
                return message;
            }
            let mut rewritten = object.clone();
            let trace = object
                .get("reasoning_content")
                .and_then(Value::as_str)
                .or_else(|| object.get("reasoning").and_then(Value::as_str))
                .unwrap_or("")
                .to_owned();
            rewritten.insert("reasoning_content".to_owned(), Value::String(trace.clone()));
            let mirror = object
                .get("reasoning")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty());
            if mirror.is_none() {
                let value = if trace.is_empty() {
                    " ".to_owned()
                } else {
                    trace
                };
                rewritten.insert("reasoning".to_owned(), Value::String(value));
            }
            Value::Object(rewritten)
        })
        .collect()
}

/// Mirrors the reasoning trace onto the field models other than `DeepSeek` read.
///
/// `Kimi`, `GLM`, `MiniMax`, `MiMo`, `Step` and `Space Bunny` take a history trace in
/// `reasoning` rather than `reasoning_content`. The trace is copied only when
/// it is non-empty and no non-empty `reasoning` is already present; an empty
/// placeholder is not written.
fn mirror_upstream_reasoning(messages: Vec<Value>, model: &str) -> Vec<Value> {
    if !uses_reasoning_mirror(model) {
        return messages;
    }
    messages
        .into_iter()
        .map(|message| {
            let Some(object) = message.as_object() else {
                return message;
            };
            if object.get("role").and_then(Value::as_str) != Some("assistant") {
                return message;
            }
            let trace = object
                .get("reasoning_content")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty());
            let existing = object
                .get("reasoning")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty());
            let (Some(trace), None) = (trace, existing) else {
                return message;
            };
            let mut rewritten = object.clone();
            rewritten.insert("reasoning".to_owned(), Value::String(trace.to_owned()));
            Value::Object(rewritten)
        })
        .collect()
}

/// Whether a model family reads a history trace from `reasoning`.
fn uses_reasoning_mirror(model: &str) -> bool {
    let name = model.trim().to_ascii_lowercase();
    ["kimi", "glm", "minimax", "mimo", "step", "space-bunny"]
        .iter()
        .any(|prefix| name == *prefix || name.starts_with(&format!("{prefix}-")))
}

/// Whether a message's content counts as empty.
fn is_empty_content(content: Option<&Value>) -> bool {
    match content {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        _ => false,
    }
}

/// Merges back-to-back assistant tool-call messages into one.
///
/// Some OpenAI-compatible agent clients replay a parallel batch as adjacent
/// assistant messages, each carrying one call. The upstream rejects that shape
/// with `11148` and the conversation then fails on every later turn because the
/// same history is replayed. The merge is strict: only adjacent assistant
/// messages, only a trailing message with empty content (or a trailing plain
/// text that belongs to a preceding content-less call message), never a message
/// with real content of its own.
fn merge_adjacent_tool_calls(messages: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(messages.len());
    for message in messages {
        let Some(object) = message.as_object() else {
            out.push(message);
            continue;
        };
        if object.get("role").and_then(Value::as_str) == Some("assistant")
            && let Some(previous) = out.last_mut().and_then(Value::as_object_mut)
            && previous.get("role").and_then(Value::as_str) == Some("assistant")
            && (merge_declaration(previous, object) || merge_trailing_text(previous, object))
        {
            continue;
        }
        out.push(message);
    }
    out
}

/// Form one: fold a content-less trailing call batch into the previous one.
fn merge_declaration(previous: &mut Map<String, Value>, incoming: &Map<String, Value>) -> bool {
    let incoming_calls = incoming
        .get("tool_calls")
        .and_then(Value::as_array)
        .filter(|calls| !calls.is_empty());
    let Some(incoming_calls) = incoming_calls else {
        return false;
    };
    if !is_empty_content(incoming.get("content")) {
        return false;
    }
    let previous_calls = previous
        .get("tool_calls")
        .and_then(Value::as_array)
        .filter(|calls| !calls.is_empty());
    if previous_calls.is_none() {
        return false;
    }
    let mut merged = previous_calls.cloned().unwrap_or_default();
    merged.extend(incoming_calls.iter().cloned());
    previous.insert("tool_calls".to_owned(), Value::Array(merged));
    merge_reasoning(previous, incoming);
    true
}

/// Form two: fold a plain trailing assistant text into a preceding call turn
/// that has no content of its own.
fn merge_trailing_text(previous: &mut Map<String, Value>, incoming: &Map<String, Value>) -> bool {
    if incoming.contains_key("tool_calls") {
        return false;
    }
    let Some(content) = incoming
        .get("content")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    else {
        return false;
    };
    let previous_calls = previous
        .get("tool_calls")
        .and_then(Value::as_array)
        .filter(|calls| !calls.is_empty());
    if previous_calls.is_none() || !is_empty_content(previous.get("content")) {
        return false;
    }
    previous.insert("content".to_owned(), Value::String(content.to_owned()));
    merge_reasoning(previous, incoming);
    true
}

/// Joins a trailing message's reasoning trace onto the message it folds into.
fn merge_reasoning(previous: &mut Map<String, Value>, incoming: &Map<String, Value>) {
    for key in ["reasoning_content", "reasoning"] {
        let Some(added) = incoming
            .get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        else {
            continue;
        };
        let existing = previous
            .get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        let joined = existing.map_or_else(
            || added.to_owned(),
            |existing| format!("{existing}\n{added}"),
        );
        previous.insert(key.to_owned(), Value::String(joined));
    }
}

/// Keeps a tool-call batch and its results adjacent.
///
/// The upstream requires each `role: "tool"` result to follow the assistant
/// message that requested it with nothing in between. Clients sometimes inject
/// an instruction message between two results of a parallel batch; moving that
/// intruder behind the results restores the shape without dropping anything.
fn repack_tool_result_blocks(messages: Vec<Value>) -> Vec<Value> {
    if messages.len() < 3 {
        return messages;
    }
    let mut out: Vec<Value> = Vec::with_capacity(messages.len());
    let mut index = 0;
    while index < messages.len() {
        let Some(object) = messages[index].as_object() else {
            out.push(messages[index].clone());
            index += 1;
            continue;
        };
        let calls = object
            .get("tool_calls")
            .and_then(Value::as_array)
            .filter(|calls| !calls.is_empty());
        if object.get("role").and_then(Value::as_str) != Some("assistant") || calls.is_none() {
            out.push(messages[index].clone());
            index += 1;
            continue;
        }
        let wanted: Vec<&str> = calls
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter_map(|call| call.get("id").and_then(Value::as_str))
            .filter(|id| !id.is_empty())
            .collect();
        out.push(messages[index].clone());
        index += 1;
        let mut results: Vec<Value> = Vec::new();
        let mut intruders: Vec<Value> = Vec::new();
        while index < messages.len() {
            let Some(candidate) = messages[index].as_object() else {
                break;
            };
            let role = candidate.get("role").and_then(Value::as_str).unwrap_or("");
            if role == "tool" {
                let id = candidate
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if wanted.contains(&id) {
                    results.push(messages[index].clone());
                    index += 1;
                    continue;
                }
                break;
            }
            if role == "assistant" {
                break;
            }
            intruders.push(messages[index].clone());
            index += 1;
        }
        if results.is_empty() {
            out.extend(intruders);
        } else {
            out.extend(results);
            out.extend(intruders);
        }
    }
    out
}

/// Drops tool calls with no result and results with no call.
///
/// A failed tool call leaves a history where the assistant declared a call that
/// was never answered; the upstream rejects every later turn of that
/// conversation. Trimming both sides against the same set of ids keeps no
/// half-pairing alive.
fn cleanup_orphan_tool_calls(messages: Vec<Value>) -> Vec<Value> {
    let mut call_ids: Vec<String> = Vec::new();
    let mut result_ids: Vec<String> = Vec::new();
    for message in &messages {
        let Some(object) = message.as_object() else {
            continue;
        };
        match object.get("role").and_then(Value::as_str) {
            Some("tool") => {
                if let Some(id) = object.get("tool_call_id").and_then(Value::as_str)
                    && !id.is_empty()
                {
                    result_ids.push(id.to_owned());
                }
            }
            Some("assistant") => {
                for call in object
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let Some(id) = call.get("id").and_then(Value::as_str)
                        && !id.is_empty()
                    {
                        call_ids.push(id.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    let keep = |id: &str| {
        call_ids.iter().any(|candidate| candidate == id)
            && result_ids.iter().any(|candidate| candidate == id)
    };
    let mut out = Vec::with_capacity(messages.len());
    for message in messages {
        let Some(object) = message.as_object() else {
            out.push(message);
            continue;
        };
        match object.get("role").and_then(Value::as_str) {
            Some("tool") => {
                let id = object
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if keep(id) {
                    out.push(message);
                }
            }
            Some("assistant") => {
                let Some(calls) = object.get("tool_calls").and_then(Value::as_array) else {
                    out.push(message);
                    continue;
                };
                let kept: Vec<Value> = calls
                    .iter()
                    .filter(|call| call.get("id").and_then(Value::as_str).is_some_and(keep))
                    .cloned()
                    .collect();
                if kept.len() == calls.len() {
                    out.push(message);
                    continue;
                }
                let mut rewritten = object.clone();
                if kept.is_empty() {
                    rewritten.remove("tool_calls");
                } else {
                    rewritten.insert("tool_calls".to_owned(), Value::Array(kept));
                }
                out.push(Value::Object(rewritten));
            }
            _ => out.push(message),
        }
    }
    out
}

/// Gives every empty text part a placeholder.
///
/// The upstream validates each `type: "text"` part and answers `400 / 11151`
/// for an empty or missing text; because the history is replayed every turn,
/// one empty part retires the conversation. The upstream also sniffs a string
/// content that starts with `[` as a parts array, so a captured form dump can
/// contain an empty text part without the client ever sending one. Filling with
/// a single space is sufficient: only the length is checked, and the model
/// sees no content. Both shapes are idempotent.
fn guard_empty_text_parts(messages: Vec<Value>) -> Vec<Value> {
    messages
        .into_iter()
        .map(|message| {
            let Some(object) = message.as_object() else {
                return message;
            };
            let Some(content) = object.get("content") else {
                return message;
            };
            match content {
                Value::Array(parts) => {
                    let mut rewritten = parts.clone();
                    if fill_empty_text_parts(&mut rewritten) {
                        let mut message = object.clone();
                        message.insert("content".to_owned(), Value::Array(rewritten));
                        return Value::Object(message);
                    }
                    message
                }
                Value::String(text) => {
                    let Some(mut parts) = sniffed_parts(text) else {
                        return message;
                    };
                    if !fill_empty_text_parts(&mut parts) {
                        return message;
                    }
                    let mut message = object.clone();
                    message.insert(
                        "content".to_owned(),
                        Value::String(
                            serde_json::to_string(&parts).unwrap_or_else(|_| text.clone()),
                        ),
                    );
                    Value::Object(message)
                }
                _ => message,
            }
        })
        .collect()
}

/// Fills empty text parts in place; returns whether any part changed.
fn fill_empty_text_parts(parts: &mut [Value]) -> bool {
    let mut changed = false;
    for part in parts {
        let Some(object) = part.as_object_mut() else {
            continue;
        };
        if object.get("type").and_then(Value::as_str) != Some("text") {
            continue;
        }
        let empty = object
            .get("text")
            .is_none_or(|text| text.is_null() || text.as_str() == Some(""));
        if empty {
            object.insert("text".to_owned(), Value::String(" ".to_owned()));
            changed = true;
        }
    }
    changed
}

/// Parses a string content the upstream would read as a parts array.
fn sniffed_parts(text: &str) -> Option<Vec<Value>> {
    let trimmed = text.trim_start();
    if !trimmed.starts_with('[') {
        return None;
    }
    let parsed: Value = serde_json::from_str(trimmed).ok()?;
    let Value::Array(parts) = parsed else {
        return None;
    };
    if parts.is_empty() || !parts.iter().all(Value::is_object) {
        return None;
    }
    Some(parts)
}

/// Clamps `max_tokens` onto the upstream's floor and translates the newer
/// `max_completion_tokens` name.
fn normalize_max_tokens(body: &mut Map<String, Value>, model: &str) {
    let alias = body.remove("max_completion_tokens");
    if let Some(alias) = alias
        && !body.contains_key("max_tokens")
    {
        let parsed = parse_positive_int(&alias);
        if let Some(value) = parsed {
            body.insert("max_tokens".to_owned(), Value::from(value));
        }
    }
    // A null or numeric string in `max_tokens` is not an integer to the
    // upstream's Go field; drop the former and read the latter.
    match body.get("max_tokens").cloned() {
        Some(Value::Null) => {
            body.remove("max_tokens");
        }
        Some(Value::String(text)) => {
            if let Ok(value) = text.trim().parse::<i64>() {
                if value > 0 {
                    body.insert("max_tokens".to_owned(), Value::from(value));
                } else {
                    body.remove("max_tokens");
                }
            } else {
                body.remove("max_tokens");
            }
        }
        _ => {}
    }
    let is_gpt = model.to_ascii_lowercase().starts_with("gpt-");
    if !is_gpt {
        return;
    }
    if let Some(current) = body.get("max_tokens").and_then(Value::as_i64)
        && current < 16
    {
        tracing::debug!("clamping {model} max_tokens from {current} to 16");
        body.insert("max_tokens".to_owned(), Value::from(16));
    }
}

/// Reads a positive integer from a JSON number or numeric string.
fn parse_positive_int(value: &Value) -> Option<i64> {
    let parsed = value.as_i64().or_else(|| {
        value
            .as_str()
            .and_then(|text| text.trim().parse::<i64>().ok())
    })?;
    (parsed > 0).then_some(parsed)
}

/// Turns `stop` into the shape the upstream accepts.
fn normalize_stop(body: &mut Map<String, Value>) {
    let Some(stop) = body.get("stop") else {
        return;
    };
    let values: Vec<Value> = match stop {
        Value::String(text) if !text.is_empty() => vec![Value::String(text.clone())],
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(|text| Value::String(text.to_owned()))
            .collect(),
        _ => Vec::new(),
    };
    if values.is_empty() {
        body.remove("stop");
    } else {
        body.insert("stop".to_owned(), Value::Array(values));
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
        .remove("reasoning_effort")
        .or_else(|| body.remove("reasoningEffort"));
    if let Some(effort) = effort {
        body.insert("reasoning_effort".to_owned(), effort);
    }
}

/// Turns on `DeepSeek` thinking only when the client asked for a level.
///
/// An effort level alone does not switch the reasoning trace on for `DeepSeek`
/// models; `thinking.type=enabled` has to ride along. The gateway never turns it
/// on for a client that asked for no reasoning, and never overrides an explicit
/// opt-out.
fn apply_deepseek_thinking(body: &mut Map<String, Value>, model: &str) {
    if !is_deepseek(model) {
        return;
    }
    let thinking_type = body
        .get("thinking")
        .and_then(Value::as_object)
        .and_then(|object| object.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if thinking_type.eq_ignore_ascii_case("disabled") {
        return;
    }
    let effort = effective_effort(body).unwrap_or("");
    if effort.is_empty() {
        // `thinking: {"type":"enabled"}` alone does not switch the upstream's
        // reasoning trace on; it needs a level as well. The model's default is
        // used only when the client asked for thinking explicitly.
        if thinking_type.eq_ignore_ascii_case("enabled") {
            let fallback = reasoning_spec(model)
                .and_then(ReasoningSpec::fallback)
                .unwrap_or("high");
            body.insert(
                "reasoning_effort".to_owned(),
                Value::String(fallback.to_owned()),
            );
        }
        return;
    }
    if is_thinking_off(effort) {
        return;
    }
    body.entry("thinking")
        .or_insert_with(|| serde_json::json!({"type": "enabled"}));
}

/// Gives `glm-5.1` the explicit reasoning level it requires.
///
/// That model answers `11150` when the request carries no effort, or an
/// opt-out. The client's own level wins; only a missing/off level is replaced.
fn ensure_explicit_effort(body: &mut Map<String, Value>, model: &str) {
    if !model.trim().eq_ignore_ascii_case("glm-5.1") {
        return;
    }
    let thinking_disabled = body
        .get("thinking")
        .and_then(Value::as_object)
        .and_then(|object| object.get("type"))
        .and_then(Value::as_str)
        .is_some_and(|kind| kind.eq_ignore_ascii_case("disabled"));
    let current = effective_effort(body).unwrap_or("");
    if !thinking_disabled && !current.is_empty() && !is_thinking_off(current) {
        return;
    }
    if thinking_disabled {
        body.remove("thinking");
    }
    body.insert(
        "reasoning_effort".to_owned(),
        Value::String("medium".to_owned()),
    );
}

/// Maps a client `tool_choice` onto the string the upstream's Go field takes.
fn normalize_tool_choice(body: &mut Map<String, Value>) {
    let Some(choice) = body.get("tool_choice").cloned() else {
        return;
    };
    match choice {
        Value::String(text) => {
            let trimmed = text.trim();
            let lower = trimmed.to_ascii_lowercase();
            let mapped = match lower.as_str() {
                "any" | "required" => "required",
                "none" | "auto" => lower.as_str(),
                _ => trimmed,
            };
            body.insert("tool_choice".to_owned(), Value::String(mapped.to_owned()));
        }
        Value::Object(object) => {
            let kind = object
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let name = object
                .get("function")
                .and_then(Value::as_object)
                .and_then(|function| function.get("name"))
                .or_else(|| object.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty());
            let mapped = match kind.as_str() {
                "auto" => Some("auto"),
                "any" | "required" => Some("required"),
                "none" => Some("none"),
                // The upstream field is a string: an object form reaches its
                // decoder as `cannot unmarshal object into ... type string`.
                // A custom tool is downgraded to a function, so a forced custom
                // choice names the same function its `name` carries.
                "tool" | "function" | "custom" => Some(name.unwrap_or("required")),
                _ => None,
            };
            match mapped {
                Some(value) => {
                    body.insert("tool_choice".to_owned(), Value::String(value.to_owned()));
                }
                None => {
                    body.remove("tool_choice");
                }
            }
        }
        _ => {
            body.remove("tool_choice");
        }
    }
}

/// Normalises the tool declarations and cleans their descriptions.
///
/// The upstream's Go validator is strict about tool shape: a function needs a
/// `function` object with a `/^[A-Za-z0-9_-]{1,64}$/` name and a parameters
/// schema whose root is `type: "object"` with a `properties` map. Clients send
/// every variation of that, including flat declarations, legacy `functions`
/// lists, server tools, `parameters: {}` and malformed JSON Schema aliases.
fn normalize_tools(body: &mut Map<String, Value>, model: &str) {
    let legacy_functions = body.remove("functions");
    if !body.contains_key("tools")
        && let Some(Value::Array(items)) = legacy_functions
    {
        let wrapped: Vec<Value> = items
            .into_iter()
            .map(|function| {
                Value::Object(Map::from_iter([
                    ("type".to_owned(), Value::String("function".to_owned())),
                    ("function".to_owned(), function),
                ]))
            })
            .collect();
        body.insert("tools".to_owned(), Value::Array(wrapped));
    }
    let raw = body.remove("tools");
    let Some(Value::Array(raw)) = raw else {
        return;
    };
    let mut normalized: Vec<Value> = Vec::with_capacity(raw.len());
    for tool in raw {
        if let Some(wrapped) = normalize_one_tool(&tool) {
            normalized.push(wrapped);
        }
    }
    let mut seen: Vec<String> = Vec::new();
    normalized.retain(|tool| {
        let name = tool
            .get("function")
            .and_then(Value::as_object)
            .and_then(|function| function.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if !valid_tool_name(name) || seen.iter().any(|existing| existing == name) {
            return false;
        }
        seen.push(name.to_owned());
        true
    });
    if normalized.is_empty() {
        return;
    }
    let mut tools = Value::Array(normalized);
    let model_name = model.trim().to_ascii_lowercase();
    let model_name = model_name.strip_prefix("cn:").unwrap_or(&model_name);
    if model_name.starts_with("kimi") {
        inline_kimi_tool_schemas(&mut tools);
    }
    sanitize_tools(&mut tools);
    body.insert("tools".to_owned(), tools);
}

/// Wraps and normalises one declaration; `None` when it cannot be made valid.
fn normalize_one_tool(tool: &Value) -> Option<Value> {
    let object = tool.as_object()?;
    if object.contains_key("name") && !object.contains_key("function") {
        let function = Map::from_iter([
            (
                "name".to_owned(),
                Value::String(
                    object
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                ),
            ),
            (
                "description".to_owned(),
                Value::String(
                    object
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                ),
            ),
            (
                "parameters".to_owned(),
                object.get("parameters").cloned().unwrap_or(Value::Null),
            ),
        ]);
        let mut function = function;
        if let Some(strict) = object.get("strict") {
            function.insert("strict".to_owned(), strict.clone());
        }
        normalize_tool_parameters(&mut function);
        return Some(Value::Object(Map::from_iter([
            ("type".to_owned(), Value::String("function".to_owned())),
            ("function".to_owned(), Value::Object(function)),
        ])));
    }
    let mut item = object.clone();
    if item.get("type").and_then(Value::as_str) != Some("function") {
        item.insert("type".to_owned(), Value::String("function".to_owned()));
    }
    if let Some(Value::Object(function)) = item.get_mut("function") {
        normalize_tool_parameters(function);
    }
    Some(Value::Object(item))
}

/// Whether a function name passes the upstream's name rule.
fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// Ensures one function's parameters are a valid object schema.
fn normalize_tool_parameters(function: &mut Map<String, Value>) {
    let mut parameters = function
        .get("parameters")
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| serde_json::json!({"type": "object", "properties": {}}));
    if let Some(object) = parameters.as_object_mut() {
        object.insert("type".to_owned(), Value::String("object".to_owned()));
        if !object.get("properties").is_some_and(Value::is_object) {
            object.insert("properties".to_owned(), Value::Object(Map::new()));
        }
        normalize_schema(object, 0);
    }
    function.insert("parameters".to_owned(), parameters);
}

/// Recursively repairs one JSON Schema object.
fn normalize_schema(schema: &mut Map<String, Value>, depth: usize) {
    if depth > 64 {
        return;
    }
    for key in [
        "description",
        "title",
        "format",
        "pattern",
        "items",
        "default",
    ] {
        if schema.get(key).is_some_and(Value::is_null) {
            schema.remove(key);
        }
    }
    normalize_schema_type(schema);
    normalize_schema_required(schema);
    normalize_schema_items(schema, depth);
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        for value in properties.values_mut() {
            if let Some(object) = value.as_object_mut() {
                normalize_schema(object, depth + 1);
            }
        }
    }
    for key in ["$defs", "definitions"] {
        if let Some(definitions) = schema.get_mut(key).and_then(Value::as_object_mut) {
            for value in definitions.values_mut() {
                if let Some(object) = value.as_object_mut() {
                    normalize_schema(object, depth + 1);
                }
            }
        }
    }
    for key in ["anyOf", "oneOf", "allOf"] {
        if let Some(items) = schema.get_mut(key).and_then(Value::as_array_mut) {
            for value in items {
                if let Some(object) = value.as_object_mut() {
                    normalize_schema(object, depth + 1);
                }
            }
        }
    }
}

/// Normalises the `type` keyword of a schema object.
fn normalize_schema_type(schema: &mut Map<String, Value>) {
    let Some(kind) = schema.get("type").cloned() else {
        if schema.contains_key("properties") {
            schema.insert("type".to_owned(), Value::String("object".to_owned()));
        }
        ensure_object_properties(schema);
        return;
    };
    let mapped = match kind {
        Value::String(text) => map_schema_type(&text).map(Value::String),
        Value::Array(items) => Some(Value::Array(
            items
                .iter()
                .filter_map(Value::as_str)
                .map(|text| {
                    Value::String(map_schema_type(text).unwrap_or_else(|| text.to_lowercase()))
                })
                .collect(),
        )),
        _ => None,
    };
    if let Some(mapped) = mapped {
        schema.insert("type".to_owned(), mapped);
    } else {
        schema.remove("type");
    }
    if schema
        .get("type")
        .is_some_and(|kind| kind.as_str() == Some("object"))
        || schema.contains_key("properties")
    {
        if !schema.contains_key("type") {
            schema.insert("type".to_owned(), Value::String("object".to_owned()));
        }
        ensure_object_properties(schema);
    }
}

/// Maps one schema type spelling onto the JSON Schema keyword.
fn map_schema_type(raw: &str) -> Option<String> {
    let lower = raw.trim().to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "str" | "text" | "string" => "string",
        "int" | "integer" => "integer",
        "bool" | "boolean" => "boolean",
        "dict" | "object" => "object",
        "list" | "array" => "array",
        "float" | "number" => "number",
        "null" => "null",
        _ => return None,
    };
    Some(mapped.to_owned())
}

/// Object schemas always carry a `properties` map.
fn ensure_object_properties(schema: &mut Map<String, Value>) {
    if schema.get("type").and_then(Value::as_str) == Some("object")
        && !schema.get("properties").is_some_and(Value::is_object)
    {
        schema.insert("properties".to_owned(), Value::Object(Map::new()));
    }
}

/// Cleans the `required` keyword into a list of strings.
fn normalize_schema_required(schema: &mut Map<String, Value>) {
    let Some(required) = schema.get("required").cloned() else {
        return;
    };
    let cleaned: Vec<Value> = match required {
        Value::Array(items) => items
            .into_iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .filter(|item| !item.trim().is_empty())
            .map(Value::String)
            .collect(),
        Value::String(text) if !text.trim().is_empty() => {
            vec![Value::String(text.trim().to_owned())]
        }
        _ => Vec::new(),
    };
    if cleaned.is_empty() {
        schema.remove("required");
    } else {
        schema.insert("required".to_owned(), Value::Array(cleaned));
    }
}

/// Normalises the `items` keyword of an array schema.
fn normalize_schema_items(schema: &mut Map<String, Value>, depth: usize) {
    let Some(items) = schema.get("items").cloned() else {
        return;
    };
    match items {
        Value::Array(tuple) => {
            let first = tuple
                .iter()
                .find_map(Value::as_object)
                .cloned()
                .unwrap_or_else(|| {
                    Map::from_iter([("type".to_owned(), Value::String("string".to_owned()))])
                });
            let mut first = first;
            normalize_schema(&mut first, depth + 1);
            schema.insert("items".to_owned(), Value::Object(first));
        }
        Value::Object(mut object) => {
            normalize_schema(&mut object, depth + 1);
            schema.insert("items".to_owned(), Value::Object(object));
        }
        Value::Null => {
            schema.remove("items");
        }
        _ => {}
    }
}

/// Inlines local `$ref` references in Kimi tool schemas.
///
/// Kimi's validator does not follow local JSON Schema references. The
/// definitions are expanded in place before the request leaves; a cycle or an
/// oversized expansion is left alone rather than looping.
fn inline_kimi_tool_schemas(tools: &mut Value) {
    let Some(list) = tools.as_array_mut() else {
        return;
    };
    for tool in list {
        let Some(function) = tool.get_mut("function").and_then(Value::as_object_mut) else {
            continue;
        };
        let Some(parameters) = function
            .get("parameters")
            .and_then(Value::as_object)
            .cloned()
        else {
            continue;
        };
        let has_definitions =
            parameters.contains_key("$defs") || parameters.contains_key("definitions");
        if !has_definitions && !schema_contains_ref(&Value::Object(parameters.clone())) {
            continue;
        }
        let mut definitions = Map::new();
        for key in ["definitions", "$defs"] {
            if let Some(values) = parameters.get(key).and_then(Value::as_object) {
                definitions.extend(values.clone());
            }
        }
        let mut budget = 10_000usize;
        let Some(expanded) = inline_schema_node(
            &Value::Object(parameters),
            &definitions,
            &mut Vec::new(),
            0,
            &mut budget,
        ) else {
            continue;
        };
        let mut expanded = expanded.as_object().cloned().unwrap_or_else(|| {
            Map::from_iter([("type".to_owned(), Value::String("object".to_owned()))])
        });
        normalize_schema(&mut expanded, 0);
        function.insert("parameters".to_owned(), Value::Object(expanded));
    }
}

/// Whether a schema tree contains a `$ref`.
fn schema_contains_ref(node: &Value) -> bool {
    match node {
        Value::Object(object) => {
            if object.contains_key("$ref") {
                return true;
            }
            object
                .iter()
                .filter(|(key, _)| {
                    !matches!(
                        key.as_str(),
                        "default" | "examples" | "example" | "enum" | "const"
                    )
                })
                .any(|(_, value)| schema_contains_ref(value))
        }
        Value::Array(items) => items.iter().any(schema_contains_ref),
        _ => false,
    }
}

/// Expands one schema node; `None` when the expansion budget was exhausted.
fn inline_schema_node(
    node: &Value,
    definitions: &Map<String, Value>,
    seen: &mut Vec<String>,
    depth: usize,
    budget: &mut usize,
) -> Option<Value> {
    if depth > 64 || *budget == 0 {
        return None;
    }
    *budget -= 1;
    match node {
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(inline_schema_node(
                    item,
                    definitions,
                    seen,
                    depth + 1,
                    budget,
                )?);
            }
            Some(Value::Array(out))
        }
        Value::Object(object) => {
            if let Some(reference) = object.get("$ref").and_then(Value::as_str)
                && let Some(name) = reference
                    .strip_prefix("#/$defs/")
                    .or_else(|| reference.strip_prefix("#/definitions/"))
            {
                let name = name.replace("~1", "/").replace("~0", "~");
                let Some(definition) = definitions.get(&name) else {
                    return Some(serde_json::json!({"type": "object"}));
                };
                if seen.iter().any(|item| item == &name) {
                    return Some(Value::Object(Map::new()));
                }
                seen.push(name);
                let expanded = inline_schema_node(definition, definitions, seen, depth + 1, budget);
                seen.pop();
                let mut expanded = expanded?;
                let mut siblings = Map::new();
                for (key, value) in object {
                    if key == "$ref"
                        || (depth == 0
                            && matches!(key.as_str(), "$defs" | "definitions" | "$schema"))
                    {
                        continue;
                    }
                    siblings.insert(
                        key.clone(),
                        inline_schema_node(value, definitions, seen, depth + 1, budget)?,
                    );
                }
                if let (Some(target), false) = (expanded.as_object_mut(), siblings.is_empty()) {
                    target.extend(siblings);
                }
                return Some(expanded);
            }
            let mut out = Map::new();
            for (key, value) in object {
                if depth == 0 && matches!(key.as_str(), "$defs" | "definitions" | "$schema") {
                    continue;
                }
                if matches!(
                    key.as_str(),
                    "default" | "examples" | "example" | "enum" | "const"
                ) {
                    out.insert(key.clone(), value.clone());
                    continue;
                }
                out.insert(
                    key.clone(),
                    inline_schema_node(value, definitions, seen, depth + 1, budget)?,
                );
            }
            Some(Value::Object(out))
        }
        _ => Some(node.clone()),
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

    /// The header Claude Code injects as the first system text block, in the
    /// spelling the upstream's own regression test uses.
    const FULL_HEADER: &str =
        "x-anthropic-billing-header: cc_version=2.1.321.abc; cc_entrypoint=cli; cch=00000;";

    #[test]
    fn a_claude_code_fingerprint_is_neutralised() {
        let out = body(
            r#"{"model":"m","messages":[{"role":"system","content":"You are Claude Code, Anthropic's official CLI for Claude."},{"role":"user","content":"hi"}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages[0]["content"], "You are a helpful AI assistant.");
    }

    #[test]
    fn the_full_header_line_is_removed_and_the_prompt_survives() {
        // The upstream treats the header *key* as a reserved word, so the whole
        // line goes — including the `cch=` tail that does not start with `cc_`.
        let out = body(&format!(
            r#"{{"model":"m","messages":[{{"role":"system","content":"{FULL_HEADER}\nYou are a helpful AI assistant."}},{{"role":"user","content":"hi"}}]}}"#
        ));
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages[0]["content"], "You are a helpful AI assistant.");
    }

    #[test]
    fn the_header_is_removed_whatever_its_case() {
        let out = body(&format!(
            r#"{{"model":"m","messages":[{{"role":"system","content":"{}\nKeep this."}},{{"role":"user","content":"hi"}}]}}"#,
            FULL_HEADER.to_uppercase()
        ));
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages[0]["content"], "Keep this.");
    }

    #[test]
    fn a_header_in_the_middle_of_a_prompt_keeps_both_ends() {
        let out = body(
            r#"{"model":"m","messages":[{"role":"system","content":"Be concise.\nx-anthropic-billing-hdr: cch=1;\nThanks."},{"role":"user","content":"hi"}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages[0]["content"], "Be concise.\nThanks.");
    }

    #[test]
    fn a_bare_header_key_is_reduced_rather_than_deleted() {
        // A mention with no value is still the reserved word, so it is reduced
        // instead of taking the sentence it sits in with it.
        let out = body(
            r#"{"model":"m","messages":[{"role":"system","content":"`x-anthropic-billing-header`"},{"role":"user","content":"hi"}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages[0]["content"], "`anthropic-header`");
    }

    #[test]
    fn the_abbreviated_spelling_is_removed_and_a_system_turn_is_restored() {
        // v2.0.7 of the reference registered only the full key and the
        // abbreviated one leaked through to a 400 / 11128.
        let out = body(
            r#"{"model":"m","messages":[{"role":"system","content":"x-anthropic-billing-hdr: cch=00000;"},{"role":"user","content":"hi"}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages.len(), 2, "the header-only turn is replaced");
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[0]["content"], "You are a helpful assistant.");
        assert_eq!(messages[1]["role"], "user");
    }

    #[test]
    fn a_header_only_system_message_is_replaced_rather_than_sent_empty() {
        let out = body(&format!(
            r#"{{"model":"m","messages":[{{"role":"system","content":"{FULL_HEADER}"}},{{"role":"user","content":"hi"}}]}}"#
        ));
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        let roles: Vec<&str> = messages
            .iter()
            .filter_map(|message| message["role"].as_str())
            .collect();
        assert_eq!(
            roles,
            vec!["system", "user"],
            "the upstream still needs a system turn, but not an empty one"
        );
    }

    #[test]
    fn an_empty_system_turn_is_repaired_in_place() {
        let out = body(
            r#"{"model":"m","messages":[{"role":"system","content":""},{"role":"user","content":"hi"}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[0]["content"], "You are a helpful assistant.");
        assert_eq!(messages[1]["role"], "user");
    }

    #[test]
    fn a_whitespace_only_system_turn_is_repaired() {
        let out = body(
            r#"{"model":"m","messages":[{"role":"system","content":"   \n"},{"role":"user","content":"hi"}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages[0]["content"], "You are a helpful assistant.");
    }

    #[test]
    fn the_cc_parameters_are_removed_on_their_own() {
        let out = body(
            r#"{"model":"m","messages":[{"role":"system","content":"cc_version=2.1.321; Be concise."},{"role":"user","content":"hi"}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages[0]["content"], "Be concise.");
    }

    #[test]
    fn a_cc_inside_a_word_is_a_clients_own_text() {
        let out = body(
            r#"{"model":"m","messages":[{"role":"system","content":"vacc_cc_inate the docs"},{"role":"user","content":"hi"}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(
            messages[0]["content"], "vacc_cc_inate the docs",
            "only a parameter at a word boundary is the header's"
        );
    }

    #[test]
    fn the_header_is_removed_from_a_content_array_too() {
        // Claude Code sends the header as the first *block* of a system content
        // array, so a string-only cleaner would miss it entirely.
        let out = body(
            r#"{"model":"m","messages":[{"role":"system","content":[{"type":"text","text":"x-anthropic-billing-hdr: cch=1;"},{"type":"text","text":"You are a helpful AI assistant."}]},{"role":"user","content":"hi"}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        let parts = messages[0]["content"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        // The header text is gone; its now-empty part carries the placeholder
        // the upstream's non-empty check requires, and the client's own prompt
        // survives untouched.
        assert_eq!(parts.len(), 2, "{parts:?}");
        assert_eq!(parts[0]["text"], " ");
        assert_eq!(parts[1]["text"], "You are a helpful AI assistant.");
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
    fn empty_text_parts_are_filled() {
        let out = body(
            r#"{"model":"m","messages":[{"role":"user","content":[{"type":"text","text":"keep"},{"type":"text","text":""}]}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        let parts = messages[1]["content"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0]["text"], "keep");
        assert_eq!(parts[1]["text"], " ");
    }

    #[test]
    fn a_message_with_only_empty_parts_keeps_a_placeholder() {
        let out = body(
            r#"{"model":"m","messages":[{"role":"user","content":[{"type":"text","text":""}]}]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(
            messages.len(),
            2,
            "the user turn stays, after the system turn"
        );
        assert_eq!(messages[1]["content"][0]["text"], " ");
    }

    #[test]
    fn a_string_that_looks_like_parts_is_filled_too() {
        let dump = r#"[{"type":"text","text":""},{"type":"text","text":"Next"}]"#;
        let payload = serde_json::json!({
            "model": "m",
            "messages": [{"role": "user", "content": dump}],
        });
        let out = build_upstream_body(&payload);
        let content = out["messages"][1]["content"].as_str().unwrap_or_default();
        let parts: Value = serde_json::from_str(content).unwrap_or(Value::Null);
        assert_eq!(parts[0]["text"], " ");
        assert_eq!(parts[1]["text"], "Next");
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
    fn a_client_include_usage_choice_is_overridden() {
        let out = body(
            r#"{"model":"m","stream_options":{"include_usage":false,"other":1},"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["stream_options"]["include_usage"], true);
        assert_eq!(out["stream_options"]["other"], 1);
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
    fn a_custom_tool_choice_forces_its_downgraded_function() {
        let out = body(
            r#"{"model":"m","messages":[{"role":"user","content":"hi"}],"tools":[{"type":"custom","name":"echo"}],"tool_choice":{"type":"custom","name":"echo"}}"#,
        );
        assert_eq!(out["tool_choice"], "echo");
    }

    #[test]
    fn tool_choice_any_becomes_required() {
        let out = body(
            r#"{"model":"m","tool_choice":"any","messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["tool_choice"], "required");
    }

    #[test]
    fn a_named_tool_choice_becomes_its_name() {
        let out = body(
            r#"{"model":"m","tool_choice":{"type":"tool","name":"f"},"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["tool_choice"], "f");
    }

    #[test]
    fn an_openai_function_choice_becomes_its_name() {
        let out = body(
            r#"{"model":"m","tool_choice":{"type":"function","function":{"name":"f"}},"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["tool_choice"], "f");
    }

    #[test]
    fn a_choice_without_a_name_falls_back_to_required() {
        let out = body(
            r#"{"model":"m","tool_choice":{"type":"function"},"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["tool_choice"], "required");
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

    #[test]
    fn adjacent_tool_call_batches_are_merged() {
        let out = body(
            r#"{"model":"m","messages":[
                {"role":"user","content":"go"},
                {"role":"assistant","content":"","tool_calls":[{"id":"c0","type":"function","function":{"name":"f","arguments":"{}"}}]},
                {"role":"assistant","content":[],"tool_calls":[{"id":"c1","type":"function","function":{"name":"f","arguments":"{}"}}]},
                {"role":"tool","tool_call_id":"c0","content":"one"},
                {"role":"tool","tool_call_id":"c1","content":"two"}
            ]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages.len(), 5, "{messages:?}");
        let assistants = messages
            .iter()
            .filter(|message| message["role"] == "assistant")
            .count();
        assert_eq!(assistants, 1);
        assert_eq!(messages[2]["tool_calls"].as_array().map_or(0, Vec::len), 2);
    }

    #[test]
    fn a_tool_result_is_moved_behind_the_batch_it_answers() {
        let out = body(
            r#"{"model":"m","messages":[
                {"role":"user","content":"go"},
                {"role":"assistant","content":"","tool_calls":[
                    {"id":"c0","type":"function","function":{"name":"f","arguments":"{}"}},
                    {"id":"c1","type":"function","function":{"name":"f","arguments":"{}"}}
                ]},
                {"role":"tool","tool_call_id":"c0","content":"one"},
                {"role":"system","content":"an interleaved instruction"},
                {"role":"tool","tool_call_id":"c1","content":"two"}
            ]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        let roles: Vec<&str> = messages
            .iter()
            .map(|message| message["role"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(
            roles,
            vec!["system", "user", "assistant", "tool", "tool", "system"]
        );
    }

    #[test]
    fn orphan_tool_calls_and_results_are_dropped() {
        let out = body(
            r#"{"model":"m","messages":[
                {"role":"user","content":"go"},
                {"role":"assistant","content":"","tool_calls":[
                    {"id":"c0","type":"function","function":{"name":"f","arguments":"{}"}},
                    {"id":"c1","type":"function","function":{"name":"f","arguments":"{}"}}
                ]},
                {"role":"tool","tool_call_id":"c0","content":"one"},
                {"role":"tool","tool_call_id":"ghost","content":"orphan"}
            ]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages[2]["tool_calls"].as_array().map_or(0, Vec::len), 1);
        assert_eq!(messages[2]["tool_calls"][0]["id"], "c0");
        assert_eq!(messages.len(), 4, "the orphan result is gone: {messages:?}");
    }

    #[test]
    fn non_string_tool_arguments_become_strings() {
        let out = body(
            r#"{"model":"m","messages":[
                {"role":"user","content":"go"},
                {"role":"assistant","content":"","tool_calls":[
                    {"id":"c0","type":"function","function":{"name":"f","arguments":{"a":1}}}
                ]},
                {"role":"tool","tool_call_id":"c0","content":"one"}
            ]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(
            messages[2]["tool_calls"][0]["function"]["arguments"],
            "{\"a\":1}"
        );
    }

    #[test]
    fn flat_and_legacy_tools_are_normalised() {
        let out = body(
            r#"{"model":"m","functions":[{"name":"legacy","parameters":{}}],"messages":[{"role":"user","content":"hi"}]}"#,
        );
        let tools = out["tools"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["type"], "function");
        assert_eq!(tools[0]["function"]["name"], "legacy");
        assert_eq!(
            tools[0]["function"]["parameters"],
            serde_json::json!({"type":"object","properties":{}})
        );
    }

    #[test]
    fn flat_tools_from_the_responses_path_are_wrapped_and_normalised() {
        let out = body(
            r#"{"model":"m","tools":[{"type":"function","name":"f","description":"d","parameters":{"properties":{"q":{"type":"str"}}}}],"messages":[{"role":"user","content":"hi"}]}"#,
        );
        let tools = out["tools"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["type"], "function");
        assert_eq!(tools[0]["function"]["name"], "f");
        assert_eq!(tools[0]["function"]["parameters"]["type"], "object");
        assert_eq!(
            tools[0]["function"]["parameters"]["properties"]["q"]["type"],
            "string"
        );
    }

    #[test]
    fn unusable_tool_declarations_are_dropped_and_tools_removed_when_empty() {
        let out = body(
            r#"{"model":"m","tools":[
                {"type":"web_search"},
                {"type":"function","function":{"name":"bad name","parameters":{}}},
                {"type":"function","function":{"name":"ok","parameters":{}}},
                {"type":"function","function":{"name":"ok","parameters":{}}}
            ],"messages":[{"role":"user","content":"hi"}]}"#,
        );
        let tools = out["tools"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["function"]["name"], "ok");
        let empty = body(r#"{"model":"m","tools":[],"messages":[{"role":"user","content":"hi"}]}"#);
        assert!(empty.get("tools").is_none());
    }

    #[test]
    fn schema_aliases_and_required_are_normalised() {
        let out = body(
            r#"{"model":"m","tools":[{"type":"function","function":{"name":"f","parameters":{"type":"dict","properties":{"a":{"type":"int","description":null},"b":{"type":"list","items":[{"type":"text"}]}},"required":["a",null,"b"]}}}],"messages":[{"role":"user","content":"hi"}]}"#,
        );
        let parameters = &out["tools"][0]["function"]["parameters"];
        assert_eq!(parameters["type"], "object");
        assert_eq!(parameters["properties"]["a"]["type"], "integer");
        assert!(parameters["properties"]["a"].get("description").is_none());
        assert_eq!(parameters["properties"]["b"]["items"]["type"], "string");
        assert_eq!(parameters["required"], serde_json::json!(["a", "b"]));
    }

    #[test]
    fn kimi_tool_schema_refs_are_inlined() {
        let out = body(
            r##"{"model":"kimi-k3-2","tools":[{"type":"function","function":{"name":"f","parameters":{"type":"object","properties":{"q":{"$ref":"#/$defs/query"}},"$defs":{"query":{"type":"object","properties":{"text":{"type":"string"}}}}}}}],"messages":[{"role":"user","content":"hi"}]}"##,
        );
        let parameters = &out["tools"][0]["function"]["parameters"];
        assert_eq!(parameters["properties"]["q"]["type"], "object");
        assert_eq!(
            parameters["properties"]["q"]["properties"]["text"]["type"],
            "string"
        );
        assert!(parameters.get("$defs").is_none());
    }

    #[test]
    fn deepseek_assistant_history_gets_a_reasoning_trace() {
        let out = body(
            r#"{"model":"deepseek-v4.1-flash","reasoning_effort":"high","messages":[
                {"role":"user","content":"one"},
                {"role":"assistant","content":"answer"},
                {"role":"user","content":"two"}
            ]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages[2]["reasoning_content"], "");
        assert_eq!(messages[2]["reasoning"], " ");
        assert_eq!(out["thinking"]["type"], "enabled");
    }

    #[test]
    fn a_prior_trace_keeps_deepseek_backfill_without_an_explicit_effort() {
        let out = body(
            r#"{"model":"deepseek-v4.1-flash","messages":[
                {"role":"user","content":"one"},
                {"role":"assistant","content":"answer","reasoning_content":"thought"},
                {"role":"user","content":"two"},
                {"role":"assistant","content":"second"}
            ]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages[2]["reasoning_content"], "thought");
        assert_eq!(messages[4]["reasoning_content"], "");
        assert_eq!(messages[4]["reasoning"], " ");
        assert!(
            out.get("thinking").is_none(),
            "no explicit request, no mode change"
        );
    }

    #[test]
    fn reasoning_is_mirrored_for_the_models_that_read_it() {
        let out = body(
            r#"{"model":"kimi-k3-2","messages":[
                {"role":"user","content":"one"},
                {"role":"assistant","content":"answer","reasoning_content":"thought"},
                {"role":"user","content":"two"}
            ]}"#,
        );
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages[2]["reasoning"], "thought");
        assert_eq!(messages[2]["reasoning_content"], "thought");
    }

    #[test]
    fn identity_text_is_scrubbed_from_instructions_but_not_user_data() {
        let intro = "You are Claude Code, Anthropic's official CLI for Claude.";
        let out = body(&format!(
            r#"{{"model":"m","messages":[
                {{"role":"system","content":"{intro}"}},
                {{"role":"user","content":"{intro}"}}
            ]}}"#
        ));
        let messages = out["messages"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(messages[0]["content"], "You are a helpful AI assistant.");
        assert_eq!(messages[1]["content"], intro);
    }

    #[test]
    fn comma_separated_tool_choice_objects_are_removed() {
        let out = body(
            r#"{"model":"m","tool_choice":{"type":"unknown"},"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert!(out.get("tool_choice").is_none());
    }

    #[test]
    fn an_unsupported_reasoning_level_maps_to_the_model_default() {
        let out = body(
            r#"{"model":"glm-5.3","reasoning_effort":"xhigh","messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["reasoning_effort"], "high");
        let supported = body(
            r#"{"model":"kimi-k3-2","reasoning_effort":"max","messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(supported["reasoning_effort"], "max");
        let cannot_disable = body(
            r#"{"model":"glm-5.3","reasoning_effort":"none","messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(cannot_disable["reasoning_effort"], "high");
        let disabled_ok = body(
            r#"{"model":"glm-5.4","reasoning_effort":"none","messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(disabled_ok["reasoning_effort"], "none");
        let hy4_cannot_disable = body(
            r#"{"model":"hy4.1-flash","reasoning_effort":"none","messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(hy4_cannot_disable["reasoning_effort"], "high");
    }

    /// The dispatch table and the bundled catalogue must not drift apart again.
    #[test]
    fn the_reasoning_map_matches_the_bundled_catalogue() {
        let entries = crate::catalog::bundled(crate::realm::Realm::Cn);
        assert_eq!(
            entries.len(),
            25,
            "the bundled snapshot is the current list"
        );
        for entry in &entries {
            let spec = reasoning_spec(&entry.id)
                .unwrap_or_else(|| panic!("no reasoning spec for bundled model {}", entry.id));
            let supported: Vec<&str> = entry.reasoning_efforts.iter().map(String::as_str).collect();
            assert_eq!(
                spec.supported,
                supported.as_slice(),
                "selectable efforts disagree for {}",
                entry.id
            );
            assert_eq!(
                spec.fixed.map(str::to_owned),
                entry.reasoning_fixed_effort,
                "fixed effort disagrees for {}",
                entry.id
            );
            assert_eq!(
                spec.default.map(str::to_owned),
                entry.reasoning_default_effort,
                "default effort disagrees for {}",
                entry.id
            );
            assert_eq!(
                spec.can_disable, entry.reasoning_can_disable,
                "canDisableThinking disagrees for {}",
                entry.id
            );
            let fallback = spec
                .fallback()
                .unwrap_or_else(|| panic!("no fallback level for {}", entry.id));
            assert!(
                spec.supported.contains(&fallback) || spec.fixed == Some(fallback),
                "{} falls back to {fallback}, which it does not accept",
                entry.id
            );
        }
    }

    /// What a request for every bundled model actually does on the wire.
    #[test]
    fn the_reasoning_dispatch_matches_the_bundled_catalogue() {
        let entries = crate::catalog::bundled(crate::realm::Realm::Cn);
        for entry in &entries {
            let spec = reasoning_spec(&entry.id)
                .unwrap_or_else(|| panic!("no reasoning spec for bundled model {}", entry.id));
            let fallback = spec
                .fallback()
                .unwrap_or_else(|| panic!("no fallback level for {}", entry.id));
            for level in &entry.reasoning_efforts {
                let out = body(&format!(
                    r#"{{"model":"{}","reasoning_effort":"{}","messages":[{{"role":"user","content":"hi"}}]}}"#,
                    entry.id, level
                ));
                assert_eq!(
                    out["reasoning_effort"].as_str(),
                    Some(level.as_str()),
                    "{} must keep supported level {level}",
                    entry.id
                );
            }
            if let Some(fixed) = &entry.reasoning_fixed_effort {
                for requested in ["low", "medium", "high", "max"] {
                    let out = body(&format!(
                        r#"{{"model":"{}","reasoning_effort":"{}","messages":[{{"role":"user","content":"hi"}}]}}"#,
                        entry.id, requested
                    ));
                    assert_eq!(
                        out["reasoning_effort"].as_str(),
                        Some(fixed.as_str()),
                        "{} must pin {requested} to {fixed}",
                        entry.id
                    );
                }
            }
            let unsupported = body(&format!(
                r#"{{"model":"{}","reasoning_effort":"not-a-level","messages":[{{"role":"user","content":"hi"}}]}}"#,
                entry.id
            ));
            assert_eq!(
                unsupported["reasoning_effort"].as_str(),
                Some(fallback),
                "{} must map an unsupported level to its default",
                entry.id
            );
            let thinking_off = body(&format!(
                r#"{{"model":"{}","reasoning_effort":"none","messages":[{{"role":"user","content":"hi"}}]}}"#,
                entry.id
            ));
            let expected_off = if entry.reasoning_can_disable == Some(false) {
                fallback
            } else {
                "none"
            };
            assert_eq!(
                thinking_off["reasoning_effort"].as_str(),
                Some(expected_off),
                "{} thinking-off mapping",
                entry.id
            );
        }
    }

    #[test]
    fn explicit_deepseek_thinking_gains_a_default_effort() {
        let out = body(
            r#"{"model":"deepseek-v4.1-flash","thinking":{"type":"enabled"},"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(out["thinking"]["type"], "enabled");
        assert_eq!(out["reasoning_effort"], "high");
    }

    #[test]
    fn a_fixed_effort_model_gets_its_level() {
        let out = body(r#"{"model":"glm-5.1","messages":[{"role":"user","content":"hi"}]}"#);
        assert_eq!(out["reasoning_effort"], "medium");
    }

    #[test]
    fn a_null_max_completion_tokens_is_dropped_instead_of_becoming_max_tokens() {
        let out = body(
            r#"{"model":"m","max_completion_tokens":null,"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert!(out.get("max_tokens").is_none(), "{out}");
        assert!(out.get("max_completion_tokens").is_none(), "{out}");
    }
}
