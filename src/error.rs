//! The error type every fallible path returns, and the mappings that turn it
//! into an OpenAI-shaped or Anthropic-shaped error body.

use std::fmt;

/// Every failure the gateway can report.
///
/// The variants carry the two things a client needs: an HTTP status and a
/// human-readable detail. [`Error::openai_type`] and [`Error::anthropic_type`]
/// map onto the respective error vocabularies so a caller never has to match on
/// the variant just to pick a `type` string.
#[derive(Debug)]
pub enum Error {
    /// No account in the pool can serve the request right now.
    NoAccount(String),
    /// The upstream answered with a non-success status.
    Upstream {
        /// HTTP status the upstream returned.
        status: u16,
        /// Response body (truncated by the caller).
        detail: String,
    },
    /// The upstream stream broke mid-body.
    UpstreamStream(String),
    /// The account's access token is no longer usable.
    TokenExpired(String),
    /// Every usable account is out of redeemable credits.
    InsufficientCredit(String),
    /// The upstream is rate limiting this realm or account.
    RateLimited {
        /// Seconds the caller should wait before retrying.
        wait: u64,
        /// Operator-facing explanation.
        message: String,
    },
    /// The gateway host itself has no working network path.
    LocalNetwork(String),
    /// The client sent something the gateway refuses to forward.
    BadRequest(String),
    /// The account store could not be read or written.
    Store(String),
    /// A filesystem or socket error.
    Io(std::io::Error),
    /// A JSON encoding or decoding error.
    Json(serde_json::Error),
    /// An HTTP client error.
    Http(reqwest::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAccount(detail) => write!(f, "no usable account: {detail}"),
            Self::Upstream { status, detail } => {
                write!(f, "upstream HTTP {status}: {detail}")
            }
            Self::UpstreamStream(detail) => write!(f, "upstream stream failed: {detail}"),
            Self::TokenExpired(detail) => write!(f, "token expired: {detail}"),
            Self::InsufficientCredit(detail) => write!(f, "insufficient credits: {detail}"),
            Self::RateLimited { message, .. } => write!(f, "{message}"),
            Self::LocalNetwork(detail) => write!(f, "local network unavailable: {detail}"),
            Self::BadRequest(detail) => write!(f, "bad request: {detail}"),
            Self::Store(detail) => write!(f, "account store error: {detail}"),
            Self::Io(err) => write!(f, "io error: {err}"),
            Self::Json(err) => write!(f, "json error: {err}"),
            Self::Http(err) => write!(f, "http error: {err}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Json(err) => Some(err),
            Self::Http(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<serde_json::Error> for Error {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err)
    }
}

impl From<reqwest::Error> for Error {
    fn from(err: reqwest::Error) -> Self {
        Self::Http(err)
    }
}

/// Shorthand for `Result<T, Error>`.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// The HTTP status a client should see.
    #[must_use]
    pub fn status_code(&self) -> u16 {
        match self {
            Self::NoAccount(_) | Self::LocalNetwork(_) => 503,
            Self::Upstream { status, .. } => *status,
            Self::UpstreamStream(_) => 502,
            Self::TokenExpired(_) => 401,
            Self::InsufficientCredit(_) => 402,
            Self::RateLimited { .. } => 429,
            Self::BadRequest(_) => 400,
            Self::Store(_) | Self::Io(_) | Self::Json(_) | Self::Http(_) => 500,
        }
    }

    /// The `type` string of an OpenAI-style error object.
    #[must_use]
    pub fn openai_type(&self) -> &'static str {
        match self {
            Self::Upstream { .. } | Self::UpstreamStream(_) => "upstream_error",
            Self::InsufficientCredit(_) => "insufficient_quota",
            Self::RateLimited { .. } => "rate_limit_error",
            Self::TokenExpired(_) | Self::BadRequest(_) => "invalid_request_error",
            Self::NoAccount(_)
            | Self::LocalNetwork(_)
            | Self::Store(_)
            | Self::Io(_)
            | Self::Json(_)
            | Self::Http(_) => "server_error",
        }
    }

    /// The `type` string of an Anthropic-style error object.
    #[must_use]
    pub fn anthropic_type(&self) -> &'static str {
        match self {
            Self::BadRequest(_) => "invalid_request_error",
            Self::TokenExpired(_) => "authentication_error",
            Self::NoAccount(_) => "overloaded_error",
            Self::InsufficientCredit(_) | Self::RateLimited { .. } => "rate_limit_error",
            // A pass-through upstream status should read like the same status
            // from Anthropic, rather than every 4xx becoming `api_error`.
            Self::Upstream { status, .. } => match *status {
                400 | 422 => "invalid_request_error",
                401 => "authentication_error",
                403 => "permission_error",
                404 => "not_found_error",
                429 => "rate_limit_error",
                503 | 529 => "overloaded_error",
                _ => "api_error",
            },
            Self::LocalNetwork(_)
            | Self::UpstreamStream(_)
            | Self::Store(_)
            | Self::Io(_)
            | Self::Json(_)
            | Self::Http(_) => "api_error",
        }
    }

    /// The `Retry-After` value in seconds, when the error is a rate limit.
    #[must_use]
    pub fn retry_after(&self) -> Option<u64> {
        match self {
            Self::RateLimited { wait, .. } => Some(*wait),
            _ => None,
        }
    }

    /// An OpenAI-shaped error body.
    #[must_use]
    pub fn to_openai_body(&self) -> serde_json::Value {
        let code = match self {
            Self::InsufficientCredit(_) => {
                serde_json::Value::String("insufficient_quota".to_owned())
            }
            _ => serde_json::Value::Null,
        };
        serde_json::json!({
            "error": {
                "message": self.to_string(),
                "type": self.openai_type(),
                "code": code,
            }
        })
    }

    /// An Anthropic-shaped error body.
    #[must_use]
    pub fn to_anthropic_body(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "error",
            "error": {
                "type": self.anthropic_type(),
                "message": self.to_string(),
            }
        })
    }

    /// A compact, single-line description for account state.
    ///
    /// A proxy or edge can answer with an HTML page; storing that verbatim puts
    /// a whole document in the account listing. An HTML `Upstream` error is
    /// reduced to its status, unless the response's `WWW-Authenticate`
    /// challenge names the token as invalid — that is the difference between a
    /// dead credential and an anonymous proxy page. Everything else keeps the
    /// normal display text trimmed to a readable length.
    #[must_use]
    pub fn summary(&self) -> String {
        match self {
            Self::Upstream { status, detail } if detail.trim_start().starts_with('<') => {
                let lower = detail.to_ascii_lowercase();
                if lower.contains("invalid_token") || lower.contains("invalid-token") {
                    format!("upstream HTTP {status} (invalid_token)")
                } else {
                    format!("upstream HTTP {status} (HTML error page)")
                }
            }
            other => other.to_string().chars().take(200).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anthropic_error_types_follow_the_upstream_status() {
        let upstream = |status| Error::Upstream {
            status,
            detail: String::new(),
        };
        assert_eq!(upstream(400).anthropic_type(), "invalid_request_error");
        assert_eq!(upstream(401).anthropic_type(), "authentication_error");
        assert_eq!(upstream(403).anthropic_type(), "permission_error");
        assert_eq!(upstream(404).anthropic_type(), "not_found_error");
        assert_eq!(upstream(429).anthropic_type(), "rate_limit_error");
        assert_eq!(upstream(529).anthropic_type(), "overloaded_error");
        assert_eq!(upstream(500).anthropic_type(), "api_error");
    }

    #[test]
    fn out_of_credit_is_an_account_scoped_402() {
        let err = Error::InsufficientCredit("no balance".to_owned());
        assert_eq!(err.status_code(), 402);
        assert_eq!(err.openai_type(), "insufficient_quota");
        assert_eq!(err.anthropic_type(), "rate_limit_error");
        let body = err.to_openai_body();
        assert_eq!(body["error"]["type"], "insufficient_quota");
        assert_eq!(body["error"]["code"], "insufficient_quota");
    }

    #[test]
    fn an_html_upstream_error_is_summarized_without_the_document() {
        let err = Error::Upstream {
            status: 401,
            detail: "<html><body>401 Unauthorized</body></html>".to_owned(),
        };
        assert_eq!(err.summary(), "upstream HTTP 401 (HTML error page)");
        let json = Error::Upstream {
            status: 401,
            detail: r#"{"code":401}"#.to_owned(),
        };
        assert!(json.summary().contains(r#"{"code":401}"#));
    }

    #[test]
    fn a_summary_keeps_the_invalid_token_verdict() {
        let named = Error::Upstream {
            status: 401,
            detail: r#"<html>401</html> [www-authenticate: Bearer realm="copilot", error="invalid_token"]"#
                .to_owned(),
        };
        assert_eq!(named.summary(), "upstream HTTP 401 (invalid_token)");
        let plain = Error::Upstream {
            status: 401,
            detail: "<html>401</html> [www-authenticate: Basic realm=\"staging\"]".to_owned(),
        };
        assert_eq!(plain.summary(), "upstream HTTP 401 (HTML error page)");
    }
}
