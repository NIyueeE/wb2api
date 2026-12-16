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
//! (`WB_ADMIN_KEYS`), which is deliberately a separate set from the API keys.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use super::ApiJson;
use super::AppState;
use crate::account::Account;
use crate::auth::LoginStatus;
use crate::error::Result;
use crate::pool::{AccountPool, PoolMode};
use crate::realm::Realm;
use crate::welfare::WelfareRunner;

/// Serialises admin password changes across concurrent requests.
static PASSWORD_CHANGE_LOCK: std::sync::LazyLock<tokio::sync::Mutex<()>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));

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
    /// Dispatch preference; a higher number is preferred.
    pub priority: Option<i32>,
}

/// The body of `PATCH /admin/pool`.
#[derive(Debug, Default, Deserialize)]
pub struct PoolPatch {
    /// `manual` or `auto`.
    pub mode: Option<String>,
    /// Clear every conversation binding after applying the mode.
    #[serde(rename = "clearAffinity", alias = "clear_affinity", default)]
    pub clear_affinity: Option<bool>,
    /// Lift the 30-minute hold installed by a restriction wave.
    #[serde(
        rename = "clearRestrictionHold",
        alias = "clear_restriction_hold",
        default
    )]
    pub clear_restriction_hold: Option<bool>,
}

/// The bounds a priority is clamped to.
///
/// Wide enough to express "never use this unless nothing else is free" and
/// "always prefer this one", narrow enough that the field stays a preference
/// rather than a second enable flag.
const PRIORITY_MIN: i32 = -100;
const PRIORITY_MAX: i32 = 100;

/// The body of `POST /admin/welfare`.
#[derive(Debug, Default, Deserialize)]
pub struct WelfareRequest {
    /// Only this account; defaults to every task-enabled China account.
    pub uid: Option<String>,
    /// Whether to claim the rewards; defaults to `true`.
    pub claim: Option<bool>,
    /// The routines to run, comma-separated; defaults to the whole cycle.
    pub routine: Option<String>,
}

impl WelfareRequest {
    /// The plan this body asks for.
    ///
    /// An unknown routine name is an error rather than a fallback to the whole
    /// cycle: a caller that typed `chekin` wants the check-in, and silently
    /// running all six routines would spend its welfare on the wrong thing.
    fn plan(&self) -> Result<crate::welfare::WelfarePlan> {
        let claim = self.claim.unwrap_or(true);
        let Some(text) = self.routine.as_deref() else {
            return Ok(crate::welfare::WelfarePlan::full(claim));
        };
        let mut routines = Vec::new();
        for name in text.split(',') {
            if name.trim().is_empty() {
                continue;
            }
            let Some(routine) = crate::welfare::Routine::parse(name) else {
                return Err(crate::error::Error::BadRequest(format!(
                    "unknown welfare routine {:?}: expected one of {}",
                    name.trim(),
                    crate::welfare::Routine::names().join(", ")
                )));
            };
            if !routines.contains(&routine) {
                routines.push(routine);
            }
        }
        Ok(crate::welfare::WelfarePlan::subset(claim, routines))
    }
}

/// The body of `POST /admin/session`.
#[derive(Debug, Default, Deserialize)]
pub struct SessionRequest {
    /// The admin password.
    pub password: Option<String>,
}

/// The body of `POST /admin/password`.
#[derive(Debug, Default, Deserialize)]
pub struct PasswordChangeRequest {
    /// The password in use.
    pub current: Option<String>,
    /// The password to move to.
    pub new: Option<String>,
}

/// `GET /admin/config`: the operator-facing settings this process resolved.
///
/// Counts replace key values — an operator needs to know whether the gateway is
/// open, not what the secrets are. Internal paces and limits are intentionally
/// omitted: they are not knobs and listing them would invite tuning them as if
/// they were.
pub async fn config(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let settings = &state.settings;
    Json(serde_json::json!({
        "bind": settings.bind_address(),
        "accountsDir": settings.accounts_dir.display().to_string(),
        "accounts": state.pool.list().map_or(0, |list| list.len()),
        "apiKeys": settings.api_keys.len(),
        "adminKeys": settings.admin_keys.len(),
        "corsOrigins": settings.cors_origins.clone(),
        "maxConcurrentChat": settings.max_concurrent_chat,
        "poolMode": state.pool.mode().as_str(),
        "welfareEnabled": settings.welfare_enabled,
    }))
    .into_response()
}

/// `GET /admin/pool`: the current selection mode and effective account order.
pub async fn pool_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let ranking = match state.pool.ranking() {
        Ok(ranking) => ranking,
        Err(err) => return Json(serde_json::json!({"error": err.to_string()})).into_response(),
    };
    Json(serde_json::json!({
        "mode": state.pool.mode().as_str(),
        "modes": ["manual", "auto"],
        "sessionBindings": state.pool.affinity_sessions(),
        "restrictionHoldSecs": state
            .pool
            .restriction_hold_remaining()
            .map(|wait| wait.as_secs()),
        "accounts": ranking,
    }))
    .into_response()
}

/// `PATCH /admin/pool`: switch selection mode or clear conversation bindings.
///
/// A mode change applies to the running process only; the next start uses
/// `WB_POOL_MODE` or `config.json`'s `pool_mode`. Switching modes also clears
/// bindings so the new policy is not diluted by old conversations; an operator
/// can clear bindings without changing mode with `clearAffinity`.
pub async fn patch_pool(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(patch): ApiJson<PoolPatch>,
) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let wants_clear = patch.clear_affinity.unwrap_or(false);
    let wants_clear_hold = patch.clear_restriction_hold.unwrap_or(false);
    if patch.mode.is_none() && !wants_clear && !wants_clear_hold {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "provide mode (manual or auto), clearAffinity or clearRestrictionHold"
            })),
        )
            .into_response();
    }
    let before = state.pool.affinity_sessions();
    let mut changed = false;
    if let Some(raw) = patch.mode.as_deref() {
        let Some(mode) = PoolMode::parse(raw) else {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": format!("unknown pool mode {raw:?}: expected manual or auto")
                })),
            )
                .into_response();
        };
        match state.pool.set_mode(mode) {
            Ok(did_change) => changed = did_change,
            Err(err) => {
                return Json(serde_json::json!({"error": err.to_string()})).into_response();
            }
        }
    }
    if wants_clear && let Err(err) = state.pool.clear_affinity() {
        return Json(serde_json::json!({"error": err.to_string()})).into_response();
    }
    let hold_cleared = wants_clear_hold && state.pool.clear_restriction_hold();
    let cleared = if changed || wants_clear { before } else { 0 };
    let mode = state.pool.mode();
    if changed || cleared > 0 || hold_cleared {
        tracing::info!(
            "an operator set the pool mode to {}, cleared {cleared} binding(s) and cleared the restriction hold: {hold_cleared}",
            mode.as_str()
        );
    }
    Json(serde_json::json!({
        "mode": mode.as_str(),
        "changed": changed,
        "affinityCleared": cleared,
        "restrictionHoldCleared": hold_cleared,
        "restrictionHoldSecs": state
            .pool
            .restriction_hold_remaining()
            .map(|wait| wait.as_secs()),
        "sessionBindings": state.pool.affinity_sessions(),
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
    ApiJson(payload): ApiJson<serde_json::Value>,
) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    if !payload.is_object() {
        return Json(serde_json::json!({"error": "body must be a JSON object"})).into_response();
    }
    if payload
        .get("accessToken")
        .and_then(serde_json::Value::as_str)
        .is_some_and(crate::credits::is_api_key)
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "static API keys (ck_/pt_) are not supported; sign in with the device-code flow"
            })),
        )
            .into_response();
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
            tracing::info!("an operator imported the account {uid}");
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
    ApiJson(patch): ApiJson<AccountPatch>,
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
        if let Some(priority) = patch.priority {
            account.priority = priority.clamp(PRIORITY_MIN, PRIORITY_MAX);
        }
    });
    match outcome {
        Ok(()) => match find(&state.pool, &uid) {
            Some(account) => {
                tracing::info!("an operator updated the account {uid}");
                Json(summary(&account)).into_response()
            }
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
        Ok(()) => {
            tracing::info!("an operator retired the account {uid}");
            StatusCode::NO_CONTENT.into_response()
        }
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
    let Some(account) = find(&state.pool, &uid) else {
        return Json(serde_json::json!({"error": format!("no account with uid {uid}")}))
            .into_response();
    };
    match state
        .auth
        .refresh_for(&state.pool, &uid, &account.access_token)
        .await
    {
        Ok(account) => {
            tracing::info!("an operator refreshed the token of {uid}");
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
            // the shared refresh helper persists the flag, so the listing and
            // the dispatcher both see it.
            let expired = find(&state.pool, &uid).is_some_and(|stored| stored.token_expired);
            tracing::warn!("the token refresh of {uid} failed: {err}");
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
    for account in targets {
        let uid = account.uid.clone();
        let ok = state
            .auth
            .refresh_for(&state.pool, &uid, &account.access_token)
            .await
            .is_ok();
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
    ApiJson(body): ApiJson<LoginRequest>,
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
/// swallows its own errors. `routine` narrows the cycle to the named routines,
/// which is how an operator re-runs the check-in alone after a partial failure
/// instead of the whole sequence.
pub async fn welfare(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<WelfareRequest>,
) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let plan = match body.plan() {
        Ok(plan) => plan,
        Err(err) => {
            return Json(serde_json::json!({"error": err.to_string()})).into_response();
        }
    };
    if let Some(wait) = state.pool.restriction_hold_remaining() {
        return Json(serde_json::json!({
            "error": format!(
                "upstream account restriction hold is active for another {}s; dispatch is paused to avoid a cross-account wave",
                wait.as_secs().max(1)
            )
        }))
        .into_response();
    }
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

    let _cycle = crate::welfare::RUN_LOCK.lock().await;
    let mut results = Vec::with_capacity(targets.len());
    for (index, account) in targets.into_iter().enumerate() {
        if index > 0 {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        results.push(run_one(&state.pool, &state.welfare, account, &plan).await);
    }
    Json(serde_json::json!({
        "data": results,
        "routines": plan
            .routines
            .iter()
            .map(crate::welfare::Routine::name)
            .collect::<Vec<_>>(),
    }))
    .into_response()
}

/// Runs one account's cycle through the shared path and shapes the answer.
async fn run_one(
    pool: &AccountPool,
    runner: &WelfareRunner,
    account: Account,
    plan: &crate::welfare::WelfarePlan,
) -> serde_json::Value {
    let outcome = crate::welfare::run_account(pool, runner, account, plan).await;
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

/// Whether the request may manage the gateway.
///
/// Two credentials open the admin routes, and the order matters: a live session
/// token always works, and an explicitly configured admin key works when the
/// operator set one. When no key is configured the *only* way in is a session,
/// which is what stops a fresh install from starting wide open — the bootstrap
/// password is the door until someone sets `WB_ADMIN_KEYS`.
///
/// Public because every `/admin/*` route goes through it, whichever module it
/// lives in.
#[must_use]
pub fn authorized(headers: &HeaderMap, state: &AppState) -> bool {
    if let Some(token) = super::bearer(headers)
        && state.sessions.valid(token)
    {
        return true;
    }
    let keys = &state.settings.admin_keys;
    if keys.is_empty() {
        return false;
    }
    super::bearer(headers).is_some_and(|token| {
        keys.iter()
            .any(|key| crate::password::constant_time_eq(token.as_bytes(), key.as_bytes()))
    })
}

/// The 401 the admin routes answer with.
#[must_use]
pub fn deny() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({
            "error": "missing or invalid admin credential",
            "hint": "sign in with POST /admin/session, or set WB_ADMIN_KEYS",
        })),
    )
        .into_response()
}

/// `POST /admin/session`: exchange the admin password for a session token.
///
/// The token goes in the `Authorization` header of every later admin call,
/// never in a query string: a URL is logged by browsers, by `Referer` and by
/// every proxy in the path. The derivation runs on a blocking thread, because
/// 600,000 PBKDF2 iterations must not occupy an async worker.
pub async fn session_start(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<SessionRequest>,
) -> Response {
    if let Err(wait) = state.login_limiter.record() {
        return too_many_attempts(wait);
    }
    let Some(password) = body.password.filter(|value| !value.is_empty()) else {
        return deny();
    };
    // Clone the record and drop the lock before the derivation, so a password
    // change on another connection is never blocked behind 600,000 iterations.
    let record = match state.password.lock() {
        Ok(record) => record.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    };
    let candidate = password.clone();
    let probe = record.clone();
    let ok = match tokio::task::spawn_blocking(move || probe.verify(&candidate)).await {
        Ok(ok) => ok,
        Err(err) => {
            tracing::warn!("the password check could not run: {err}");
            false
        }
    };
    if !ok {
        return deny();
    }
    state.login_limiter.clear();
    let token = state.sessions.issue();
    // A sign-in is the one event an operator wants in the record even when
    // nothing else happens: it says who held the keys and when.
    tracing::info!("an admin session was opened");
    Json(serde_json::json!({
        "token": token,
        "expiresInSecs": state.settings.session_ttl.as_secs(),
        "mustChange": record.is_bootstrap(),
    }))
    .into_response()
}

/// `GET /admin/session`: whether the presented token still works.
pub async fn session_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(token) = super::bearer(&headers) else {
        return deny();
    };
    match state.sessions.expires_in(token) {
        Some(left) => Json(serde_json::json!({
            "valid": true,
            "expiresInSecs": left.as_secs(),
        }))
        .into_response(),
        None => deny(),
    }
}

/// `DELETE /admin/session`: sign this session out.
pub async fn session_revoke(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(token) = super::bearer(&headers) else {
        return deny();
    };
    let revoked = state.sessions.revoke(token);
    Json(serde_json::json!({"ok": revoked})).into_response()
}

/// `POST /admin/password`: replace the admin password.
///
/// The current password is required even for a caller holding an admin key:
/// changing the door should need the key that is already in it. Every session is
/// revoked afterwards, so a token issued before the change cannot outlive it.
pub async fn password_change(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<PasswordChangeRequest>,
) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let current = body.current.unwrap_or_default();
    let new = body.new.unwrap_or_default();
    // Serialise password changes at the async level, then run the expensive
    // derivation on a blocking thread. Holding the password mutex during
    // 600,000 PBKDF2 iterations would block every other use of the record.
    let _guard = PASSWORD_CHANGE_LOCK.lock().await;
    let record = match state.password.lock() {
        Ok(record) => record.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    };
    let outcome = match tokio::task::spawn_blocking(move || {
        let mut candidate = record;
        let result = candidate.change(&current, &new);
        (candidate, result)
    })
    .await
    {
        Ok((candidate, Ok(()))) => {
            if let Ok(mut record) = state.password.lock() {
                *record = candidate;
            }
            Ok(())
        }
        Ok((_, Err(err))) => Err(err),
        Err(err) => {
            tracing::warn!("the password change could not run: {err}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"error": "the password change could not run"})),
            )
                .into_response();
        }
    };
    match outcome {
        Ok(()) => {
            // A change that cannot be written to disk is still a change for this
            // process, and the next start would mint a new bootstrap password —
            // so say so rather than letting an operator discover it later.
            let persisted = {
                let record = match state.password.lock() {
                    Ok(record) => record,
                    Err(poisoned) => poisoned.into_inner(),
                };
                record
                    .save(&state.settings.accounts_dir)
                    .map_err(|err| err.to_string())
            };
            state.sessions.revoke_all();
            match persisted {
                Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
                Err(err) => Json(serde_json::json!({
                    "ok": true,
                    "warning": format!("the new password could not be written to disk: {err}"),
                }))
                .into_response(),
            }
        }
        Err(err) => {
            let status = if err == crate::password::PasswordError::WrongCurrent {
                StatusCode::UNAUTHORIZED
            } else {
                StatusCode::BAD_REQUEST
            };
            (status, Json(serde_json::json!({"error": err.to_string()}))).into_response()
        }
    }
}

/// The 429 a spent login budget answers with.
fn too_many_attempts(wait: std::time::Duration) -> Response {
    let seconds = wait.as_secs().max(1);
    let mut response = (
        StatusCode::TOO_MANY_REQUESTS,
        Json(serde_json::json!({
            "error": format!("too many login attempts, please wait {seconds}s"),
            "retryAfterSecs": seconds,
        })),
    )
        .into_response();
    if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
        response
            .headers_mut()
            .insert(axum::http::header::RETRY_AFTER, value);
    }
    response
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
        "priority": account.priority,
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
