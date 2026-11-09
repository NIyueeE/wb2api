//! Deriving the session key a client's request implies.
//!
//! The key is what ties several turns of one conversation together: it drives the
//! stable conversation id, which in turn decides which account keeps the cached
//! prompt prefix. A client that sends no key at all gets one derived from the
//! conversation's opening, so a multi-turn chat still lands on one account.

use axum::http::HeaderMap;
use serde_json::Value;

/// Header names clients use to carry a session or conversation id.
const SESSION_HEADERS: [&str; 4] = [
    "x-session-id",
    "x-conversation-id",
    "session_id",
    "conversation_id",
];

/// Extracts the session key from the headers and the payload.
///
/// The header wins when present; otherwise a well-known payload field is used;
/// otherwise the key is empty and the caller derives one from the messages.
#[must_use]
pub fn extract_session_key(headers: &HeaderMap, payload: &Value) -> String {
    for name in SESSION_HEADERS {
        if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok())
            && !value.trim().is_empty()
        {
            return value.trim().to_owned();
        }
    }
    for key in ["session_id", "conversation_id", "previous_response_id"] {
        if let Some(value) = payload.get(key).and_then(Value::as_str)
            && !value.trim().is_empty()
        {
            return value.trim().to_owned();
        }
    }
    String::new()
}

/// Derives a session key from the opening of a conversation.
///
/// Used when the client sent no key: several turns of the same chat then share
/// one account, which keeps the prompt cache warm. The key is a hash rather than
/// the text itself, so it is stable without being a copy of the user's prompt.
#[must_use]
pub fn derive_from_messages(messages: &[Value]) -> String {
    let mut fingerprint = String::new();
    for message in messages.iter().take(4) {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        let content = message
            .get("content")
            .map(Value::to_string)
            .unwrap_or_default();
        fingerprint.push_str(role);
        fingerprint.push(':');
        fingerprint.push_str(&content);
        fingerprint.push('\n');
    }
    if fingerprint.is_empty() {
        return String::new();
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in fingerprint.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("affinity-{hash:016x}")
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
                        .unwrap_or(axum::http::HeaderValue::from_static("")),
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
    fn an_empty_conversation_has_no_key() {
        assert_eq!(derive_from_messages(&[]), "");
    }
}
