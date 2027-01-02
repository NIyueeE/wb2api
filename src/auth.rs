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
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use crate::account::{Account, jwt_exp, jwt_uid};
use crate::error::{Error, Result};
use crate::http::HttpClient;
use crate::pool::AccountPool;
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
/// How many login states may be pending at once.
const MAX_PENDING_LOGINS: usize = 64;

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
    /// The account a re-login is meant to reconnect, when one was named.
    ///
    /// The browser flow proves an account rather than a uid, so a completed
    /// login is only accepted when this account matches what was named. `None`
    /// is an ordinary "add an account" login, which accepts any account.
    pub expected_uid: Option<String>,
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
    /// The browser approved a different account than the one being reconnected.
    Mismatch,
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
    pub async fn start(
        &self,
        realm: Realm,
        platform: &str,
        expected_uid: Option<String>,
    ) -> Result<PendingLogin> {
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
        let lower_url = auth_url.trim_start().to_ascii_lowercase();
        if !(lower_url.starts_with("http://") || lower_url.starts_with("https://"))
            || auth_url.chars().any(char::is_control)
        {
            return Err(Error::Upstream {
                status: 200,
                detail: "auth/state returned an unsupported authUrl scheme".to_owned(),
            });
        }
        let login = PendingLogin {
            state,
            auth_url,
            realm,
            platform: platform.to_owned(),
            expected_uid,
            started_at: Instant::now(),
        };
        if let Ok(mut pending) = self.pending.lock() {
            pending.retain(|_, entry| entry.started_at.elapsed() < LOGIN_TTL);
            while pending.len() >= MAX_PENDING_LOGINS
                && let Some(oldest) = pending
                    .iter()
                    .min_by_key(|(_, entry)| entry.started_at)
                    .map(|(state, _)| state.clone())
            {
                pending.remove(&oldest);
            }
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
                tracing::debug!("login poll error: {err}");
                return Ok(poll_error_status(&err));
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
        if !login_matches(login.expected_uid.as_deref(), &uid) {
            self.cancel(state);
            return Ok(LoginStatus::Mismatch);
        }
        let nickname = self.fetch_nickname(&login, &token).await;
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
        if crate::credits::is_api_key(&account.access_token) {
            return Err(Error::TokenExpired(
                "static API keys (ck_/pt_) cannot be refreshed; sign in again".to_owned(),
            ));
        }
        if account.refresh_token.is_empty() {
            account.note_login_expired("no refresh token — sign in again");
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
                if refresh_refused(&err) {
                    let reason = refresh_refusal_reason(&err);
                    account.note_login_expired(&reason);
                    return Err(Error::TokenExpired(reason));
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
            let summary = envelope_summary(&payload);
            let detail = if summary.is_empty() {
                "refresh returned no token".to_owned()
            } else {
                format!("refresh returned no token ({summary})")
            };
            if !refresh_answer_is_refusal(&payload) {
                // A token-less 200 with no explicit error code is not evidence
                // the credential is dead; keep the account in service until the
                // access token actually expires.
                return Err(Error::Upstream {
                    status: 200,
                    detail,
                });
            }
            let reason = format!("login expired — {detail}");
            account.note_login_expired(&reason);
            return Err(Error::TokenExpired(reason));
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
        account.note_refreshed();
        Ok(())
    }

    /// Refreshes one stored account under its per-account lock.
    ///
    /// The upstream rotates the refresh token on every success, so two
    /// concurrent refreshes with the same old token would consume it twice and
    /// leave one caller holding a dead credential. `observed_access_token` is
    /// the token the caller's attempt used: if the stored token has already
    /// changed, another caller refreshed (or re-logged in) and the latest
    /// account is returned without spending another request.
    ///
    /// Only the fields a refresh changes are written back, so a concurrent
    /// operator edit (disable, priority, tasks) or a welfare timestamp is not
    /// reverted. A long `restrictedUntil` window is preserved as well, and a
    /// failure cooldown recorded while the refresh was in flight survives the
    /// writeback of the pre-refresh snapshot.
    ///
    /// # Errors
    ///
    /// Returns an error when the account is unknown, the upstream refuses the
    /// refresh, or the persistence of the new token fails.
    pub async fn refresh_for(
        &self,
        pool: &AccountPool,
        uid: &str,
        observed_access_token: &str,
    ) -> Result<Account> {
        let lock = refresh_lock(uid);
        let _guard = lock.lock().await;
        let refresh_started = crate::throttle::now_secs_f64();
        let mut latest = pool
            .store()?
            .get(uid)
            .cloned()
            .ok_or_else(|| Error::Store(format!("no account with uid {uid}")))?;
        if !observed_access_token.is_empty() && latest.access_token != observed_access_token {
            tracing::debug!("the token of {uid} changed while this request was in flight");
            return Ok(latest);
        }
        match self.refresh(&mut latest).await {
            Ok(()) => {
                let mut persisted = Ok(());
                for attempt in 1..=3u8 {
                    persisted = pool.update(uid, |stored| {
                        // A re-login/import may have rotated the credential while
                        // this refresh was in flight. Only this caller's observed
                        // token may be replaced; otherwise the old pair would
                        // clobber the newer one and strand the account.
                        if stored.access_token == observed_access_token {
                            stored.copy_refreshed_state(&latest, refresh_started);
                        }
                    });
                    if persisted.is_ok() {
                        break;
                    }
                    if attempt < 3 {
                        tokio::time::sleep(Duration::from_millis(50 * u64::from(attempt))).await;
                    }
                }
                if let Err(err) = persisted {
                    // The upstream has already rotated: the old refresh token is
                    // consumed. A later retry with it would look like a dead
                    // login, so say plainly that the pair was lost.
                    tracing::error!(
                        "the rotated credential of {uid} could not be saved; its previous refresh token is already consumed upstream: {err}"
                    );
                    return Err(err);
                }
                Ok(pool.store()?.get(uid).cloned().unwrap_or(latest))
            }
            Err(err) => {
                if latest.token_expired
                    && let Err(update_err) = pool.update(uid, |stored| {
                        if stored.access_token == observed_access_token {
                            stored.token_expired = true;
                            stored.last_error.clone_from(&latest.last_error);
                        }
                    })
                {
                    tracing::warn!("cannot persist the expired token state of {uid}: {update_err}");
                }
                Err(err)
            }
        }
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
        self.pending.lock().map_or_default(|mut pending| {
            pending.retain(|_, entry| entry.started_at.elapsed() < LOGIN_TTL);
            pending.values().cloned().collect()
        })
    }

    /// The account a pending login is reconnecting, when it is a re-login.
    #[must_use]
    pub fn expected_uid(&self, state: &str) -> Option<String> {
        self.pending
            .lock()
            .ok()?
            .get(state)
            .and_then(|login| login.expected_uid.clone())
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

/// Whether a refresh failure is the upstream refusing the credential itself.
///
/// A proxy or gateway in front of the refresh endpoint can answer a 401 HTML
/// page. Treating every string containing "401" as a dead credential would mark
/// a healthy account as expired; only a 401 whose body is the upstream's JSON
/// envelope is taken as the credential being refused, plus a 401 whose
/// `WWW-Authenticate` challenge names the token as invalid (APISIX writes
/// `error="invalid_token"` in the header and serves an HTML page).
fn refresh_refused(err: &Error) -> bool {
    let Error::Upstream {
        status: 401,
        detail,
    } = err
    else {
        return false;
    };
    let lower = detail.to_ascii_lowercase();
    detail.trim_start().starts_with('{')
        || lower.contains("invalid_token")
        || lower.contains("invalid-token")
}

/// A compact, operator-readable reason for a refused refresh.
///
/// The upstream's own message is kept when it sent a JSON envelope (for example
/// `code 12153: ...invalid_grant: Invalid refresh token`), and a gateway's
/// `WWW-Authenticate` challenge is used when the answer was an HTML page. The
/// reason lands in `lastError`, so the panel explains *why* a login expired.
fn refresh_refusal_reason(err: &Error) -> String {
    let Error::Upstream { status, detail } = err else {
        return format!("login expired — {err}");
    };
    match detail_refusal_reason(detail) {
        Some(reason) => format!("login expired — refresh refused (HTTP {status}): {reason}"),
        None => format!("login expired — refresh refused (HTTP {status})"),
    }
}

/// Reads the reason out of a refusal detail: an upstream JSON envelope or the
/// gateway's `WWW-Authenticate` challenge appended by the HTTP client.
fn detail_refusal_reason(detail: &str) -> Option<String> {
    let body = detail
        .split(" [www-authenticate: ")
        .next()
        .unwrap_or(detail);
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body.trim()) {
        let summary = envelope_summary(&value);
        if !summary.is_empty() {
            return Some(summary);
        }
    }
    let (_, challenge) = detail.split_once("[www-authenticate: ")?;
    let challenge = challenge.trim_end_matches(']').trim();
    (!challenge.is_empty()).then(|| challenge.chars().take(160).collect())
}

/// A compact description of an upstream error envelope's code and message.
fn envelope_summary(payload: &serde_json::Value) -> String {
    let code = payload.get("code").and_then(serde_json::Value::as_i64);
    let msg = json_str(payload, "msg");
    match (code, msg.is_empty()) {
        (Some(code), false) => format!("code {code}: {msg}"),
        (Some(code), true) => format!("code {code}"),
        (None, false) => msg,
        (None, true) => String::new(),
    }
}

/// Whether a token-less `200` refresh answer is an explicit refusal.
///
/// The upstream wraps business errors in a JSON envelope with a non-zero
/// `code`; a bare 200 with neither token nor error code (a captive portal or a
/// misconfigured proxy) is not the upstream saying the credential is dead, so
/// it stays a transient failure and the access token keeps working until its
/// own expiry.
fn refresh_answer_is_refusal(payload: &serde_json::Value) -> bool {
    let code = payload.get("code").and_then(|value| {
        value.as_i64().or_else(|| {
            value
                .as_str()
                .and_then(|text| text.trim().parse::<i64>().ok())
        })
    });
    if code.is_none_or(|code| code == 0) {
        return false;
    }
    // A token-less 200 is not the normal auth-refusal shape (the refresh
    // endpoint answers a dead token with a JSON 401). Mark the credential dead
    // only when the answer names an auth failure; a transient envelope such as
    // a server-busy code must not latch the account as login-expired.
    let msg = json_str(payload, "msg").to_ascii_lowercase();
    matches!(code, Some(401 | 12153))
        || [
            "invalid_grant",
            "invalid_token",
            "invalid-token",
            "token expired",
            "refresh token",
            "refresh_token",
            "unauthorized",
            "revoked",
            "登录已过期",
            "凭证已失效",
            "凭证失效",
        ]
        .iter()
        .any(|marker| msg.contains(marker))
}

/// Whether a completed login may be committed to the account that started it.
///
/// An ordinary login names no account and accepts whoever approved the browser
/// prompt. A re-login names one: approving with a different account must not
/// replace the target or silently add a second account under a re-login label.
fn login_matches(expected: Option<&str>, uid: &str) -> bool {
    expected.is_none_or(|expected| expected == uid)
}

/// The status a failed poll request means for the login.
///
/// A transport failure (`Error::Http`) is not a refusal: the browser may still
/// be working, so the next poll gets another chance. A hard answer — an upstream
/// HTTP or parse failure, or a local failure — is reported now instead of
/// hiding behind the ten-minute login window.
fn poll_error_status(err: &Error) -> LoginStatus {
    match err {
        Error::Http(_) => LoginStatus::Pending,
        other => LoginStatus::Failed(format!("login poll failed: {other}")),
    }
}

/// The per-account refresh locks shared by every caller in the process.
///
/// The gateway creates several `AuthFlow` instances (chat, scheduler, admin,
/// credits); a lock living on one of them would not serialise the others.
static REFRESH_LOCKS: LazyLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The refresh lock of one account.
fn refresh_lock(uid: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut locks = REFRESH_LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    locks
        .entry(uid.to_owned())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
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
    fn a_refresh_failure_is_dead_for_a_json_401_or_invalid_token_challenge() {
        assert!(refresh_refused(&Error::Upstream {
            status: 401,
            detail: r#"{"code":401,"msg":"token expired"}"#.to_owned(),
        }));
        assert!(
            refresh_refused(&Error::Upstream {
                status: 401,
                detail: r#"<html>401</html> [www-authenticate: Bearer realm="copilot", error="invalid_token"]"#
                    .to_owned(),
            }),
            "a gateway challenge naming the token is evidence the credential is dead"
        );
        assert!(!refresh_refused(&Error::Upstream {
            status: 401,
            detail: "<html><body>401 Unauthorized</body></html>".to_owned(),
        }));
        assert!(!refresh_refused(&Error::Upstream {
            status: 401,
            detail: r#"<html>401</html> [www-authenticate: Basic realm="staging"]"#.to_owned(),
        }));
        assert!(!refresh_refused(&Error::Upstream {
            status: 502,
            detail: r#"{"code":401}"#.to_owned(),
        }));
        assert!(!refresh_refused(&Error::LocalNetwork(
            "no route".to_owned()
        )));
    }

    #[test]
    fn string_fields_fall_back_to_empty() {
        let value = serde_json::json!({"msg": "nope", "count": 3});
        assert_eq!(json_str(&value, "msg"), "nope");
        assert_eq!(json_str(&value, "count"), "");
        assert_eq!(json_str(&value, "absent"), "");
    }

    #[test]
    fn a_refused_refresh_keeps_the_upstream_reason() {
        let json = Error::Upstream {
            status: 401,
            detail: r#"{"code":12153,"msg":"12153:refresh token failed:400 Bad Request: invalid_grant: Invalid refresh token"}"#
                .to_owned(),
        };
        let reason = refresh_refusal_reason(&json);
        assert!(reason.contains("login expired"), "{reason}");
        assert!(reason.contains("code 12153"), "{reason}");
        assert!(reason.contains("invalid_grant"), "{reason}");

        let challenge = Error::Upstream {
            status: 401,
            detail: r#"<html>401</html> [www-authenticate: Bearer realm="copilot", error="invalid_token"]"#
                .to_owned(),
        };
        let reason = refresh_refusal_reason(&challenge);
        assert!(reason.contains("invalid_token"), "{reason}");
        assert!(!reason.contains("<html>"), "{reason}");
    }

    #[test]
    fn a_token_less_error_envelope_reports_its_code_and_message() {
        let summary = envelope_summary(&serde_json::json!({"code": 500, "msg": "busy"}));
        assert_eq!(summary, "code 500: busy");
        assert_eq!(
            envelope_summary(&serde_json::json!({"code": 12153})),
            "code 12153"
        );
        assert_eq!(envelope_summary(&serde_json::json!({})), "");
    }

    #[test]
    fn a_relogin_only_accepts_the_account_that_started_it() {
        assert!(
            login_matches(None, "u1"),
            "an add-account login accepts any uid"
        );
        assert!(login_matches(Some("u1"), "u1"));
        assert!(!login_matches(Some("u1"), "u2"));
    }

    #[test]
    fn a_token_less_refresh_answer_is_dead_only_for_an_auth_shaped_error() {
        assert!(refresh_answer_is_refusal(&serde_json::json!({
            "code": 401,
            "msg": "token expired"
        })));
        assert!(refresh_answer_is_refusal(&serde_json::json!({
            "code": 12153,
            "msg": "12153:refresh token failed:400 Bad Request: invalid_grant"
        })));
        assert!(refresh_answer_is_refusal(&serde_json::json!({
            "code": "12153",
            "msg": "refresh token revoked"
        })));
        assert!(!refresh_answer_is_refusal(&serde_json::json!({
            "code": 0,
            "msg": ""
        })));
        assert!(
            !refresh_answer_is_refusal(&serde_json::json!({
                "code": 500,
                "msg": "server busy"
            })),
            "a transient error envelope must not latch the account as dead"
        );
        assert!(!refresh_answer_is_refusal(
            &serde_json::json!({"msg": "gateway"})
        ));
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
            expected_uid: None,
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

    #[test]
    fn a_hard_poll_failure_is_reported_instead_of_pending() {
        let refused = Error::Upstream {
            status: 502,
            detail: "bad gateway".to_owned(),
        };
        match poll_error_status(&refused) {
            LoginStatus::Failed(reason) => {
                assert!(reason.contains("502"), "{reason}");
                assert!(reason.contains("bad gateway"), "{reason}");
            }
            other => panic!("expected a failure, got {other:?}"),
        }
        // Local failures are not a dropped connection either.
        let local = Error::Store("the login table is poisoned".to_owned());
        assert!(matches!(poll_error_status(&local), LoginStatus::Failed(_)));
    }

    #[tokio::test]
    async fn a_transport_error_keeps_the_login_pending() {
        let Ok(client) = reqwest::Client::builder().use_rustls_tls().build() else {
            return;
        };
        let err = client
            .get("not a url")
            .send()
            .await
            .err()
            .unwrap_or_else(|| panic!("an invalid URL must fail before any request"));
        assert!(
            matches!(poll_error_status(&Error::Http(err)), LoginStatus::Pending),
            "a transport failure must not end the login polling"
        );
    }

    #[tokio::test]
    async fn a_stale_caller_reuses_a_token_that_was_already_refreshed() {
        let dir = std::env::temp_dir().join(format!("wb2api-auth-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = crate::store::AccountStore::open(&dir).unwrap_or_else(|e| panic!("{e}"));
        store
            .upsert(Account::from_json(&serde_json::json!({
                "uid": "u1",
                "realm": "cn",
                "accessToken": "new-token",
                "refreshToken": "refresh",
            })))
            .unwrap_or_else(|e| panic!("{e}"));
        let pool = crate::pool::AccountPool::new(store);
        let Ok(client) = HttpClient::new() else {
            return;
        };
        let flow = AuthFlow::new(client);
        // The caller's attempt used `old-token`; another caller already stored
        // `new-token`, so no refresh request should be sent.
        let refreshed = flow
            .refresh_for(&pool, "u1", "old-token")
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(refreshed.access_token, "new-token");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
