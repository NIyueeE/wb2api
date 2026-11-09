//! The admin routes: everything an operator used to need a terminal for.
//!
//! The gateway is a long-running service, so account management is HTTP rather
//! than a one-shot command: a login is started here and polled here, the account
//! list is read here, a token is refreshed here, and a welfare cycle is triggered
//! here. Every mutation goes through the [`AccountPool`], which is the live
//! in-memory store the dispatcher and the scheduler already read — so a change
//! made here is visible to the next request without a restart.
//!
//! These routes are the sensitive half of the surface: they can add an account,
//! retire one, and spend its welfare. They therefore take their own key set
//! ([`Settings::admin_key_set`]), which falls back to the API keys when
//! `WB_ADMIN_KEYS` is unset.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use super::AppState;
use crate::account::Account;
use crate::auth::LoginStatus;
use crate::error::Result;
use crate::pool::AccountPool;
use crate::realm::Realm;
use crate::welfare::WelfareRunner;

/// The body of `POST /admin/login`.
#[derive(Debug, Default, Deserialize)]
pub struct LoginRequest {
    /// The region to sign in to; defaults to `cn`.
    pub realm: Option<String>,
    /// The platform string the upstream records; defaults to `CLI`.
    pub platform: Option<String>,
}

/// The body of `PATCH /admin/accounts/{uid}`.
#[derive(Debug, Default, Deserialize)]
pub struct AccountPatch {
    /// Whether API dispatch may use this account.
    pub enabled: Option<bool>,
    /// Whether the welfare cycle may touch this account.
    #[serde(rename = "tasksEnabled")]
    pub tasks_enabled: Option<bool>,
}

/// The body of `POST /admin/welfare`.
#[derive(Debug, Default, Deserialize)]
pub struct WelfareRequest {
    /// Only this account; defaults to every task-enabled China account.
    pub uid: Option<String>,
    /// Whether to claim the rewards; defaults to `true`.
    pub claim: Option<bool>,
}

/// `GET /admin/config`: the settings this process resolved.
///
/// The keys are reported as counts only — an operator needs to know whether the
/// gateway is open, not what the secrets are.
pub async fn config(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let settings = &state.settings;
    Json(serde_json::json!({
        "bind": settings.bind_address(),
        "accountsDir": settings.accounts_dir.display().to_string(),
        "apiKeys": settings.api_keys.len(),
        "adminKeys": settings.admin_key_set().len(),
        "maxConcurrentChat": settings.max_concurrent_chat,
        "accountSlotWaitSecs": settings.account_slot_wait.as_secs(),
        "modelsCacheTtlSecs": settings.models_cache_ttl.as_secs(),
        "welfare": {
            "enabled": settings.welfare_enabled,
            "gapSecs": settings.welfare_gap.as_secs_f64(),
            "checkinHours": settings.scheduler.checkin_hours,
            "travelHours": settings.scheduler.travel_hours,
            "keepaliveHours": settings.scheduler.keepalive_hours,
            "catHours": settings.scheduler.cat_hours,
        },
        "accounts": state.pool.list().map_or(0, |list| list.len()),
    }))
    .into_response()
}

/// `GET /admin/accounts`: every stored account with its live state.
///
/// The answer is built from [`summary`], never from the credential itself: a
/// listing has to be safe to log, to cache and to hand to a browser.
pub async fn accounts(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    match list(&state.pool) {
        Ok(list) => Json(serde_json::json!({
            "data": list.iter().map(summary).collect::<Vec<_>>()
        }))
        .into_response(),
        Err(err) => Json(serde_json::json!({"error": err.to_string()})).into_response(),
    }
}

/// `POST /admin/accounts`: import one credential into the live pool.
///
/// The body is the on-disk camelCase shape, so a file exported from the desktop
/// client can be posted as-is. The account is written to disk and added to the
/// pool the dispatcher reads, which is what makes it hot.
pub async fn import_account(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    if !payload.is_object() {
        return Json(serde_json::json!({"error": "body must be a JSON object"})).into_response();
    }
    let account = Account::from_json(&payload);
    if account.uid.is_empty() {
        return Json(serde_json::json!({
            "error": "no uid: the credential needs one, or an access token to read it from"
        }))
        .into_response();
    }
    let uid = account.uid.clone();
    match state.pool.upsert(account) {
        Ok(()) => {
            let stored =
                find(&state.pool, &uid).map_or(serde_json::Value::Null, |entry| summary(&entry));
            (StatusCode::CREATED, Json(stored)).into_response()
        }
        Err(err) => Json(serde_json::json!({"error": err.to_string()})).into_response(),
    }
}

/// `PATCH /admin/accounts/{uid}`: enable or disable one account in place.
pub async fn patch_account(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uid): Path<String>,
    Json(patch): Json<AccountPatch>,
) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let outcome = state.pool.update(&uid, |account| {
        if let Some(enabled) = patch.enabled {
            account.enabled = enabled;
        }
        if let Some(tasks) = patch.tasks_enabled {
            account.tasks_enabled = tasks;
        }
    });
    match outcome {
        Ok(()) => match find(&state.pool, &uid) {
            Some(account) => Json(summary(&account)).into_response(),
            None => Json(serde_json::json!({"error": "the account vanished"})).into_response(),
        },
        Err(err) => Json(serde_json::json!({"error": err.to_string()})).into_response(),
    }
}

/// `DELETE /admin/accounts/{uid}`: retire one account and delete its file.
pub async fn delete_account(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uid): Path<String>,
) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    match state.pool.remove(&uid) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => Json(serde_json::json!({"error": err.to_string()})).into_response(),
    }
}

/// `POST /admin/accounts/{uid}/refresh`: rotate one account's tokens now.
pub async fn refresh_account(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uid): Path<String>,
) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let Some(mut account) = find(&state.pool, &uid) else {
        return Json(serde_json::json!({"error": format!("no account with uid {uid}")}))
            .into_response();
    };
    match state.auth.refresh(&mut account).await {
        Ok(()) => {
            let _ = state.pool.update(&uid, |stored| {
                *stored = account.clone();
            });
            Json(serde_json::json!({
                "ok": true,
                "uid": uid,
                "expiresAt": account.expires_at,
                "ready": account.is_ready(),
            }))
            .into_response()
        }
        Err(err) => {
            // A dead credential is a fact about the account, not a failed call:
            // persist the flag so the listing and the dispatcher both see it.
            let expired = account.token_expired;
            let _ = state.pool.update(&uid, |stored| {
                stored.token_expired = expired;
            });
            Json(serde_json::json!({
                "ok": false,
                "uid": uid,
                "error": err.to_string(),
                "tokenExpired": expired,
            }))
            .into_response()
        }
    }
}

/// `POST /admin/accounts/refresh`: rotate every account that needs it.
pub async fn refresh_accounts(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let targets: Vec<Account> = list(&state.pool)
        .unwrap_or_default()
        .into_iter()
        .filter(Account::needs_refresh)
        .collect();
    let mut results = Vec::with_capacity(targets.len());
    for mut account in targets {
        let uid = account.uid.clone();
        let ok = state.auth.refresh(&mut account).await.is_ok();
        let _ = state.pool.update(&uid, |stored| {
            *stored = account.clone();
        });
        results.push(serde_json::json!({"uid": uid, "ok": ok}));
    }
    Json(serde_json::json!({"data": results})).into_response()
}

/// `POST /admin/login`: start a device-code login.
///
/// The answer carries the URL a human has to open; the state is what
/// `GET /admin/login/{state}` then polls. Nothing is stored until the browser
/// approves, so a started-and-abandoned login leaves the pool untouched.
pub async fn login_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<LoginRequest>,
) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let realm = Realm::parse(body.realm.as_deref().unwrap_or("cn"));
    let platform = body.platform.as_deref().unwrap_or("CLI");
    match state.auth.start(realm, platform).await {
        Ok(login) => Json(serde_json::json!({
            "state": login.state,
            "authUrl": login.auth_url,
            "realm": realm.as_str(),
            "platform": login.platform,
        }))
        .into_response(),
        Err(err) => Json(serde_json::json!({"error": err.to_string()})).into_response(),
    }
}

/// `GET /admin/login/{state}`: the state of one login.
///
/// `completed` carries the stored account, so a client can show who signed in
/// without a second call.
pub async fn login_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(state_id): Path<String>,
) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    match state.auth.poll(&state_id).await {
        Ok(LoginStatus::Pending) => Json(serde_json::json!({"status": "pending"})).into_response(),
        Ok(LoginStatus::Expired) => Json(serde_json::json!({"status": "expired"})).into_response(),
        Ok(LoginStatus::Failed(reason)) => {
            Json(serde_json::json!({"status": "failed", "reason": reason})).into_response()
        }
        Ok(LoginStatus::Completed(account)) => {
            let uid = account.uid.clone();
            let stored = match state.pool.upsert(*account) {
                Ok(()) => find(&state.pool, &uid).map(|entry| summary(&entry)),
                Err(err) => {
                    return Json(serde_json::json!({
                        "status": "failed",
                        "reason": format!("the login succeeded but could not be stored: {err}"),
                    }))
                    .into_response();
                }
            };
            Json(serde_json::json!({"status": "completed", "account": stored})).into_response()
        }
        Err(err) => {
            Json(serde_json::json!({"status": "failed", "reason": err.to_string()})).into_response()
        }
    }
}

/// `DELETE /admin/login/{state}`: abandon a login that was started by mistake.
pub async fn login_cancel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(state_id): Path<String>,
) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let cancelled = state.auth.cancel(&state_id);
    Json(serde_json::json!({"cancelled": cancelled})).into_response()
}

/// `POST /admin/welfare`: run one cycle now, without waiting for the window.
///
/// With no `uid` this walks every task-enabled China account, staggered, exactly
/// as the background scheduler does — including the part where each routine
/// swallows its own errors.
pub async fn welfare(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<WelfareRequest>,
) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let claim = body.claim.unwrap_or(true);
    let targets: Vec<Account> = match body.uid.as_deref() {
        Some(uid) => match find(&state.pool, uid) {
            Some(account) => vec![account],
            None => {
                return Json(serde_json::json!({
                    "error": format!("no account with uid {uid}")
                }))
                .into_response();
            }
        },
        None => list(&state.pool)
            .unwrap_or_default()
            .into_iter()
            .filter(|account| account.realm_enum() == Realm::Cn && account.tasks_enabled)
            .collect(),
    };
    if targets.is_empty() {
        return Json(serde_json::json!({
            "data": [],
            "note": "no task-enabled China accounts — start a login first",
        }))
        .into_response();
    }

    let mut results = Vec::with_capacity(targets.len());
    for account in targets {
        results.push(run_one(&state.pool, &state.welfare, account, claim).await);
    }
    Json(serde_json::json!({"data": results})).into_response()
}

/// Runs one account's cycle through the shared path and shapes the answer.
async fn run_one(
    pool: &AccountPool,
    runner: &WelfareRunner,
    account: Account,
    claim: bool,
) -> serde_json::Value {
    let outcome = crate::welfare::run_account(pool, runner, account, claim).await;
    let mut body = serde_json::json!({
        "uid": outcome.uid,
        "ok": outcome.ok,
        "earnedCredit": outcome.earned_credit,
        "logs": outcome.logs,
    });
    if let Some(reason) = &outcome.error {
        body["error"] = serde_json::Value::String(reason.clone());
    }
    body
}

/// Whether the request carries an accepted admin key.
fn authorized(headers: &HeaderMap, state: &AppState) -> bool {
    super::authorized_with(headers, state.settings.admin_key_set())
}

/// The 401 the admin routes answer with.
fn deny() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({
            "error": "missing or invalid admin key",
            "hint": "set WB_ADMIN_KEYS, or reuse the API key when it is the only one",
        })),
    )
        .into_response()
}

/// Every account in the pool.
fn list(pool: &AccountPool) -> Result<Vec<Account>> {
    pool.list()
}

/// One account by uid.
fn find(pool: &AccountPool, uid: &str) -> Option<Account> {
    pool.store().ok()?.get(uid).cloned()
}

/// The client-facing shape of one account.
///
/// Tokens are never included: a listing has to be safe to log and to hand to a
/// browser. The state column is the account's own explanation of why it cannot
/// serve, which is the part an operator actually acts on.
fn summary(account: &Account) -> serde_json::Value {
    serde_json::json!({
        "uid": account.uid,
        "nickname": account.nickname,
        "realm": account.realm,
        "product": account.product,
        "enabled": account.enabled,
        "tasksEnabled": account.tasks_enabled,
        "ready": account.is_ready(),
        "state": if account.is_ready() {
            "ready".to_owned()
        } else {
            account.unavailable_reason()
        },
        "expiresAt": account.expires_at,
        "lastCheckin": account.last_checkin,
        "lastActivityReport": account.last_activity_report,
        "lastError": account.last_error,
        "source": account.source,
    })
}
