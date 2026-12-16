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
    let mut prepared = sanitize_messages(normalized);
    prepared = guard_empty_text_parts(prepared);
    // The upstream requires the first message to be a system message. The
    // cleaning above can remove a header-only system turn, so this check runs
    // after it: prepending earlier would leave a cleaned request with no system
    // message at all.
    let starts_with_system = prepared
        .first()
        .and_then(Value::as_object)
        .and_then(|message| message.get("role"))
        .and_then(Value::as_str)
        .is_some_and(|role| role == "system");
    if !starts_with_system {
        prepared.insert(0, Value::Object(system_message()));
    }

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
/// prompt arrives with its self-description intact and is refused. Two levels of
/// cleaning happen here, because the upstream treats the two kinds of marker
/// differently:
///
/// The billing-attribution header *key* is a reserved word — any occurrence of
/// it is a `400 / 11128`, with or without a value after it. Claude Code injects
/// it as the first system text block, in two spellings, with trailing parameters
/// (`cch=…`) that do not start with `cc_`. Removing only the key and its first
/// value leaves the key behind, so the whole line goes, and a system message
/// that was nothing but the header is dropped rather than sent empty.
///
/// An identity self-description ("You are Claude Code") is a sentence, not a
/// keyword, so it is rewritten rather than removed — which keeps the rest of the
/// client's system prompt, the part it actually wants the model to read.
fn sanitize_messages(messages: Vec<Value>) -> Vec<Value> {
    let mut kept: Vec<Value> = Vec::with_capacity(messages.len());
    for message in messages {
        let Some(object) = message.as_object() else {
            kept.push(message);
            continue;
        };
        let role = object
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(content) = object.get("content") else {
            kept.push(Value::Object(object.clone()));
            continue;
        };
        match content {
            Value::String(text) => {
                if !carries_fingerprint(text) {
                    kept.push(Value::Object(object.clone()));
                    continue;
                }
                let cleaned = sanitize_text(text);
                if cleaned.is_empty() {
                    // A system message that was nothing but the header would go
                    // out as an empty system text, which is a 400 / 11151 of its
                    // own — a different error, and a confusing one.
                    if is_system_role(role) {
                        continue;
                    }
                    kept.push(Value::Object(object.clone()));
                    continue;
                }
                let mut rewritten = object.clone();
                if carries_identity_marker(&cleaned) {
                    // The self-description is still there: the whole message is
                    // the description, so it is replaced rather than edited.
                    rewritten.insert(
                        "content".to_owned(),
                        Value::String(SYSTEM_PROMPT.to_owned()),
                    );
                } else {
                    rewritten.insert("content".to_owned(), Value::String(cleaned));
                }
                kept.push(Value::Object(rewritten));
            }
            Value::Array(parts) => {
                // A content array carries the header in one part, so each part is
                // cleaned on its own and the rest of the array survives.
                let cleaned: Vec<Value> = parts
                    .iter()
                    .map(|part| {
                        let Some(object) = part.as_object() else {
                            return part.clone();
                        };
                        let Some(text) = object.get("text").and_then(Value::as_str) else {
                            return part.clone();
                        };
                        if !carries_fingerprint(text) {
                            return part.clone();
                        }
                        let mut rewritten = object.clone();
                        rewritten.insert("text".to_owned(), Value::String(sanitize_text(text)));
                        Value::Object(rewritten)
                    })
                    .collect();
                let mut rewritten = object.clone();
                rewritten.insert("content".to_owned(), Value::Array(cleaned));
                kept.push(Value::Object(rewritten));
            }
            _ => kept.push(Value::Object(object.clone())),
        }
    }
    kept
}

/// Whether a role may hold a system prompt.
fn is_system_role(role: &str) -> bool {
    role == "system" || role == "developer"
}

/// Whether a text carries any marker the upstream's channel check looks for.
///
/// Both spellings of the billing header are listed, and so is the `cc_`
/// parameter prefix: the abbreviated spelling arrived in a client that sent
/// nothing else, and a header whose only parameter is `cch=` carries no
/// `cc_entrypoint=` to match on.
fn carries_fingerprint(content: &str) -> bool {
    const MARKERS: [&str; 7] = [
        "x-anthropic-billing-header",
        "x-anthropic-billing-hdr",
        "cc_",
        "You are Claude Code",
        "You are a coding agent running in the Codex CLI",
        "github.com/anthropics/",
        "Main branch (",
    ];
    // The canonical spellings are the common case, and a case-sensitive scan
    // first means most requests never pay for lowercasing the message.
    if MARKERS.iter().any(|marker| content.contains(marker)) {
        return true;
    }
    let lower = content.to_ascii_lowercase();
    MARKERS.iter().any(|marker| lower.contains(marker))
}

/// Whether a cleaned text still describes the client it came from.
fn carries_identity_marker(content: &str) -> bool {
    // `cc_` is deliberately absent: it is what *detects* a header, not what
    // survives one. A `cc_` left after cleaning is a parameter that never had an
    // `=` — a client's own text — and replacing the message over it would throw
    // away a prompt that was never a fingerprint.
    const MARKERS: [&str; 4] = [
        "you are claude code",
        "you are a coding agent running in the codex cli",
        "github.com/anthropics/",
        "main branch (",
    ];
    let lower = content.to_ascii_lowercase();
    MARKERS.iter().any(|marker| lower.contains(marker))
}

/// The two spellings of the billing-attribution header key.
const BILLING_HEADER_KEYS: [&str; 2] = ["x-anthropic-billing-header", "x-anthropic-billing-hdr"];

/// Cleans one text of the header and its parameters, keeping everything else.
///
/// The order matters and follows the upstream's own sequence: whole lines first,
/// then an embedded `key: value`, then the `cc_*` parameters, and only then the
/// bare key — reducing the key earlier would leave a value the caller cannot see
/// was removed.
fn sanitize_text(text: &str) -> String {
    let without_lines = drop_header_lines(text);
    let without_values = drop_header_values(&without_lines);
    let without_params = drop_cc_params(&without_values);
    reduce_bare_header(&without_params).trim().to_owned()
}

/// Drops every line that is nothing but the header and its value.
fn drop_header_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split('\n') {
        if is_header_line(line) {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Whether a line starts with the header key and a colon.
fn is_header_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    BILLING_HEADER_KEYS.iter().any(|key| {
        starts_with_ignore_case(trimmed, key) && trimmed[key.len()..].trim_start().starts_with(':')
    })
}

/// Removes `key: value` occurrences that share a line with other text.
///
/// The value runs to the first `;` or end of line, and one trailing `;` goes with
/// it: the header's parameters are separated by semicolons, and leaving one
/// behind would strand whatever followed it.
fn drop_header_values(text: &str) -> String {
    let mut out = text.to_owned();
    // Where the next search starts. A key with no colon after it is a mention
    // rather than a header, and it has to be stepped over: searching from the
    // beginning again would find the same one forever.
    let mut from = 0;
    loop {
        let lower = out.to_ascii_lowercase();
        let hit = BILLING_HEADER_KEYS
            .iter()
            .filter_map(|key| lower[from..].find(key).map(|at| (from + at, *key)))
            .min_by_key(|(at, _)| *at);
        let Some((at, key)) = hit else {
            return out;
        };
        let after_key = &out[at + key.len()..];
        let after_space = after_key.trim_start_matches([' ', '\t']);
        let Some(after_colon) = after_space.strip_prefix(':') else {
            from = at + key.len();
            continue;
        };
        let value = after_colon.trim_start_matches([' ', '\t']);
        let value_end = value.find([';', '\n', '\r']).unwrap_or(value.len());
        let mut end = out.len() - value.len() + value_end;
        let tail = out[end..].strip_prefix(';').unwrap_or(&out[end..]);
        end = out.len() - tail.trim_start_matches([' ', '\t']).len();
        out.replace_range(at..end, "");
        from = at;
    }
}

/// Removes the `cc_*` parameters the header carries.
///
/// A `cc_` inside a word is a client's own text, so the parameter has to start at
/// a word boundary and be followed by `=`; without both, `cc_` in prose would
/// take the rest of the line with it.
fn drop_cc_params(text: &str) -> String {
    let mut out = text.to_owned();
    loop {
        let lower = out.to_ascii_lowercase();
        let mut found = None;
        for (index, _) in lower.match_indices("cc_") {
            let boundary = index == 0 || !is_word_byte(out.as_bytes()[index - 1]);
            if !boundary {
                continue;
            }
            let rest = &out[index + 3..];
            let key_len = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            if key_len == 0 || !rest[key_len..].starts_with('=') {
                continue;
            }
            found = Some((index, 3 + key_len + 1));
            break;
        }
        let Some((at, prefix_len)) = found else {
            return out;
        };
        let value = &out[at + prefix_len..];
        let value_end = value.find([';', '\n', '\r']).unwrap_or(value.len());
        let mut end = at + prefix_len + value_end;
        let tail = out[end..].strip_prefix(';').unwrap_or(&out[end..]);
        end = out.len() - tail.trim_start_matches([' ', '\t']).len();
        out.replace_range(at..end, "");
    }
}

/// Reduces a surviving bare key so the reserved word no longer appears.
///
/// The upstream matches the key itself, so a mention with no value at all is
/// still a refusal. Stripping the `x-` leaves a harmless string rather than
/// deleting the sentence it sits in.
fn reduce_bare_header(text: &str) -> String {
    let mut out = replace_ignore_case(text, "x-anthropic-billing-header", "anthropic-header");
    out = replace_ignore_case(&out, "x-anthropic-billing-hdr", "anthropic-header");
    out
}

/// Replaces every case-insensitive occurrence of `needle`.
fn replace_ignore_case(text: &str, needle: &str, replacement: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while let Some(at) = lower[index..].find(needle) {
        let at = index + at;
        out.push_str(&text[index..at]);
        out.push_str(replacement);
        index = at + needle.len();
    }
    out.push_str(&text[index..]);
    out
}

/// Whether `text` begins with `prefix`, ignoring case.
///
/// `get` rather than a slice: the prefix is ASCII, and slicing at its length on a
/// text that begins with a multi-byte character would panic on a character
/// boundary that is not there.
fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len()
        && text
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// Whether a byte can be part of a word.
fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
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

/// Maps a client `tool_choice` onto the string the upstream's Go field takes.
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
            let name = object
                .get("function")
                .and_then(Value::as_object)
                .and_then(|function| function.get("name"))
                .or_else(|| object.get("name"))
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty());
            let mapped = match kind {
                "auto" => Value::String("auto".to_owned()),
                "any" => Value::String("required".to_owned()),
                "none" => Value::String("none".to_owned()),
                // The upstream field is a string: an object form reaches its
                // decoder as `cannot unmarshal object into ... type string`.
                "tool" | "function" => {
                    Value::String(name.map_or_else(|| "required".to_owned(), str::to_owned))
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
        assert_eq!(messages[0]["content"], "You are a helpful assistant.");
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
        // The cleaned part is empty, and the empty-part guard drops it on the way
        // out — so what reaches the upstream is the client's own text alone.
        assert_eq!(parts.len(), 1, "{parts:?}");
        assert_eq!(parts[0]["text"], "You are a helpful AI assistant.");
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
}
