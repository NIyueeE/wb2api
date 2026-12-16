//! Device-code account login and token refresh.
//!
//! `WorkBuddy`'s plugin endpoints implement a device flow: the gateway asks for a
//! `state`, the operator opens the returned URL in a browser and approves it,
//! and the same `state` is then polled until a token shows up. There is no
//! local redirect to serve, which is why a headless binary can drive the whole
//! flow from a terminal — and why the admin routes can drive it from a browser
//! instead: [`AuthFlow::start`] hands back the URL, [`AuthFlow::poll`] reports
//! the state of it, and the caller decides who waits.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::account::{Account, jwt_exp, jwt_uid};
use crate::error::{Error, Result};
use crate::http::HttpClient;
use crate::realm::Realm;

/// The endpoint that mints a login `state`.
const AUTH_STATE_PATH: &str = "/v2/plugin/auth/state";
/// The endpoint a poll reads the finished login from.
const AUTH_TOKEN_PATH: &str = "/v2/plugin/auth/token";
/// The endpoint that returns the profile of a finished login.
const LOGIN_ACCOUNT_PATH: &str = "/v2/plugin/login/account";
/// The endpoint that rotates an access token.
const REFRESH_PATH: &str = "/v2/plugin/auth/token/refresh";

/// The upstream code that means "the browser has not finished yet".
const LOGIN_PENDING: i64 = 11217;
/// How long a login `state` stays valid.
const LOGIN_TTL: Duration = Duration::from_secs(600);

/// One in-flight login.
#[derive(Debug, Clone)]
pub struct PendingLogin {
    /// The opaque state the upstream issued.
    pub state: String,
    /// The URL the operator has to open.
    pub auth_url: String,
    /// The region this login targets.
    pub realm: Realm,
    /// The platform string the upstream records.
    pub platform: String,
    /// When the login was started, for the window check.
    pub started_at: Instant,
}

/// The outcome of one poll.
#[derive(Debug, Clone)]
pub enum LoginStatus {
    /// The browser has not finished yet.
    Pending,
    /// The login finished; the caller stores this account.
    Completed(Box<Account>),
    /// The login window expired; start again.
    Expired,
    /// The upstream refused the login.
    Failed(String),
}

/// Drives the device flow and token rotation.
#[derive(Debug)]
pub struct AuthFlow {
    /// The shared HTTP client.
    client: HttpClient,
    /// The logins in flight, keyed by state.
    pending: Mutex<HashMap<String, PendingLogin>>,
}

impl AuthFlow {
    /// Builds a flow over a shared client.
    #[must_use]
    pub fn new(client: HttpClient) -> Self {
        Self {
            client,
            pending: Mutex::new(HashMap::new()),
        }
    }

    /// Starts a login and returns the URL the operator must open.
    ///
    /// # Errors
    ///
    /// Returns an error when the upstream does not answer with a `state` and an
    /// authorization URL.
    pub async fn start(&self, realm: Realm, platform: &str) -> Result<PendingLogin> {
        let url = format!(
            "{}{}?platform={}",
            realm.chat_upstream(),
            AUTH_STATE_PATH,
            urlencode(platform)
        );
        let headers = auth_headers(realm, None);
        let payload = self.client.post_json(&url, &headers, Some(b"{}")).await?;
        let data = payload
            .get("data")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let state = json_str(&data, "state");
        let auth_url = json_str(&data, "authUrl");
        if state.is_empty() || auth_url.is_empty() {
            return Err(Error::Upstream {
                status: 200,
                detail: format!("auth/state returned no state or authUrl: {payload}"),
            });
        }
        let login = PendingLogin {
            state,
            auth_url,
            realm,
            platform: platform.to_owned(),
            started_at: Instant::now(),
        };
        if let Ok(mut pending) = self.pending.lock() {
            pending.insert(login.state.clone(), login.clone());
        }
        Ok(login)
    }

    /// Polls one login.
    ///
    /// A login whose window has passed is reported as [`LoginStatus::Expired`]
    /// and forgotten, so a caller that keeps polling a dead state is told to
    /// start again rather than waiting forever.
    ///
    /// # Errors
    ///
    /// Returns an error when the login table cannot be locked; a login that is
    /// simply not finished yet is reported as [`LoginStatus::Pending`].
    pub async fn poll(&self, state: &str) -> Result<LoginStatus> {
        let login = {
            let pending = self
                .pending
                .lock()
                .map_err(|_| Error::Store("the login table is poisoned".to_owned()))?;
            pending.get(state).cloned()
        };
        let Some(login) = login else {
            return Ok(LoginStatus::Failed(
                "state not recognised — start the login again".to_owned(),
            ));
        };
        if login.started_at.elapsed() >= LOGIN_TTL {
            self.cancel(state);
            return Ok(LoginStatus::Expired);
        }

        let url = format!(
            "{}{}?state={}",
            login.realm.chat_upstream(),
            AUTH_TOKEN_PATH,
            urlencode(state)
        );
        let headers = auth_headers(login.realm, None);
        let payload = match self.client.get_json(&url, &headers).await {
            Ok(payload) => payload,
            Err(err) => {
                // A transport failure is not a refusal: the browser may still be
                // working, so the next poll gets another chance.
                tracing::debug!("login poll error: {err}");
                return Ok(LoginStatus::Pending);
            }
        };
        let code = payload
            .get("code")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(-1);
        if code == LOGIN_PENDING {
            return Ok(LoginStatus::Pending);
        }
        if code != 0 {
            return Ok(LoginStatus::Failed(format!(
                "code={code} msg={}",
                json_str(&payload, "msg")
            )));
        }
        let data = payload
            .get("data")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let token = json_str(&data, "accessToken");
        if token.is_empty() {
            return Ok(LoginStatus::Pending);
        }
        let nickname = self.fetch_nickname(&login, &token).await;
        let uid = json_str(&data, "uid");
        let uid = if uid.is_empty() {
            jwt_uid(&token).unwrap_or_default()
        } else {
            uid
        };
        if uid.is_empty() {
            self.cancel(state);
            return Ok(LoginStatus::Failed(
                "the login returned no account id".to_owned(),
            ));
        }
        let label = nickname
            .clone()
            .unwrap_or_else(|| uid.chars().take(8).collect::<String>());
        let account = Account::from_json(&serde_json::json!({
            "uid": uid,
            "nickname": label,
            "realm": login.realm.to_string(),
            "product": "workbuddy",
            "domain": json_str(&data, "domain"),
            "accessToken": token,
            "refreshToken": json_str(&data, "refreshToken"),
            "expiresAt": crate::account::normalize_expires_at(
                data.get("expiresAt")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0),
            ),
            "source": "oauth",
            "enabled": true,
        }));
        self.cancel(state);
        Ok(LoginStatus::Completed(Box::new(account)))
    }

    /// Reads the nickname of a finished login; a failure is not fatal.
    async fn fetch_nickname(&self, login: &PendingLogin, token: &str) -> Option<String> {
        let url = format!(
            "{}{}?state={}",
            login.realm.chat_upstream(),
            LOGIN_ACCOUNT_PATH,
            urlencode(&login.state)
        );
        let mut headers = auth_headers(login.realm, None);
        headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
        let payload = self.client.get_json(&url, &headers).await.ok()?;
        let nickname = payload
            .get("data")
            .and_then(|data| data.get("nickname"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        nickname.filter(|name| !name.is_empty())
    }

    /// Rotates one account's access token.
    ///
    /// The upstream rotates the refresh token on every success, so the caller
    /// must persist the returned pair. A failure marks the credential dead
    /// rather than parking it: only a fresh login recovers it.
    ///
    /// # Errors
    ///
    /// Returns an error when the upstream refuses the refresh.
    pub async fn refresh(&self, account: &mut Account) -> Result<()> {
        if account.refresh_token.is_empty() {
            account.token_expired = true;
            return Err(Error::TokenExpired(
                "no refresh token — sign in again".to_owned(),
            ));
        }
        let realm = account.realm_enum();
        let url = format!("{}{}", realm.chat_upstream(), REFRESH_PATH);
        let mut headers = auth_headers(realm, None);
        headers.push(("X-Refresh-Token".to_owned(), account.refresh_token.clone()));
        headers.push((
            "X-Auth-Refresh-Source".to_owned(),
            realm.refresh_source().to_owned(),
        ));
        headers.push(("X-User-Id".to_owned(), account.uid.clone()));
        if !account.domain.is_empty() {
            headers.push(("X-Domain".to_owned(), account.domain.clone()));
        }
        let payload = match self.client.post_json(&url, &headers, Some(b"{}")).await {
            Ok(payload) => payload,
            Err(err) => {
                let message = err.to_string();
                if message.contains("401") || message.contains("Unauthorized") {
                    account.token_expired = true;
                    return Err(Error::TokenExpired(
                        "login expired (HTTP 401) — sign in again".to_owned(),
                    ));
                }
                return Err(err);
            }
        };
        // The answer nests the payload one level deeper than the login call.
        let data = payload
            .get("data")
            .and_then(|outer| outer.get("data"))
            .or_else(|| payload.get("data"))
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let token = json_str(&data, "accessToken");
        if token.is_empty() {
            account.token_expired = true;
            return Err(Error::TokenExpired(format!(
                "refresh returned no token ({})",
                json_str(&payload, "msg")
            )));
        }
        account.access_token.clone_from(&token);
        if let Some(rotated) = data.get("refreshToken").and_then(serde_json::Value::as_str)
            && !rotated.is_empty()
        {
            rotated.clone_into(&mut account.refresh_token);
        }
        account.expires_at = crate::account::normalize_expires_at(
            data.get("expiresAt")
                .and_then(serde_json::Value::as_i64)
                .or_else(|| jwt_exp(&token))
                .unwrap_or(0),
        );
        account.token_expired = false;
        account.note_success();
        Ok(())
    }

    /// Drops a login that is no longer wanted.
    pub fn cancel(&self, state: &str) -> bool {
        self.pending
            .lock()
            .is_ok_and(|mut pending| pending.remove(state).is_some())
    }

    /// The logins currently in flight.
    #[must_use]
    pub fn pending(&self) -> Vec<PendingLogin> {
        self.pending
            .lock()
            .map_or_default(|pending| pending.values().cloned().collect())
    }
}

/// Reads a string field, mapping anything else to an empty string.
fn json_str(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The header set the plugin endpoints expect.
fn auth_headers(realm: Realm, token: Option<&str>) -> Vec<(String, String)> {
    let mut headers = vec![
        ("Content-Type".to_owned(), "application/json".to_owned()),
        (
            "Accept".to_owned(),
            "application/json, text/plain, */*".to_owned(),
        ),
        ("X-Requested-With".to_owned(), "XMLHttpRequest".to_owned()),
        ("User-Agent".to_owned(), crate::identity::desktop_ua(realm)),
        ("Origin".to_owned(), realm.origin().to_owned()),
        ("Referer".to_owned(), format!("{}/", realm.origin())),
    ];
    if let Some(token) = token {
        headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
    }
    headers
}

/// Percent-encodes a query value.
fn urlencode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            _ => {
                use std::fmt::Write as _;
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_are_percent_encoded() {
        assert_eq!(urlencode("CLI"), "CLI");
        assert_eq!(urlencode("a b"), "a%20b");
        assert_eq!(urlencode("a/b?c"), "a%2Fb%3Fc");
    }

    #[test]
    fn string_fields_fall_back_to_empty() {
        let value = serde_json::json!({"msg": "nope", "count": 3});
        assert_eq!(json_str(&value, "msg"), "nope");
        assert_eq!(json_str(&value, "count"), "");
        assert_eq!(json_str(&value, "absent"), "");
    }

    #[test]
    fn auth_headers_name_the_region_origin() {
        let headers = auth_headers(Realm::Cn, Some("tok"));
        let get = |name: &str| {
            headers
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("Origin"), Some("https://www.codebuddy.cn"));
        assert_eq!(get("Authorization"), Some("Bearer tok"));
        assert_eq!(get("X-Requested-With"), Some("XMLHttpRequest"));
    }

    #[test]
    fn a_cancelled_login_is_forgotten() {
        let Ok(client) = HttpClient::new() else {
            return;
        };
        let flow = AuthFlow::new(client);
        assert!(!flow.cancel("never-started"));
        assert!(flow.pending().is_empty());
    }

    #[test]
    fn a_login_past_its_window_reports_expired() {
        let Ok(client) = HttpClient::new() else {
            return;
        };
        let flow = AuthFlow::new(client);
        let stale = PendingLogin {
            state: "stale".to_owned(),
            auth_url: "https://example.invalid/authorize?state=stale".to_owned(),
            realm: Realm::Cn,
            platform: "CLI".to_owned(),
            started_at: Instant::now()
                .checked_sub(LOGIN_TTL + Duration::from_secs(1))
                .unwrap_or_else(Instant::now),
        };
        {
            let mut pending = flow.pending.lock().unwrap_or_else(|_| unreachable!());
            pending.insert(stale.state.clone(), stale);
        }
        let runtime = tokio::runtime::Runtime::new().unwrap_or_else(|_| unreachable_runtime());
        let status = runtime.block_on(flow.poll("stale"));
        assert!(matches!(status, Ok(LoginStatus::Expired)), "got {status:?}");
        assert!(
            flow.pending().is_empty(),
            "an expired login must be forgotten"
        );
    }

    /// A runtime for the one async test; building one cannot realistically fail.
    fn unreachable_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Runtime::new().unwrap_or_else(|err| panic!("runtime build failed: {err}"))
    }

    #[test]
    fn polling_an_unknown_state_fails_cleanly() {
        let Ok(client) = HttpClient::new() else {
            return;
        };
        let flow = AuthFlow::new(client);
        let runtime = tokio::runtime::Runtime::new().unwrap_or_else(|_| unreachable_runtime());
        let status = runtime.block_on(flow.poll("bogus"));
        match status {
            Ok(LoginStatus::Failed(reason)) => assert!(reason.contains("state not recognised")),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
}
