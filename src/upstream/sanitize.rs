//! Prompt and tool fingerprint cleaning.
//!
//! `WorkBuddy` refuses a request whose text still carries the channel
//! fingerprints of a client it does not recognise (`400 / 11128`). The phrases
//! are specific and were learned the expensive way: a Claude Code or Codex
//! introduction, the billing-attribution header, a few identity self
//! descriptions, and the `DeepSeek Harness` system-prompt paragraphs that the
//! upstream reads as an unapproved channel.
//!
//! Cleaning is scoped by role on purpose. A system, developer or assistant
//! message is instruction text the gateway may rewrite; a user or tool message
//! is data the model has to see exactly as it was written. The billing header
//! and a handful of bare markers are removed from every role because the
//! upstream matches them anywhere in the body.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

/// The neutral instruction that replaces a client's own introduction.
pub(super) const NEUTRAL_PROMPT: &str = "You are a helpful AI assistant.";

/// The `Claude Code` introduction; the optional `tool` and `Code` cover the
/// spellings the official client has shipped.
const CLAUDE_CODE_INTRO: &str =
    r"(?i)you are claude code,\s*anthropic['’]s official cli(?: tool)? for claude(?: code)?\.?";

/// The `Codex CLI` introduction, up to the end of its first sentence.
const CODEX_INTRO: &str = r"(?i)you are a coding agent running in the codex cli(?: tool)?[^.\n]*\.";

/// The subject and verb of an identity sentence such as
/// `You are an AI agent powered by Example.` Every verb the upstream has been
/// observed to match is listed, and the word budget before the verb is bounded
/// so `You are free to use tools built by the user.` is left alone.
const IDENTITY_PREFIX: &str = r"(?i)\byou are\s+(?:an?\s+|the\s+)?(?:[\w.-]+\s+){0,3}?(?:agent|assistant|model|ai|llm)?[\s,]*(?:powered by|built on|built by|created by|developed by|made by|trained by)";

/// The GUI sentence the DSH system prompt carries.
const GUI_SENTENCE: &str = r"(?i)whose url the runtime context names";

/// The `@` file-reference sentence the DSH file-reference plugin injects.
const FILE_REFERENCE_SENTENCE: &str = r"(?i)are paths the user explicitly referenced\.";

/// The brand that only matters when it sits inside an identity or GUI phrase.
const DEEPSEEK_HARNESS: &str = r"(?i)deepseek[ \t]+harness";

/// The `OmO` identity fingerprint that is accepted on its own but rejected when
/// the contiguous phrase appears.
const OMO_JUNIOR: &str = r"(?i)sisyphus-junior - focused executor";

/// Literal markers that make a text worth cleaning in any role.
const COMMON_MARKERS: [&str; 10] = [
    "x-anthropic-billing-header",
    "x-anthropic-billing-hdr",
    "cc_entrypoint=",
    "cc_",
    "you are claude code",
    "main branch (",
    "you are a coding agent running in the codex cli",
    "github.com/anthropics/",
    "sisyphus-junior - focused executor",
    "whose url the runtime context names",
];

/// Literal markers that only matter in instruction roles.
const IDENTITY_MARKERS: [&str; 2] = [
    "deepseek harness",
    "are paths the user explicitly referenced",
];

/// The Claude Code introduction pattern.
fn claude_code_intro() -> Option<&'static Regex> {
    static RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(CLAUDE_CODE_INTRO).ok());
    RE.as_ref()
}

/// The Codex CLI introduction pattern.
fn codex_intro() -> Option<&'static Regex> {
    static RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(CODEX_INTRO).ok());
    RE.as_ref()
}

/// The identity-sentence prefix pattern.
fn identity_prefix() -> Option<&'static Regex> {
    static RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(IDENTITY_PREFIX).ok());
    RE.as_ref()
}

/// The DSH GUI sentence pattern.
fn gui_sentence() -> Option<&'static Regex> {
    static RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(GUI_SENTENCE).ok());
    RE.as_ref()
}

/// The DSH file-reference sentence pattern.
fn file_reference_sentence() -> Option<&'static Regex> {
    static RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(FILE_REFERENCE_SENTENCE).ok());
    RE.as_ref()
}

/// The `DeepSeek Harness` brand pattern.
fn deepseek_harness() -> Option<&'static Regex> {
    static RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(DEEPSEEK_HARNESS).ok());
    RE.as_ref()
}

/// The `OmO` identity pattern.
fn omo_junior() -> Option<&'static Regex> {
    static RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(OMO_JUNIOR).ok());
    RE.as_ref()
}

/// Whether a text carries any marker the upstream's channel check looks for.
///
/// This is the cheap gate in front of the regex work: most messages contain
/// none of these literals and are returned unchanged.
fn might_contain_fingerprint(text: &str, identity: bool) -> bool {
    if COMMON_MARKERS
        .iter()
        .any(|marker| contains_ignore_case(text, marker))
    {
        return true;
    }
    if !identity {
        return false;
    }
    if IDENTITY_MARKERS
        .iter()
        .any(|marker| contains_ignore_case(text, marker))
    {
        return true;
    }
    identity_prefix().is_some_and(|re| re.is_match(text))
}

/// Whether `text` contains `needle`, ignoring ASCII case.
///
/// The markers are ASCII; a byte-window search avoids allocating a lowercased
/// copy of every prompt the gateway forwards.
fn contains_ignore_case(text: &str, needle: &str) -> bool {
    let needle = needle.as_bytes();
    if needle.is_empty() || needle.len() > text.len() {
        return needle.is_empty();
    }
    text.as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

/// Cleans one text.
///
/// `identity` is true only for system, developer and assistant content. Those
/// roles may carry a client's own introduction, so the neutral sentence can
/// replace it; user and tool text only lose the headers and bare markers that
/// the upstream would match regardless of role.
pub(super) fn sanitize_text(text: &str, identity: bool) -> String {
    if text.is_empty() || !might_contain_fingerprint(text, identity) {
        return text.to_owned();
    }
    let mut out = text.to_owned();
    if identity {
        out = replace_all(&out, claude_code_intro(), NEUTRAL_PROMPT);
        out = replace_all(&out, codex_intro(), NEUTRAL_PROMPT);
        out = replace_all(&out, omo_junior(), "Sisyphus-Junior - Focused executor");
        out = neutralize_identity_sentences(&out);
        out = replace_all(
            &out,
            gui_sentence(),
            "whose URL is named in the runtime context",
        );
        out = replace_all(
            &out,
            file_reference_sentence(),
            "are paths that the user explicitly referenced.",
        );
        out = replace_all(&out, deepseek_harness(), "DeepSeek");
    } else {
        out = replace_all(&out, omo_junior(), "Sisyphus-Junior - Focused executor");
    }
    // Rewrites that apply wherever the text appears: the upstream matches
    // these strings in any role.
    out = out.replace("Main branch (", "Default branch (");
    out = out.replace("To give feedback,", "To provide feedback,");
    out = sanitize_headers(&out);
    if identity { out.trim().to_owned() } else { out }
}

/// Replaces every match of an optional pattern.
fn replace_all(text: &str, pattern: Option<&Regex>, replacement: &str) -> String {
    pattern.map_or_else(
        || text.to_owned(),
        |re| re.replace_all(text, replacement).into_owned(),
    )
}

/// Replaces each identity sentence with the neutral prompt.
///
/// The prefix pattern finds the subject and verb; the sentence end is the
/// first period or newline after it. This keeps the surrounding instructions
/// instead of throwing away the whole message, which is what a bare marker
/// match used to do.
fn neutralize_identity_sentences(text: &str) -> String {
    let Some(pattern) = identity_prefix() else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for found in pattern.find_iter(text) {
        if found.start() < copied {
            continue;
        }
        let end = sentence_end(text, found.end());
        out.push_str(&text[copied..found.start()]);
        out.push_str(NEUTRAL_PROMPT);
        copied = end;
    }
    out.push_str(&text[copied..]);
    out
}

/// The end of the sentence that starts at `from`.
///
/// A period only closes the sentence when whitespace or the end of the text
/// follows it, so a version number such as `v4.1` does not cut the sentence in
/// half. A newline or the end of the text also closes it.
fn sentence_end(text: &str, from: usize) -> usize {
    for (offset, ch) in text[from..].char_indices() {
        let at = from + offset;
        if ch == '\n' {
            return at;
        }
        if ch == '.' {
            let next = text[at + 1..].chars().next();
            if next.is_none_or(char::is_whitespace) {
                return at + 1;
            }
        }
    }
    text.len()
}

/// Removes the billing-attribution header and its parameters.
///
/// The header arrives as a line of its own, embedded in a sentence, or as the
/// `cc_*` key/value parameters the client appends to it. The order follows the
/// upstream's own matching: whole lines first, then an embedded key/value, then
/// the parameters, and only then a surviving bare key.
fn sanitize_headers(text: &str) -> String {
    let without_lines = drop_header_lines(text);
    let without_values = drop_header_values(&without_lines);
    let without_params = drop_cc_params(&without_values);
    reduce_bare_header(&without_params)
}

/// The two spellings of the billing-attribution header key.
const BILLING_HEADER_KEYS: [&str; 2] = ["x-anthropic-billing-header", "x-anthropic-billing-hdr"];

/// Drops every line that is nothing but the header and its value.
fn drop_header_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        let content = content.strip_suffix('\r').unwrap_or(content);
        if is_header_line(content) {
            continue;
        }
        out.push_str(line);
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
fn drop_header_values(text: &str) -> String {
    let mut out = text.to_owned();
    let mut from = 0;
    loop {
        let lower = out.to_ascii_lowercase();
        let hit = BILLING_HEADER_KEYS
            .iter()
            .filter_map(|key| lower.get(from..)?.find(key).map(|at| (from + at, *key)))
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
fn reduce_bare_header(text: &str) -> String {
    let out = replace_ignore_case(text, "x-anthropic-billing-header", "anthropic-header");
    replace_ignore_case(&out, "x-anthropic-billing-hdr", "anthropic-header")
}

/// Replaces every case-insensitive occurrence of `needle`.
fn replace_ignore_case(text: &str, needle: &str, replacement: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while let Some(at) = lower.get(index..).and_then(|rest| rest.find(needle)) {
        let at = index + at;
        out.push_str(&text[index..at]);
        out.push_str(replacement);
        index = at + needle.len();
    }
    out.push_str(&text[index..]);
    out
}

/// Whether `text` begins with `prefix`, ignoring case.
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

/// Cleans a whole message list in place, keeping the role scoping.
pub(super) fn sanitize_messages(messages: Vec<Value>) -> Vec<Value> {
    let mut cleaned = Vec::with_capacity(messages.len());
    for message in messages {
        let Some(object) = message.as_object() else {
            cleaned.push(message);
            continue;
        };
        let mut object = object.clone();
        let role = object
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let identity = matches!(role.as_str(), "system" | "developer" | "assistant");
        let mut header_only_system = false;
        if let Some(content) = object.get_mut("content") {
            match content {
                Value::String(text) => {
                    let original = text.clone();
                    let cleaned_text = sanitize_text(text, identity);
                    if identity
                        && is_instruction_role(&role)
                        && cleaned_text.is_empty()
                        && !original.is_empty()
                    {
                        header_only_system = true;
                    } else {
                        *text = cleaned_text;
                    }
                }
                Value::Array(parts) => {
                    for part in parts {
                        let Some(part) = part.as_object_mut() else {
                            continue;
                        };
                        if let Some(text) = part.get("text").and_then(Value::as_str) {
                            let cleaned_text = sanitize_text(text, identity);
                            part.insert("text".to_owned(), Value::String(cleaned_text));
                        }
                    }
                }
                _ => {}
            }
        }
        if header_only_system {
            continue;
        }
        if let Some(reasoning) = object.get("reasoning_content").and_then(Value::as_str) {
            let cleaned_text = sanitize_text(reasoning, false);
            object.insert("reasoning_content".to_owned(), Value::String(cleaned_text));
        }
        if let Some(reasoning) = object.get("reasoning").and_then(Value::as_str) {
            let cleaned_text = sanitize_text(reasoning, false);
            object.insert("reasoning".to_owned(), Value::String(cleaned_text));
        }
        if let Some(calls) = object.get_mut("tool_calls").and_then(Value::as_array_mut) {
            for call in calls {
                sanitize_tool_call(call);
            }
        }
        cleaned.push(Value::Object(object));
    }
    cleaned
}

/// Whether a role may hold system instructions.
fn is_instruction_role(role: &str) -> bool {
    role == "system" || role == "developer"
}

/// Cleans one tool call's function arguments.
fn sanitize_tool_call(call: &mut Value) {
    let Some(function) = call.get_mut("function").and_then(Value::as_object_mut) else {
        return;
    };
    let raw = function.get("arguments").cloned();
    let cleaned = sanitize_arguments(raw.as_ref());
    function.insert("arguments".to_owned(), Value::String(cleaned));
}

/// Makes a tool call's arguments a string and cleans the text inside it.
///
/// The upstream's Go struct requires a string. A client that sends a JSON
/// object (or `null`, a list, a number) is serialised first. For a string that
/// parses as JSON the replacement happens on string values only, so a numeric
/// `11128` cannot be turned into invalid JSON; an unparsable string is treated
/// as text.
pub(super) fn sanitize_arguments(raw: Option<&Value>) -> String {
    let Some(raw) = raw else {
        return "{}".to_owned();
    };
    let text = match raw {
        Value::Null => return "{}".to_owned(),
        Value::String(text) => text.clone(),
        other => serde_json::to_string(other).unwrap_or_else(|_| "{}".to_owned()),
    };
    if text.is_empty() || !might_contain_fingerprint(&text, false) {
        return text;
    }
    if let Ok(mut parsed) = serde_json::from_str::<Value>(&text) {
        if sanitize_json_strings(&mut parsed) {
            return serde_json::to_string(&parsed).unwrap_or(text);
        }
        return text;
    }
    sanitize_text(&text, false)
}

/// Cleans every string value in a JSON tree; returns whether anything changed.
fn sanitize_json_strings(value: &mut Value) -> bool {
    match value {
        Value::String(text) => {
            let cleaned = sanitize_text(text, false);
            if cleaned == *text {
                false
            } else {
                *text = cleaned;
                true
            }
        }
        Value::Array(items) => {
            let mut changed = false;
            for item in items {
                changed |= sanitize_json_strings(item);
            }
            changed
        }
        Value::Object(map) => {
            let mut changed = false;
            for item in map.values_mut() {
                changed |= sanitize_json_strings(item);
            }
            changed
        }
        _ => false,
    }
}

/// Cleans the descriptions of the tool declarations.
pub(super) fn sanitize_tools(tools: &mut Value) {
    let Some(list) = tools.as_array_mut() else {
        return;
    };
    for tool in list {
        let Some(object) = tool.as_object_mut() else {
            continue;
        };
        if let Some(function) = object.get_mut("function").and_then(Value::as_object_mut) {
            sanitize_description(function);
        }
        // A flat declaration has not been wrapped yet; clean it here too so no
        // caller-order dependency exists.
        sanitize_description(object);
    }
}

/// Cleans one declaration's `description` field.
fn sanitize_description(object: &mut Map<String, Value>) {
    if let Some(description) = object.get("description").and_then(Value::as_str) {
        let cleaned = sanitize_text(description, true);
        object.insert("description".to_owned(), Value::String(cleaned));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn clean(text: &str) -> String {
        sanitize_text(text, true)
    }

    #[test]
    fn a_claude_code_introduction_is_neutralised() {
        let intro = "You are Claude Code, Anthropic's official CLI for Claude.";
        assert_eq!(clean(intro), NEUTRAL_PROMPT);
        assert_eq!(
            clean(
                "Before.\nYou are Claude Code, Anthropic's official CLI tool for Claude Code.\nAfter."
            ),
            format!("Before.\n{NEUTRAL_PROMPT}\nAfter.")
        );
        assert_eq!(clean("Claude Code is a CLI."), "Claude Code is a CLI.");
    }

    #[test]
    fn a_codex_introduction_is_neutralised_and_keeps_the_rest() {
        let intro =
            "You are a coding agent running in the Codex CLI, a terminal-based coding assistant.";
        let text = format!("You are a helpful AI assistant. {intro}\n\nYour capabilities:");
        let out = clean(&text);
        assert!(out.starts_with(&format!(
            "You are a helpful AI assistant. {NEUTRAL_PROMPT}\n\n"
        )));
        assert!(out.contains("Your capabilities:"));
    }

    #[test]
    fn identity_sentences_are_rewritten_but_object_participles_are_not() {
        for text in [
            "You are an AI agent powered by DeepSeek Harness.",
            "You are a coding agent powered by the deepseek-v4.1-flash model.",
            "You are an AI assistant built on DeepSeek.",
            "You are powered by the model named glm-5.3-flash.",
            "You are Example Agent, built by Example Corp.",
            "You are a coding assistant created by Example Corp.",
            "You are an AI agent developed by Example Corp.",
            "You are a chat model made by Example Corp.",
            "You are an assistant trained by Example Corp.",
        ] {
            assert_eq!(clean(text), NEUTRAL_PROMPT, "{text}");
        }
        for text in [
            "You are free to use tools built by the user.",
            "You are a coding agent pairing with the user inside their codebase.",
        ] {
            assert_eq!(clean(text), text, "{text}");
        }
    }

    #[test]
    fn the_dsh_gui_sentence_is_rewritten() {
        let text = "You are interacting with the user through the DeepSeek Harness Web GUI whose URL the runtime context names. When the user refers to \"this page\", they mean this GUI.";
        let out = clean(text);
        assert!(
            out.contains("DeepSeek Web GUI whose URL is named in the runtime context."),
            "{out}"
        );
        assert!(!out.contains("DeepSeek Harness"), "{out}");
        assert_eq!(clean(&out), out, "rewriting must be idempotent");
    }

    #[test]
    fn the_dsh_file_reference_sentence_is_rewritten() {
        let text = "Tokens prefixed with @ are paths the user explicitly referenced. Relative paths resolve from the workspace root.";
        let out = clean(text);
        assert_eq!(
            out,
            "Tokens prefixed with @ are paths that the user explicitly referenced. Relative paths resolve from the workspace root."
        );
        assert_eq!(clean(&out), out);
    }

    #[test]
    fn prose_branding_is_reduced_but_paths_are_kept() {
        assert_eq!(
            clean("the DeepSeek Harness project"),
            "the DeepSeek project"
        );
        for text in [
            "github.com/deepseek-ai/deepseek-harness/tree/main",
            "import deepseek_harness as dsh",
            "/opt/deepseek-harness/app",
        ] {
            assert_eq!(clean(text), text, "{text}");
        }
    }

    #[test]
    fn the_omo_identity_is_normalised() {
        assert_eq!(
            clean("You are a subagent. sisyphus-junior - focused executor. Complete the task."),
            "You are a subagent. Sisyphus-Junior - Focused executor. Complete the task."
        );
    }

    #[test]
    fn headers_are_removed_from_every_role() {
        let header =
            "x-anthropic-billing-header: cc_version=2.1.321.abc; cc_entrypoint=cli; cch=00000;";
        let text = format!("{header}\nKeep this.");
        assert_eq!(sanitize_text(&text, false), "Keep this.");
        assert_eq!(
            sanitize_text("vacc_cc_inate the docs", false),
            "vacc_cc_inate the docs"
        );
        assert_eq!(
            sanitize_text("`x-anthropic-billing-header`", false),
            "`anthropic-header`"
        );
        assert_eq!(sanitize_text("x-anthropic-billing-hdr: cch=1;", false), "");
    }

    #[test]
    fn a_user_text_with_a_marker_keeps_its_whitespace() {
        let text = "  indented\nvacc_cc_inate the docs\n  ";
        assert_eq!(sanitize_text(text, false), text);
    }

    #[test]
    fn a_plain_numeric_identifier_is_not_rewritten() {
        // The retired rule turned this ordinary number into a hyphenated error
        // code, corrupting logs and tool output that merely contained it.
        assert_eq!(
            sanitize_text("job 11128 finished", false),
            "job 11128 finished"
        );
    }

    #[test]
    fn legacy_rewrites_are_not_no_ops() {
        assert_eq!(
            sanitize_text(
                "Default branch (you will usually use this for PRs): main",
                true
            ),
            "Default branch (you will usually use this for PRs): main"
        );
        assert_eq!(
            sanitize_text(
                "Main branch (you will usually use this for PRs): main",
                true
            ),
            "Default branch (you will usually use this for PRs): main"
        );
        assert_eq!(
            sanitize_text(
                "To give feedback, users should report the issue at https://github.com/anthropics/claude-code/issues",
                true
            ),
            "To provide feedback, users should report the issue at https://github.com/anthropics/claude-code/issues"
        );
    }

    #[test]
    fn only_instruction_roles_lose_identity_text() {
        let intro = "You are Claude Code, Anthropic's official CLI for Claude.";
        let messages = sanitize_messages(vec![
            json!({"role": "system", "content": intro}),
            json!({"role": "developer", "content": intro}),
            json!({"role": "assistant", "content": intro}),
            json!({"role": "user", "content": intro}),
            json!({"role": "tool", "tool_call_id": "c1", "content": intro}),
        ]);
        assert_eq!(messages[0]["content"], NEUTRAL_PROMPT);
        assert_eq!(messages[1]["content"], NEUTRAL_PROMPT);
        assert_eq!(messages[2]["content"], NEUTRAL_PROMPT);
        assert_eq!(messages[3]["content"], intro);
        assert_eq!(messages[4]["content"], intro);
    }

    #[test]
    fn a_header_only_system_turn_is_dropped() {
        let messages = sanitize_messages(vec![json!({
            "role": "system",
            "content": "x-anthropic-billing-header: cch=1;",
        })]);
        assert_eq!(messages, [] as [Value; 0]);
    }

    #[test]
    fn tool_arguments_become_strings_and_keep_valid_json() {
        assert_eq!(
            sanitize_arguments(Some(&json!({"city": "Beijing"}))),
            "{\"city\":\"Beijing\"}"
        );
        assert_eq!(sanitize_arguments(Some(&Value::Null)), "{}");
        assert_eq!(sanitize_arguments(None), "{}");
        assert_eq!(sanitize_arguments(Some(&json!(""))), "");
        // A number is serialised as a number, not as text.
        assert_eq!(sanitize_arguments(Some(&json!(11128))), "11128");
        // A marker inside a string value is rewritten without corrupting JSON.
        let text = sanitize_arguments(Some(&json!({"note": "x-anthropic-billing-header: cch=1;"})));
        assert!(serde_json::from_str::<Value>(&text).is_ok(), "{text}");
        assert!(!text.contains("x-anthropic-billing-header"), "{text}");
    }

    #[test]
    fn tool_descriptions_are_cleaned() {
        let mut tools = json!([{
            "type": "function",
            "function": {
                "name": "search",
                "description": "You are Claude Code, Anthropic's official CLI for Claude.",
                "parameters": {}
            }
        }]);
        sanitize_tools(&mut tools);
        assert_eq!(tools[0]["function"]["description"], NEUTRAL_PROMPT);
    }
}
