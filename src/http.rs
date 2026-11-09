//! The shared HTTP client and the JSON helpers every upstream call uses.
//!
//! One `reqwest::Client` serves the whole process: connection pooling, TLS
//! configuration and DNS resolution are expensive to set up per request, and a
//! per-account client would multiply them by the size of the pool.

use std::time::Duration;

use crate::error::{Error, Result};

/// The default timeout for a single upstream request.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// A thin wrapper over [`reqwest::Client`] that carries the gateway's defaults.
#[derive(Debug, Clone)]
pub struct HttpClient {
    inner: reqwest::Client,
}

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
        let body = response.text().await?;
        decode_json(status.as_u16(), &body)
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
        let text = response.text().await?;
        decode_json(status.as_u16(), &text)
    }
}

/// Decodes a response body, turning a non-success status into [`Error::Upstream`].
fn decode_json(status: u16, body: &str) -> Result<serde_json::Value> {
    if !(200..300).contains(&status) {
        return Err(Error::Upstream {
            status,
            detail: truncate(body),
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

/// Trims a response body so an error message stays readable.
fn truncate(body: &str) -> String {
    const LIMIT: usize = 600;
    let trimmed = body.trim();
    if trimmed.chars().count() <= LIMIT {
        return trimmed.to_owned();
    }
    trimmed.chars().take(LIMIT).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_success_body_is_decoded() {
        let value = decode_json(200, r#"{"code":0}"#).unwrap_or(serde_json::Value::Null);
        assert_eq!(value["code"], 0);
    }

    #[test]
    fn an_error_body_is_not_decoded() {
        assert!(decode_json(200, "<html>nope</html>").is_err());
    }

    #[test]
    fn an_error_status_keeps_the_body_as_detail() {
        let err = decode_json(429, "too many requests").err();
        assert!(matches!(err, Some(Error::Upstream { status: 429, .. })));
        assert!(err.is_some_and(|e| e.to_string().contains("too many requests")));
    }

    #[test]
    fn a_non_json_body_is_reported_as_upstream() {
        let err = decode_json(200, "<html>nope</html>").err();
        assert!(matches!(err, Some(Error::Upstream { status: 200, .. })));
    }

    #[test]
    fn long_bodies_are_truncated() {
        let long = "x".repeat(5000);
        assert_eq!(truncate(&long).chars().count(), 600);
    }
}
