//! The browser policy: which origins may call the gateway from a page.
//!
//! A browser panel hosted separately from the gateway — a dev server, a static
//! host, sometimes a `file://` page — is a cross-origin caller, and a browser
//! refuses to let it read an answer unless the gateway says it may. This layer
//! is that statement; a panel served by the gateway on the same origin needs
//! none of it.
//!
//! The list is configured (`WB_CORS_ORIGINS`). With nothing configured the
//! gateway answers exactly as it did before, so a same-origin deployment is
//! untouched and a fresh install is not quietly turned into a cross-origin API.
//!
//! An admin session token travels in the `Authorization` header rather than a
//! cookie, so no request carries credentials implicitly: allowing an origin lets
//! a page at that origin *send* a token it already holds, which is the same
//! power a `curl` from that machine has. There is deliberately no
//! `Allow-Credentials`, because nothing here wants a browser's ambient
//! identity.

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::AppState;
use crate::config::Settings;

/// How long a browser may reuse one preflight answer.
const MAX_AGE: &str = "600";

/// The methods a panel needs, echoed on a preflight.
const ALLOWED_METHODS: &str = "GET, POST, PATCH, DELETE, OPTIONS";

/// The headers a panel sends, echoed on a preflight.
const ALLOWED_HEADERS: &str = "Authorization, Content-Type, x-api-key, api-key, x-auth-token, anthropic-version, anthropic-beta, x-session-id, session-id, x-conversation-id, conversation-id, conversation_id, x-claude-code-session-id, x-deepseek-harness-session-id";

/// Wraps every route in the origin policy.
///
/// The layer's state is the configured list, which is the whole policy: an
/// empty list installs a layer that only forwards, so the cost of having no
/// policy is one header lookup.
pub fn layer(router: Router<AppState>, settings: &Settings) -> Router<AppState> {
    router.layer(axum::middleware::from_fn_with_state(
        settings.cors_origins.clone(),
        policy,
    ))
}

/// Answers the preflight and stamps the origin on every other answer.
async fn policy(State(origins): State<Vec<String>>, request: Request, next: Next) -> Response {
    if origins.is_empty() {
        return next.run(request).await;
    }
    // The header value is already validated by the parser, so it is reused
    // rather than re-parsed; an origin that is not valid UTF-8 cannot match a
    // configured one anyway.
    let allowed = request
        .headers()
        .get(header::ORIGIN)
        .filter(|value| value.to_str().is_ok_and(|text| accepts(&origins, text)))
        .cloned();
    if request.method() == Method::OPTIONS {
        // The routes declare no OPTIONS handler, so a preflight that reached
        // them would be a 405 — and a browser that gets a 405 never sends the
        // real request. Answering it here is what makes the page work at all.
        return preflight(allowed.as_ref());
    }
    let mut response = next.run(request).await;
    if let Some(origin) = allowed {
        stamp(&mut response, &origin);
    }
    response
}

/// Whether one of the configured entries covers this origin.
///
/// An entry is compared on the whole `scheme://host[:port]`, lowercased and
/// without a trailing slash, because that is what a browser sends and what an
/// operator copies out of the address bar. `*` covers any origin; it echoes the
/// caller's own rather than the literal star, which keeps the answer valid for
/// the clients that reject a wildcard.
fn accepts(origins: &[String], origin: &str) -> bool {
    if origins.iter().any(|entry| entry == "*") {
        return true;
    }
    origins
        .iter()
        .any(|entry| normalise(entry) == normalise(origin))
}

/// The comparable form of an origin.
fn normalise(origin: &str) -> String {
    origin.trim_end_matches('/').to_ascii_lowercase()
}

/// The answer a preflight gets.
fn preflight(allowed: Option<&HeaderValue>) -> Response {
    let mut response = StatusCode::NO_CONTENT.into_response();
    let headers = response.headers_mut();
    if let Some(origin) = allowed {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.clone());
    }
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(ALLOWED_METHODS),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(ALLOWED_HEADERS),
    );
    headers.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static(MAX_AGE),
    );
    headers.insert(header::VARY, HeaderValue::from_static("Origin"));
    response
}

/// Puts the policy on one answer.
fn stamp(response: &mut Response, origin: &HeaderValue) {
    let headers = response.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.clone());
    // Without this a shared cache could serve one origin's answer to another.
    headers.insert(header::VARY, HeaderValue::from_static("Origin"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_matches_the_browser_form() {
        let origins = vec!["http://localhost:5173".to_owned()];
        assert!(accepts(&origins, "http://localhost:5173"));
    }

    #[test]
    fn a_trailing_slash_does_not_matter() {
        let origins = vec!["http://localhost:5173/".to_owned()];
        assert!(accepts(&origins, "http://localhost:5173"));
        let origins = vec!["http://localhost:5173".to_owned()];
        assert!(accepts(&origins, "http://localhost:5173/"));
    }

    #[test]
    fn the_scheme_and_the_port_are_part_of_the_origin() {
        let origins = vec!["http://localhost:5173".to_owned()];
        assert!(!accepts(&origins, "https://localhost:5173"));
        assert!(!accepts(&origins, "http://localhost:5174"));
        assert!(!accepts(&origins, "http://evil.example"));
    }

    #[test]
    fn a_star_covers_any_origin() {
        let origins = vec!["*".to_owned()];
        assert!(accepts(&origins, "http://anything.example"));
    }

    #[test]
    fn an_empty_list_covers_nothing() {
        assert!(!accepts(&[], "http://localhost:5173"));
    }
}
