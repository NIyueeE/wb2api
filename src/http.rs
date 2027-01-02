//! The shared HTTP client and the JSON helpers every upstream call uses.
//!
//! One `reqwest::Client` serves the whole process: connection pooling, TLS
//! configuration and DNS resolution are expensive to set up per request, and a
//! per-account client would multiply them by the size of the pool.

use std::sync::LazyLock;
use std::time::Duration;

use crate::error::{Error, Result};

/// The default timeout for a single upstream request.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// How much of an upstream error body is kept in a message.
const DETAIL_LIMIT: usize = 600;
/// How much of a `WWW-Authenticate` challenge is kept.
const CHALLENGE_LIMIT: usize = 160;

/// A thin wrapper over [`reqwest::Client`] that carries the gateway's defaults.
#[derive(Debug, Clone)]
pub struct HttpClient {
    inner: reqwest::Client,
}

/// The process-wide client shared by non-streaming upstream calls.
///
/// Built once so refresh, catalogue, welfare and credit traffic reuse pooled
/// connections instead of paying a TLS handshake per pass or per retry.
static SHARED: LazyLock<HttpClient> = LazyLock::new(|| HttpClient::new().unwrap_or_default());

impl Default for HttpClient {
    /// The client used when [`HttpClient::new`] cannot initialise the TLS stack.
    ///
    /// Only the gateway's timeouts are dropped in that case. This is the same
    /// fallback [`crate::upstream::WorkBuddyChannel`] already takes, so a broken
    /// TLS stack degrades identically wherever a client is built.
    fn default() -> Self {
        Self {
            inner: reqwest::Client::new(),
        }
    }
}

impl HttpClient {
    /// The client shared by the whole process.
    ///
    /// Chat streaming keeps its own client: its read timeout is much longer
    /// than this client's 30-second default. Everything else can share one
    /// pool, which is what keeps a 401 retry, a catalogue refresh and a
    /// welfare call from each opening a fresh connection.
    #[must_use]
    pub fn shared() -> Self {
        SHARED.clone()
    }

    /// Builds a client with rustls and the gateway's timeouts.
    ///
    /// # Errors
    ///
    /// Returns an error when the TLS stack cannot be initialised.
    pub fn new() -> Result<Self> {
        let inner = reqwest::Client::builder()
            .use_rustls_tls()
            .timeout(DEFAULT_TIMEOUT)
            .connect_timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self { inner })
    }

    /// The inner client, for callers that need a request builder.
    #[must_use]
    pub fn inner(&self) -> &reqwest::Client {
        &self.inner
    }

    /// Sends a GET and decodes the JSON body.
    ///
    /// # Errors
    ///
    /// Returns an error when the request fails, the status is not success, or
    /// the body is not JSON.
    pub async fn get_json(
        &self,
        url: &str,
        headers: &[(String, String)],
    ) -> Result<serde_json::Value> {
        let mut request = self.inner.get(url);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        let response = request.send().await?;
        let status = response.status();
        let challenge = auth_challenge(response.headers());
        let body = response.text().await?;
        decode_json(status.as_u16(), challenge.as_deref(), &body)
    }

    /// Sends a POST with a JSON or empty body and decodes the JSON response.
    ///
    /// # Errors
    ///
    /// Returns an error when the request fails, the status is not success, or
    /// the body is not JSON.
    pub async fn post_json(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: Option<&[u8]>,
    ) -> Result<serde_json::Value> {
        let mut request = self.inner.post(url);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        if let Some(body) = body {
            request = request.body(body.to_vec());
        }
        let response = request.send().await?;
        let status = response.status();
        let challenge = auth_challenge(response.headers());
        let text = response.text().await?;
        decode_json(status.as_u16(), challenge.as_deref(), &text)
    }
}

/// Decodes a response body, turning a non-success status into [`Error::Upstream`].
fn decode_json(status: u16, challenge: Option<&str>, body: &str) -> Result<serde_json::Value> {
    if !(200..300).contains(&status) {
        return Err(Error::Upstream {
            status,
            detail: compose_error_detail(challenge, body),
        });
    }
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(value) => Ok(value),
        Err(err) => Err(Error::Upstream {
            status,
            detail: format!("{err} (body: {})", truncate(body)),
        }),
    }
}

/// The `WWW-Authenticate` header of a response, whitespace-collapsed.
///
/// The China upstream's gateway (APISIX) refuses a dead access token with an
/// HTML page and puts the reason only in this header (`Bearer realm="copilot",
/// error="invalid_token"`). Dropping response headers makes a dead credential
/// look like an anonymous proxy page, so the challenge travels with the error
/// detail instead.
pub(crate) fn auth_challenge(headers: &reqwest::header::HeaderMap) -> Option<String> {
    let value = headers
        .get(reqwest::header::WWW_AUTHENTICATE)?
        .to_str()
        .ok()?;
    let collapsed = value.split_whitespace().collect::<Vec<_>>().join(" ");
    (!collapsed.is_empty()).then(|| collapsed.chars().take(CHALLENGE_LIMIT).collect())
}

/// Joins an error body with the response's `WWW-Authenticate` challenge.
///
/// The body stays first so a caller that recognises an upstream JSON envelope
/// can still parse it from the front; the challenge is bounded and always kept.
pub(crate) fn compose_error_detail(challenge: Option<&str>, body: &str) -> String {
    let body = truncate(body);
    let Some(challenge) = challenge else {
        return body;
    };
    let suffix = format!(" [www-authenticate: {challenge}]");
    let room = DETAIL_LIMIT.saturating_sub(suffix.chars().count());
    let body: String = body.chars().take(room).collect();
    format!("{body}{suffix}")
}

/// Trims a response body so an error message stays readable.
fn truncate(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.chars().count() <= DETAIL_LIMIT {
        return trimmed.to_owned();
    }
    trimmed.chars().take(DETAIL_LIMIT).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_success_body_is_decoded() {
        let value = decode_json(200, None, r#"{"code":0}"#).unwrap_or(serde_json::Value::Null);
        assert_eq!(value["code"], 0);
    }

    #[test]
    fn an_error_body_is_not_decoded() {
        assert!(decode_json(200, None, "<html>nope</html>").is_err());
    }

    #[test]
    fn an_error_status_keeps_the_body_as_detail() {
        let err = decode_json(429, None, "too many requests").err();
        assert!(matches!(err, Some(Error::Upstream { status: 429, .. })));
        assert!(err.is_some_and(|e| e.to_string().contains("too many requests")));
    }

    #[test]
    fn a_non_json_body_is_reported_as_upstream() {
        let err = decode_json(200, None, "<html>nope</html>").err();
        assert!(matches!(err, Some(Error::Upstream { status: 200, .. })));
    }

    #[test]
    fn long_bodies_are_truncated() {
        let long = "x".repeat(5000);
        assert_eq!(truncate(&long).chars().count(), DETAIL_LIMIT);
    }

    #[test]
    fn a_401_challenge_travels_with_the_error_detail() {
        let challenge = r#"Bearer realm="copilot", error="invalid_token""#;
        let err = decode_json(
            401,
            Some(challenge),
            "<html><title>401 Authorization Required</title></html>",
        )
        .err()
        .unwrap_or_else(|| panic!("a 401 must be an error"));
        let Error::Upstream { detail, .. } = &err else {
            panic!("expected an upstream error, got {err}");
        };
        assert!(detail.contains("invalid_token"), "{detail}");
        assert!(detail.contains("<html>"), "{detail}");
    }

    #[test]
    fn a_json_body_stays_at_the_front_of_a_challenged_error() {
        let detail = compose_error_detail(
            Some(r#"Bearer realm="copilot", error="invalid_token""#),
            r#"{"code":12153,"msg":"invalid_grant"}"#,
        );
        assert!(detail.starts_with('{'), "{detail}");
        assert!(detail.contains("invalid_token"), "{detail}");
        assert!(detail.chars().count() <= DETAIL_LIMIT, "{detail}");
    }
}
