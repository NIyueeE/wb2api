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

/// Serialises admin password changes, and the final record check of a login.
///
/// Logins do their expensive verification outside this lock, then re-check the
/// record and issue the session while holding it. A password change holds it
/// while swapping the record and revoking sessions, so the two transitions
/// cannot interleave.
static PASSWORD_CHANGE_LOCK: std::sync::LazyLock<tokio::sync::Mutex<()>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));

/// The body of `POST /admin/login`.
#[derive(Debug, Default, Deserialize)]
pub struct LoginRequest {
    /// The region to sign in to; defaults to `cn`.
    pub realm: Option<String>,
    /// The platform string the upstream records; defaults to `CLI`.
    pub platform: Option<String>,
    /// The account to reconnect; when set, the login only completes for this
    /// uid and a mismatch stores nothing.
    pub uid: Option<String>,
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
    /// Only this account; defaults to every task-enabled China account with
    /// personal welfare.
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

/// The body of `PATCH /admin/settings`.
#[derive(Debug, Default, Deserialize)]
pub struct SettingsPatch {
    /// Advertised models; an empty list advertises everything.
    pub models: Option<Vec<String>>,
    /// `manual` or `auto`.
    #[serde(rename = "poolMode", alias = "pool_mode", default)]
    pub pool_mode: Option<String>,
    /// Whether the daily welfare routines run.
    #[serde(rename = "welfareEnabled", alias = "welfare_enabled", default)]
    pub welfare_enabled: Option<bool>,
}

/// The body of `POST /admin/api-keys`.
#[derive(Debug, Default, Deserialize)]
pub struct ApiKeyCreateRequest {
    /// Operator-facing label; defaults to `API key`.
    pub name: Option<String>,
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
    let static_keys = settings.api_keys.len();
    let managed_keys = state.panel.managed_key_count();
    let api_open = static_keys == 0 && !state.panel.api_keys_managed();
    Json(serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "bind": settings.bind_address(),
        "accountsDir": settings.accounts_dir.display().to_string(),
        "accounts": state.pool.list().map_or(0, |list| list.len()),
        "apiKeys": {
            "open": api_open,
            "static": static_keys,
            "managed": managed_keys,
        },
        "adminKeys": settings.admin_keys.len(),
        "corsOrigins": settings.cors_origins.clone(),
        "maxConcurrentChat": settings.max_concurrent_chat,
        "poolMode": state.pool.mode().as_str(),
        "welfareEnabled": settings.welfare_enabled(),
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
        Err(err) => return server_error(err.to_string()),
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

/// `PATCH /admin/pool`: switch selection mode, clear bindings or lift a hold.
///
/// A mode change is saved to the panel settings file and applies immediately;
/// it also clears bindings so the new policy is not diluted by old
/// conversations. `WB_POOL_MODE` and `config.json` seed the mode only until the
/// panel saves one.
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
        return bad_request("provide mode (manual or auto), clearAffinity or clearRestrictionHold");
    }
    let before = state.pool.affinity_sessions();
    let mut changed = false;
    if let Some(raw) = patch.mode.as_deref() {
        let Some(mode) = PoolMode::parse(raw) else {
            return bad_request(format!(
                "unknown pool mode {raw:?}: expected manual or auto"
            ));
        };
        let _settings_write = state.settings_writes.lock().await;
        if let Err(err) = state.panel.set_pool_mode(mode) {
            return server_error(format!("cannot save the pool mode: {err}"));
        }
        match state.pool.set_mode(mode) {
            Ok(did_change) => changed = did_change,
            Err(err) => {
                return server_error(format!("the pool mode was saved but did not apply: {err}"));
            }
        }
    }
    if wants_clear && let Err(err) = state.pool.clear_affinity() {
        return server_error(err.to_string());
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
            "data": list
                .iter()
                .map(|account| summary(account, &state.throttles, &state.quotas))
                .collect::<Vec<_>>()
        }))
        .into_response(),
        Err(err) => server_error(err.to_string()),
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
        return bad_request("body must be a JSON object");
    }
    if payload
        .get("accessToken")
        .and_then(serde_json::Value::as_str)
        .is_some_and(crate::credits::is_api_key)
    {
        return bad_request(
            "static API keys (ck_/pt_) are not supported; sign in with the device-code flow",
        );
    }
    let mut account = Account::from_json(&payload);
    if account.uid.is_empty() {
        return bad_request("no uid: the credential needs one, or an access token to read it from");
    }
    // An import is a fresh credential, like a re-login: local failure state
    // that travelled in the exported copy must not re-latch the account before
    // the upstream has a chance to accept it. A restriction window is an
    // upstream fact and is kept.
    account.token_expired = false;
    account.cooldown_until = 0.0;
    account.cooldown_set_at = 0.0;
    account.last_error.clear();
    let uid = account.uid.clone();
    match state.pool.upsert(account) {
        Ok(()) => {
            let stored = find(&state.pool, &uid).map_or(serde_json::Value::Null, |entry| {
                summary(&entry, &state.throttles, &state.quotas)
            });
            tracing::info!("an operator imported the account {uid}");
            (StatusCode::CREATED, Json(stored)).into_response()
        }
        Err(err) => server_error(err.to_string()),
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
    if find(&state.pool, &uid).is_none() {
        return not_found(format!("no account with uid {uid}"));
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
                Json(summary(&account, &state.throttles, &state.quotas)).into_response()
            }
            None => not_found(format!("no account with uid {uid}")),
        },
        Err(err) => server_error(err.to_string()),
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
    if find(&state.pool, &uid).is_none() {
        return not_found(format!("no account with uid {uid}"));
    }
    match state.pool.remove(&uid) {
        Ok(()) => {
            tracing::info!("an operator retired the account {uid}");
            StatusCode::NO_CONTENT.into_response()
        }
        Err(err) => server_error(err.to_string()),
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
        return not_found(format!("no account with uid {uid}"));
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
///
/// This covers both accounts inside the renew window and credentials the
/// upstream earlier refused: an operator asking to refresh should be able to
/// re-validate a false refusal without a re-login.
pub async fn refresh_accounts(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let targets: Vec<Account> = list(&state.pool)
        .unwrap_or_default()
        .into_iter()
        .filter(Account::refresh_due_for_operator)
        .collect();
    let mut results = Vec::with_capacity(targets.len());
    for (index, account) in targets.into_iter().enumerate() {
        if index > 0 {
            tokio::time::sleep(state.settings.welfare_gap).await;
        }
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
    let expected = body
        .uid
        .as_deref()
        .map(str::trim)
        .filter(|uid| !uid.is_empty())
        .map(str::to_owned);
    if let Some(uid) = expected.as_deref()
        && find(&state.pool, uid).is_none()
    {
        return not_found(format!("no account with uid {uid}"));
    }
    match state.auth.start(realm, platform, expected.clone()).await {
        Ok(login) => Json(serde_json::json!({
            "state": login.state,
            "authUrl": login.auth_url,
            "realm": realm.as_str(),
            "platform": login.platform,
            "uid": expected,
        }))
        .into_response(),
        Err(err) => upstream_error(err.to_string()),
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
    // Read before polling: a successful or mismatched poll forgets the state.
    let expected = state.auth.expected_uid(&state_id);
    match state.auth.poll(&state_id).await {
        Ok(LoginStatus::Pending) => Json(serde_json::json!({"status": "pending"})).into_response(),
        Ok(LoginStatus::Expired) => Json(serde_json::json!({"status": "expired"})).into_response(),
        Ok(LoginStatus::Mismatch) => Json(serde_json::json!({
            "status": "failed",
            "mismatch": true,
            "reason": "the browser approved a different account than the one being reconnected; try again",
        }))
        .into_response(),
        Ok(LoginStatus::Failed(reason)) => {
            Json(serde_json::json!({"status": "failed", "reason": reason})).into_response()
        }
        Ok(LoginStatus::Completed(account)) => {
            let uid = account.uid.clone();
            // A targeted re-login only replaces the account that exists now:
            // the existence check and the write share the store lock, so a
            // concurrent removal cannot be undone by this completion.
            let replaced = if expected.is_some() {
                state.pool.replace_existing(*account)
            } else {
                state.pool.upsert(*account).map(|()| true)
            };
            match replaced {
                Ok(true) => {}
                Ok(false) => {
                    return Json(serde_json::json!({
                        "status": "failed",
                        "reason": format!("the account {uid} was removed before the login completed"),
                    }))
                    .into_response();
                }
                Err(err) => {
                    return Json(serde_json::json!({
                        "status": "failed",
                        "reason": format!("the login succeeded but could not be stored: {err}"),
                    }))
                    .into_response();
                }
            }
            let stored = find(&state.pool, &uid)
                .map(|entry| summary(&entry, &state.throttles, &state.quotas));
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

/// `POST /admin/welfare`: run one cycle now, outside the daily schedule.
///
/// With no `uid` this walks every task-enabled China account with personal
/// welfare, staggered, exactly as the background scheduler does — including the
/// part where each routine swallows its own errors. `routine` narrows the cycle
/// to the named routines, which is how an operator re-runs the check-in alone
/// after a partial failure instead of the whole sequence. Accounts the
/// scheduler would skip (login expired, restricted or cooling) are skipped here
/// too instead of spending upstream requests on refusals; a merely expired
/// token with a refresh token is renewed first, as before.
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
        Err(err) => return bad_request(err.to_string()),
    };
    // Serialise with the scheduler before reading the target snapshots. Taking
    // the account list first would let a run that queued behind another cycle
    // merge its older task ledger back over a claim or scan just recorded.
    let _cycle = crate::welfare::RUN_LOCK.lock().await;
    if let Some(wait) = state.pool.restriction_hold_remaining() {
        let seconds = wait.as_secs().max(1);
        let mut response = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({
                "error": format!(
                    "upstream account restriction hold is active for another {seconds}s; dispatch is paused to avoid a cross-account wave"
                ),
                "retryAfterSecs": seconds,
            })),
        )
            .into_response();
        if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
            response
                .headers_mut()
                .insert(axum::http::header::RETRY_AFTER, value);
        }
        return response;
    }
    let targets: Vec<Account> = match body.uid.as_deref() {
        Some(uid) => match find(&state.pool, uid) {
            Some(account) if !account.has_personal_welfare() => {
                return bad_request(format!(
                    "account {uid} has no personal welfare system (enterprise accounts and static API keys are skipped)"
                ));
            }
            Some(account) if !account.tasks_enabled => {
                return bad_request(format!(
                    "welfare tasks are disabled for account {uid}; enable tasksEnabled first"
                ));
            }
            Some(account) if !account.welfare_run_candidate() => {
                return bad_request(format!(
                    "account {uid} cannot run welfare right now: {}",
                    welfare_refusal_reason(&account)
                ));
            }
            Some(account) => vec![account],
            None => return not_found(format!("no account with uid {uid}")),
        },
        None => list(&state.pool)
            .unwrap_or_default()
            .into_iter()
            .filter(Account::welfare_run_candidate)
            .collect(),
    };
    if targets.is_empty() {
        return Json(serde_json::json!({
            "data": [],
            "note": "no eligible China account with personal welfare — add or sign in one first (login expired, restricted or cooling accounts are skipped)",
        }))
        .into_response();
    }

    let explicit = body.uid.is_some();
    let mut results = Vec::with_capacity(targets.len());
    for (index, account) in targets.into_iter().enumerate() {
        if index > 0 {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        let account = refresh_before_welfare(&state, account).await;
        if !account.task_ready() {
            let reason = welfare_refusal_reason(&account);
            if explicit {
                return bad_request(format!(
                    "account {} cannot run welfare right now: {reason}",
                    account.uid
                ));
            }
            tracing::info!("skipping {} for manual welfare: {reason}", account.uid);
            continue;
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

/// Why an account cannot take part in a manual welfare run, in welfare terms.
///
/// Dispatch-disabled accounts may still run welfare when tasks are enabled, so
/// the dispatch `unavailable_reason` (which says `disabled` first) would point
/// the operator at the wrong switch.
fn welfare_refusal_reason(account: &Account) -> String {
    if account.token_expired {
        return "login expired — sign in again".to_owned();
    }
    if account.access_token.is_empty() {
        return "no access token".to_owned();
    }
    if account.is_expired() {
        return "access token expired and the refresh did not recover it".to_owned();
    }
    if account.restriction_active() {
        let left = account.restricted_until - crate::throttle::now_secs_f64();
        return format!("restricted by upstream for {:.0}s", left.max(0.0));
    }
    if account.cooldown_active() {
        let left = account.cooldown_until - crate::throttle::now_secs_f64();
        return format!("cooling down for {:.0}s", left.max(0.0));
    }
    account.unavailable_reason()
}

/// Refreshes a near-expiry token before a manual welfare cycle.
///
/// The scheduler does the same before every due pass; a manual run bypasses
/// the scheduler, so without this an account whose token is already near or
/// past expiry would fail every routine with 401 instead of refreshing first.
async fn refresh_before_welfare(state: &AppState, mut account: Account) -> Account {
    if account.token_expired
        || !account.needs_refresh()
        || account.refresh_token.is_empty()
        || crate::credits::is_api_key(&account.access_token)
    {
        return account;
    }
    match state
        .auth
        .refresh_for(&state.pool, &account.uid, &account.access_token)
        .await
    {
        Ok(updated) => {
            tracing::info!(
                "refreshed the token of {} before manual welfare",
                account.uid
            );
            account = updated;
        }
        Err(err) => {
            tracing::warn!(
                "the token refresh before manual welfare failed for {}: {err}",
                account.uid
            );
        }
    }
    account
}

/// Runs one account's cycle through the shared path and shapes the answer.
async fn run_one(
    pool: &AccountPool,
    runner: &WelfareRunner,
    account: Account,
    plan: &crate::welfare::WelfarePlan,
) -> serde_json::Value {
    let outcome = crate::welfare::run_account(pool, runner, account, plan).await;
    let names = |routines: &[crate::welfare::Routine]| {
        routines
            .iter()
            .map(crate::welfare::Routine::name)
            .collect::<Vec<_>>()
    };
    let mut body = serde_json::json!({
        "uid": outcome.uid,
        "ok": outcome.ok,
        "completed": names(&outcome.completed),
        "deferred": names(&outcome.deferred),
        "failed": names(&outcome.failed),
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

/// A 400 in the admin error shape.
pub(super) fn bad_request(message: impl Into<String>) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({"error": message.into()})),
    )
        .into_response()
}

/// A 404 in the admin error shape.
pub(super) fn not_found(message: impl Into<String>) -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(serde_json::json!({"error": message.into()})),
    )
        .into_response()
}

/// A 500 in the admin error shape.
pub(super) fn server_error(message: impl Into<String>) -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(serde_json::json!({"error": message.into()})),
    )
        .into_response()
}

/// The admin error shape for a failed upstream call.
fn upstream_error(message: impl Into<String>) -> Response {
    (
        StatusCode::BAD_GATEWAY,
        Json(serde_json::json!({"error": message.into()})),
    )
        .into_response()
}

/// The settings a panel reads and writes.
fn settings_view(state: &AppState) -> serde_json::Value {
    serde_json::json!({
        "models": state.model_list.current(),
        "poolMode": state.pool.mode().as_str(),
        "welfareEnabled": state.settings.welfare_enabled(),
    })
}

/// `GET /admin/settings`: the panel-managed preferences in force.
pub async fn settings_read(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    Json(settings_view(&state)).into_response()
}

/// `PATCH /admin/settings`: update models, pool mode and/or welfare automation.
///
/// All provided fields are validated and persisted in one atomic settings-file
/// write before the running process changes. Changing the pool mode clears
/// conversation bindings, matching `PATCH /admin/pool`.
pub async fn settings_patch(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(patch): ApiJson<SettingsPatch>,
) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    if patch.models.is_none() && patch.pool_mode.is_none() && patch.welfare_enabled.is_none() {
        return bad_request("provide models, poolMode or welfareEnabled");
    }
    let models = match patch.models {
        Some(raw) => {
            let normalized = super::models_config::normalize_models(&raw);
            if normalized.len() > super::models_config::MAX_ENTRIES {
                return bad_request(format!(
                    "at most {} models may be listed",
                    super::models_config::MAX_ENTRIES
                ));
            }
            Some(normalized)
        }
        None => None,
    };
    let pool_mode = match patch.pool_mode.as_deref() {
        Some(raw) => match PoolMode::parse(raw) {
            Some(mode) => Some(mode),
            None => {
                return bad_request(format!(
                    "unknown pool mode {raw:?}: expected manual or auto"
                ));
            }
        },
        None => None,
    };
    // Persist and apply under one lock. Persistence is serialized inside the
    // panel store, but two callers could otherwise apply their in-memory values
    // in the opposite order and leave the process serving something the file
    // does not hold until the next restart.
    let _settings_write = state.settings_writes.lock().await;
    if let Err(err) = state
        .panel
        .set_preferences(models.clone(), pool_mode, patch.welfare_enabled)
    {
        return server_error(format!("cannot save the panel settings: {err}"));
    }
    if let Some(models) = models {
        state.model_list.replace(models);
    }
    if let Some(mode) = pool_mode
        && let Err(err) = state.pool.set_mode(mode)
    {
        return server_error(format!(
            "settings were saved but the pool mode did not apply: {err}"
        ));
    }
    if let Some(enabled) = patch.welfare_enabled {
        state.settings.set_welfare_enabled(enabled);
    }
    tracing::info!(
        "an operator updated panel settings: models={} poolMode={} welfareEnabled={}",
        state.model_list.current().len(),
        state.pool.mode().as_str(),
        state.settings.welfare_enabled()
    );
    Json(settings_view(&state)).into_response()
}

/// `GET /admin/api-keys`: managed keys masked, plus static key count/open state.
pub async fn api_keys(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let views = match state.panel.api_key_views() {
        Ok(views) => views,
        Err(err) => return server_error(err.to_string()),
    };
    let static_count = state.settings.api_keys.len();
    let managed = views.len();
    Json(serde_json::json!({
        "data": views,
        "managed": managed,
        "static": static_count,
        "open": static_count == 0 && !state.panel.api_keys_managed(),
    }))
    .into_response()
}

/// `POST /admin/api-keys`: create one managed key; the full key is shown once.
pub async fn create_api_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<ApiKeyCreateRequest>,
) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let key = match state.panel.create_api_key(body.name.as_deref()) {
        Ok(key) => key,
        Err(err) => return server_error(format!("cannot create the API key: {err}")),
    };
    tracing::info!("an operator created API key {} ({})", key.id, key.name);
    (
        StatusCode::CREATED,
        Json(serde_json::json!({
            "id": key.id,
            "name": key.name,
            "key": key.key,
            "preview": key.preview(),
            "createdAt": key.created_at,
        })),
    )
        .into_response()
}

/// `DELETE /admin/api-keys/{id}`: revoke one managed API key.
pub async fn revoke_api_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    match state.panel.revoke_api_key(&id) {
        Ok(true) => {
            tracing::info!("an operator revoked API key {id}");
            Json(serde_json::json!({"revoked": true, "id": id})).into_response()
        }
        Ok(false) => not_found(format!("no API key with id {id}")),
        Err(err) => server_error(format!("cannot revoke the API key: {err}")),
    }
}

/// `GET /admin/login`: device-code logins currently pending.
pub async fn login_list(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !authorized(&headers, &state) {
        return deny();
    }
    let data: Vec<serde_json::Value> = state
        .auth
        .pending()
        .into_iter()
        .map(|login| {
            serde_json::json!({
                "state": login.state,
                "authUrl": login.auth_url,
                "realm": login.realm.as_str(),
                "platform": login.platform,
                "uid": login.expected_uid,
                "ageSecs": login.started_at.elapsed().as_secs(),
            })
        })
        .collect();
    Json(serde_json::json!({"count": data.len(), "data": data})).into_response()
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
            return server_error("the password check could not run");
        }
    };
    if !ok {
        return deny();
    }
    // The password may have been replaced while PBKDF2 was running. Re-check
    // under the change lock before issuing a session: a login verified against
    // the old password must not mint a session after the change revoked every
    // session. The check and issue stay under the same lock.
    let _change_guard = PASSWORD_CHANGE_LOCK.lock().await;
    let current = match state.password.lock() {
        Ok(record) => record.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    };
    if current != record {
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
        "mustChange": current.is_bootstrap(),
    }))
    .into_response()
}

/// `GET /admin/session`: whether the presented token still works.
pub async fn session_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(token) = super::bearer(&headers) else {
        return deny();
    };
    match state.sessions.expires_in(token) {
        Some(left) => {
            let must_change = state
                .password
                .lock()
                .is_ok_and(|record| record.is_bootstrap());
            Json(serde_json::json!({
                "valid": true,
                "expiresInSecs": left.as_secs(),
                "mustChange": must_change,
            }))
            .into_response()
        }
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
fn summary(
    account: &Account,
    throttles: &crate::throttle::Throttles,
    quotas: &crate::throttle::Quotas,
) -> serde_json::Value {
    let now = crate::throttle::now_secs_f64();
    serde_json::json!({
        "uid": account.uid,
        "nickname": account.nickname,
        "realm": account.realm,
        "product": account.product,
        "enabled": account.enabled,
        "tasksEnabled": account.tasks_enabled,
        "personalWelfare": account.has_personal_welfare(),
        "priority": account.priority,
        "ready": account.is_ready(),
        "state": if account.is_ready() {
            "ready".to_owned()
        } else {
            account.unavailable_reason()
        },
        "cooldownUntil": account.cooldown_until,
        "cooldownSecondsLeft": seconds_left(account.cooldown_until, now),
        "restrictedUntil": account.restricted_until,
        "restrictedSecondsLeft": seconds_left(account.restricted_until, now),
        "modelCooldowns": throttles.for_account(&account.uid),
        "modelQuotas": quotas.exhausted_for_account(&account.uid),
        "expiresAt": account.expires_at,
        "hasRefreshToken": !account.refresh_token.is_empty(),
        "lastCheckin": account.last_checkin,
        "lastActivityReport": account.last_activity_report,
        "lastError": account.last_error,
        "source": account.source,
        "welfare": {
            "day": &account.welfare.day,
            "done": &account.welfare.done,
            "attempts": &account.welfare.attempts,
        },
        "tasks": {
            "entries": &account.welfare.task_ledger.entries,
            "scan": &account.welfare.task_ledger.scan,
        },
    })
}

/// Whole seconds until an instant, bounded so a corrupt file cannot overflow.
fn seconds_left(until: f64, now: f64) -> u64 {
    let left = until - now;
    let left = if left.is_nan() {
        0.0
    } else {
        left.clamp(0.0, 1_000_000_000.0)
    };
    std::time::Duration::from_secs_f64(left).as_secs()
}
