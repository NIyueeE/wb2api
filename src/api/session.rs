//! Deriving the session key a client's request implies.
//!
//! The key is what ties several turns of one conversation together: it drives the
//! stable conversation id and the account affinity that keeps the upstream's
//! prompt cache warm. The derivation uses the opening of the conversation, plus
//! the first assistant reply when it is present. Two conversations that open
//! with the same line would otherwise share one affinity slot and overwrite each
//! other's account on every turn; including that first reply separates them
//! from the second turn on. Once present, it never changes, so the key remains
//! stable for the rest of the conversation.

use axum::http::HeaderMap;
use serde_json::Value;

/// Header names clients use to carry a session or conversation id.
///
/// `Conversation-Id` and `Session-Id` are the spellings the reference clients
/// use; the `x-` forms are what `OpenAI` and Codex clients send.
const SESSION_HEADERS: [&str; 8] = [
    "x-conversation-id",
    "conversation-id",
    "x-session-id",
    "session-id",
    "x-claude-code-session-id",
    "x-deepseek-harness-session-id",
    "session_id",
    "conversation_id",
];

/// The largest session key kept as plain text.
///
/// The key is held for the two-hour affinity window, and it can come from a
/// header or payload field chosen by the client. A long value is replaced by a
/// stable hash so a client cannot turn the binding table into a memory store.
const MAX_SESSION_KEY_BYTES: usize = 256;

/// The FNV-1a 64-bit basis and prime used for derived session keys.
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// An FNV-1a sink that hashes bytes as they are written.
///
/// Avoids building a serialized copy of a potentially huge opening message just
/// to hash it; `serde_json::to_writer` feeds this directly.
struct FnvHasher {
    /// The running hash.
    hash: u64,
}

impl FnvHasher {
    /// Starts a new hash.
    fn new() -> Self {
        Self { hash: FNV_OFFSET }
    }

    /// Folds one byte slice into the hash.
    fn hash_bytes(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.hash ^= u64::from(*byte);
            self.hash = self.hash.wrapping_mul(FNV_PRIME);
        }
    }
}

impl std::io::Write for FnvHasher {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.hash_bytes(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Bounds a client-supplied session key.
fn bounded_session_key(key: String) -> String {
    if key.len() <= MAX_SESSION_KEY_BYTES {
        return key;
    }
    let mut hasher = FnvHasher::new();
    hasher.hash_bytes(key.as_bytes());
    format!("session-{:016x}", hasher.hash)
}

/// Extracts the session key from the headers and the payload.
///
/// The header wins when present; otherwise a well-known payload field is used;
/// otherwise the key is empty and the caller derives one from the messages.
#[must_use]
pub fn extract_session_key(headers: &HeaderMap, payload: &Value) -> String {
    for name in SESSION_HEADERS {
        if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok()) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return bounded_session_key(trimmed.to_owned());
            }
        }
    }
    for key in [
        "conversation_id",
        "conversationId",
        "session_id",
        "sessionId",
        "prompt_cache_key",
        "previous_response_id",
    ] {
        if let Some(value) = payload.get(key).and_then(Value::as_str) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return bounded_session_key(trimmed.to_owned());
            }
        }
    }
    for key in [
        "conversation_id",
        "conversationId",
        "session_id",
        "sessionId",
    ] {
        if let Some(value) = payload
            .get("metadata")
            .and_then(Value::as_object)
            .and_then(|metadata| metadata.get(key))
            .and_then(Value::as_str)
        {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return bounded_session_key(trimmed.to_owned());
            }
        }
    }
    String::new()
}

/// Derives a session key from the opening of a conversation.
///
/// Used when the client sent no key. The first system/developer message, the
/// first user message and the first assistant reply participate. A first turn
/// has no assistant reply yet, so its key can change once when the reply
/// arrives; from then on later user and assistant turns leave it unchanged.
/// Sharing the opening-only key between two conversations with the same first
/// line made them overwrite each other's account binding every turn; the first
/// reply is the first reliable point where they differ.
#[must_use]
pub fn derive_from_messages(messages: &[Value]) -> String {
    let mut picked: Vec<&Value> = Vec::new();
    if let Some(system) = messages.iter().find(|message| {
        matches!(
            message.get("role").and_then(Value::as_str),
            Some("system" | "developer")
        )
    }) {
        picked.push(system);
    }
    if let Some(user) = messages
        .iter()
        .find(|message| message.get("role").and_then(Value::as_str) == Some("user"))
    {
        picked.push(user);
    }
    if let Some(assistant) = messages
        .iter()
        .find(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
    {
        picked.push(assistant);
    }
    if picked.is_empty()
        && let Some(first) = messages.first()
    {
        picked.push(first);
    }
    if picked.is_empty() {
        return String::new();
    }
    let mut hasher = FnvHasher::new();
    for message in picked {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        hasher.hash_bytes(role.as_bytes());
        hasher.hash_bytes(b":");
        if let Some(content) = message.get("content") {
            // Serializing straight into the hasher keeps the derived key free of
            // a full concatenated fingerprint string (and its JSON copies).
            let _ = serde_json::to_writer(&mut hasher, content);
        }
        hasher.hash_bytes(b"\n");
    }
    format!("affinity-{:016x}", hasher.hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header_map(entries: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in entries {
            if let Ok(name) = axum::http::HeaderName::from_bytes(name.as_bytes()) {
                map.insert(
                    name,
                    axum::http::HeaderValue::from_str(value)
                        .unwrap_or_else(|_| axum::http::HeaderValue::from_static("")),
                );
            }
        }
        map
    }

    #[test]
    fn a_session_header_wins() {
        let headers = header_map(&[("x-session-id", "s1")]);
        let payload = serde_json::json!({"session_id": "p1"});
        assert_eq!(extract_session_key(&headers, &payload), "s1");
    }

    #[test]
    fn a_conversation_header_is_used() {
        let headers = header_map(&[("x-conversation-id", "c1")]);
        let payload = serde_json::json!({});
        assert_eq!(extract_session_key(&headers, &payload), "c1");
    }

    #[test]
    fn the_reference_header_and_metadata_spellings_are_read() {
        let headers = header_map(&[("Conversation-Id", "c-legacy")]);
        assert_eq!(
            extract_session_key(&headers, &serde_json::json!({})),
            "c-legacy"
        );
        let empty = header_map(&[]);
        let payload = serde_json::json!({"metadata": {"conversation_id": "m1"}});
        assert_eq!(extract_session_key(&empty, &payload), "m1");
        let payload = serde_json::json!({"prompt_cache_key": "cache-1"});
        assert_eq!(extract_session_key(&empty, &payload), "cache-1");
    }

    #[test]
    fn a_conversation_header_outranks_a_session_header() {
        let headers = header_map(&[("x-session-id", "s1"), ("x-conversation-id", "c1")]);
        assert_eq!(extract_session_key(&headers, &serde_json::json!({})), "c1");
    }

    #[test]
    fn a_payload_field_is_used_when_no_header_is_present() {
        let headers = header_map(&[]);
        let payload = serde_json::json!({"previous_response_id": "r1"});
        assert_eq!(extract_session_key(&headers, &payload), "r1");
    }

    #[test]
    fn an_empty_header_is_ignored() {
        let headers = header_map(&[("x-session-id", "   ")]);
        let payload = serde_json::json!({"session_id": "p1"});
        assert_eq!(extract_session_key(&headers, &payload), "p1");
    }

    #[test]
    fn no_key_at_all_is_empty() {
        let headers = header_map(&[]);
        let payload = serde_json::json!({"model": "m"});
        assert_eq!(extract_session_key(&headers, &payload), "");
    }

    #[test]
    fn a_derived_key_is_stable_and_distinct() {
        let messages = vec![
            serde_json::json!({"role": "user", "content": "hello"}),
            serde_json::json!({"role": "assistant", "content": "hi"}),
        ];
        let first = derive_from_messages(&messages);
        let second = derive_from_messages(&messages);
        assert_eq!(first, second);
        assert!(first.starts_with("affinity-"));
        let other =
            derive_from_messages(&[serde_json::json!({"role": "user", "content": "other"})]);
        assert_ne!(first, other);
    }

    #[test]
    fn the_first_reply_separates_conversations_with_the_same_opening() {
        let first = derive_from_messages(&[
            serde_json::json!({"role": "system", "content": "sys"}),
            serde_json::json!({"role": "user", "content": "first"}),
            serde_json::json!({"role": "assistant", "content": "reply"}),
        ]);
        let other = derive_from_messages(&[
            serde_json::json!({"role": "system", "content": "sys"}),
            serde_json::json!({"role": "user", "content": "first"}),
            serde_json::json!({"role": "assistant", "content": "a different reply"}),
        ]);
        assert_ne!(first, other);
    }

    #[test]
    fn adding_turns_after_the_first_reply_does_not_change_the_key() {
        let opening = vec![
            serde_json::json!({"role": "system", "content": "sys"}),
            serde_json::json!({"role": "user", "content": "first"}),
            serde_json::json!({"role": "assistant", "content": "reply"}),
        ];
        let later = vec![
            serde_json::json!({"role": "system", "content": "sys"}),
            serde_json::json!({"role": "user", "content": "first"}),
            serde_json::json!({"role": "assistant", "content": "reply"}),
            serde_json::json!({"role": "user", "content": "second"}),
            serde_json::json!({"role": "assistant", "content": "reply two"}),
        ];
        assert_eq!(
            derive_from_messages(&opening),
            derive_from_messages(&later),
            "the affinity key must not change as the conversation grows"
        );
    }

    #[test]
    fn the_key_changes_once_when_the_first_reply_arrives() {
        let opening = vec![
            serde_json::json!({"role": "system", "content": "sys"}),
            serde_json::json!({"role": "user", "content": "first"}),
        ];
        let second_turn = [
            opening.as_slice(),
            &[serde_json::json!({"role": "assistant", "content": "reply"})],
        ]
        .concat();
        assert_ne!(
            derive_from_messages(&opening),
            derive_from_messages(&second_turn)
        );
    }

    #[test]
    fn different_systems_or_openings_produce_different_keys() {
        let one = derive_from_messages(&[
            serde_json::json!({"role": "system", "content": "one"}),
            serde_json::json!({"role": "user", "content": "hi"}),
        ]);
        let two = derive_from_messages(&[
            serde_json::json!({"role": "system", "content": "two"}),
            serde_json::json!({"role": "user", "content": "hi"}),
        ]);
        assert_ne!(one, two);
    }

    #[test]
    fn an_empty_conversation_has_no_key() {
        assert_eq!(derive_from_messages(&[]), "");
    }

    #[test]
    fn a_huge_client_session_key_is_bounded_and_stable() {
        let huge = "x".repeat(10_000);
        let headers = header_map(&[("x-session-id", &huge)]);
        let key = extract_session_key(&headers, &serde_json::json!({}));
        assert!(key.starts_with("session-"), "{key}");
        assert!(key.len() <= MAX_SESSION_KEY_BYTES);
        assert_eq!(key, extract_session_key(&headers, &serde_json::json!({})));
        assert_ne!(key, bounded_session_key(format!("{huge}y")));
    }
}
