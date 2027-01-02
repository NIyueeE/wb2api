//! The credit routes: what the pool has, what one account's balance is made of,
//! and when each part of it lapses.
//!
//! Reading and refreshing are separate on purpose. `GET` answers from the
//! snapshot already on the credential and sends nothing upstream, because a
//! balance widget may poll it often and each refresh would spend a billing
//! request per account; an account whose snapshot has never been taken stays
//! unknown rather than being reported as a zero balance. `POST` is the refresh:
//! it walks the pool with a pause between accounts and answers when the sweep is
//! done, or immediately with `busy: true` if one is already running.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};

use super::AppState;
use crate::account::Account;
use crate::credits;
use crate::credits::CreditPackage;
use crate::error::Result;
use crate::pool::AccountPool;

/// The query of `GET /admin/credits/{uid}`.
#[derive(Debug, Default, serde::Deserialize)]
pub struct CreditQuery {
    /// Whether to refresh the snapshot before answering.
    ///
    /// A string rather than a bool so `?refresh=1` works: `curl` users type the
    /// short form, and refusing it would be a surprise rather than a guard.
    #[serde(default)]
    pub refresh: Option<String>,
}

impl CreditQuery {
    /// Whether the caller asked for a refresh.
    #[must_use]
    pub fn wants_refresh(&self) -> bool {
        self.refresh.as_deref().is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
    }
}

/// Whether a sweep is running, so a second one does not queue behind it.
static SWEEPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `GET /admin/credits`: the pool's balance, from the snapshots it already has.
pub async fn summary(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !super::admin::authorized(&headers, &state) {
        return super::admin::deny();
    }
    let accounts = match list(&state.pool) {
        Ok(accounts) => accounts,
        Err(err) => return super::admin::server_error(err.to_string()),
    };
    Json(credits::summary(&accounts)).into_response()
}

/// `GET /v1/balance-summary`: the pool's balance, for an API client.
///
/// The same numbers as `GET /admin/credits`, behind the API key rather than the
/// admin credential: a client that shows its user a balance is not an operator,
/// and it should not need the credential that imports and retires accounts. The
/// answer is the aggregate only — no per-account rows — because a caller holding
/// a chat key has no business learning which account served it.
pub async fn balance_summary(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !state.api_authorized(&headers) {
        return super::ApiError::openai(crate::error::Error::TokenExpired(
            "missing or invalid API key".to_owned(),
        ))
        .into_response();
    }
    let accounts: Vec<Account> = match list(&state.pool) {
        Ok(accounts) => accounts,
        Err(err) => return super::ApiError::openai(err).into_response(),
    };
    // A disabled account is out of dispatch, so its stale balance is not part of
    // what a caller can spend. The admin view still lists every account.
    let enabled: Vec<Account> = accounts
        .into_iter()
        .filter(|account| account.enabled)
        .collect();
    let summary = credits::summary(&enabled);
    // The aggregate, and nothing that names an account.
    Json(serde_json::json!({
        "balance": summary.get("balance").cloned().unwrap_or(serde_json::Value::Null),
        "unit": summary.get("unit").cloned().unwrap_or(serde_json::Value::Null),
        "realm": crate::realm::Realm::default().as_str(),
        "accountsEnabled": summary.get("accounts").cloned().unwrap_or(serde_json::Value::from(0)),
        "accountsWithCreditData": summary
            .get("accountsWithCreditData")
            .cloned()
            .unwrap_or(serde_json::Value::from(0)),
        "updatedAt": summary.get("updatedAt").cloned().unwrap_or(serde_json::Value::Null),
    }))
    .into_response()
}

/// Clears the sweep flag however the handler exits.
///
/// A cancelled request or a panic used to leave `busy: true` until the process
/// restarted; the drop guard makes the flag follow the guard's lifetime.
struct SweepGuard;

impl Drop for SweepGuard {
    fn drop(&mut self) {
        SWEEPING.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The answer when another credit sweep already holds the work.
fn busy_snapshot(state: &AppState) -> Response {
    let accounts = list(&state.pool).unwrap_or_default();
    let mut body = credits::summary(&accounts);
    body["busy"] = serde_json::Value::Bool(true);
    Json(body).into_response()
}

/// `POST /admin/credits`: refresh every account's snapshot.
///
/// The pause between actual fetches is the upstream's anti-bot floor, the same
/// one the welfare loop uses; skipped ineligible accounts cost no pause because
/// they spend no upstream request. A sweep already in flight is reported rather
/// than queued: the caller still gets the current snapshots, which are usable
/// numbers.
pub async fn refresh(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !super::admin::authorized(&headers, &state) {
        return super::admin::deny();
    }
    if SWEEPING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return busy_snapshot(&state);
    }
    let _guard = SweepGuard;
    // The scheduler's auto-mode sweep takes the same lock; one busy flag for
    // each side is not enough when two sweeps would race their snapshots.
    let Ok(_sweep) = credits::sweep_lock().try_lock() else {
        return busy_snapshot(&state);
    };
    let accounts = list(&state.pool).unwrap_or_default();
    let mut refreshed = 0;
    let mut failed = 0;
    let mut attempted = 0usize;
    for mut account in accounts {
        // One eligibility rule with `refresh_account_snapshot`: ready accounts
        // plus expired-but-renewable ones, never a parked credential. Skip
        // before the pause so a pool of parked accounts does not idle for the
        // anti-bot gap once per skipped row.
        if !credits::refreshable(&account, false) {
            continue;
        }
        if attempted > 0 {
            tokio::time::sleep(state.settings.welfare_gap).await;
        }
        attempted += 1;
        match credits::fetch(
            &mut account,
            state.welfare.client(),
            &state.auth,
            &state.pool,
        )
        .await
        {
            Ok(snapshot) => {
                if let Err(err) = state.pool.update(&account.uid, |stored| {
                    stored.credits = Some(snapshot.clone());
                }) {
                    tracing::warn!("cannot persist the credits of {}: {err}", account.uid);
                }
                refreshed += 1;
            }
            Err(err) => {
                tracing::debug!("the credit refresh failed for {}: {err}", account.uid);
                let message = err.summary();
                let token = account.access_token.clone();
                let _ = state.pool.update(&account.uid, |stored| {
                    // Only the credential that failed may be labelled: a
                    // re-login during the sweep replaced it, and a dead
                    // credential already carries the refresh's own reason.
                    if stored.access_token == token && !stored.token_expired {
                        stored.last_error.clone_from(&message);
                    }
                });
                failed += 1;
            }
        }
    }
    let accounts = list(&state.pool).unwrap_or_default();
    let mut body = credits::summary(&accounts);
    body["busy"] = serde_json::Value::Bool(false);
    body["refreshed"] = serde_json::Value::from(refreshed);
    body["failed"] = serde_json::Value::from(failed);
    tracing::info!("the credit sweep refreshed {refreshed} account(s); {failed} failed");
    Json(body).into_response()
}

/// `GET /admin/credits/{uid}`: one account's packages and their expiry.
///
/// `?refresh=1` fetches first; without it the answer is the stored snapshot and
/// sends nothing upstream. An account that has never been refreshed answers
/// with `credits: null` and `neverRefreshed: true` instead of inventing zeros —
/// a plain GET must not spend billing requests.
pub async fn detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(uid): Path<String>,
    Query(query): Query<CreditQuery>,
) -> Response {
    if !super::admin::authorized(&headers, &state) {
        return super::admin::deny();
    }
    let Some(mut account) = find(&state.pool, &uid) else {
        return super::admin::not_found(format!("no account with uid {uid}"));
    };
    if query.wants_refresh() {
        // Share the sweep lock so an on-demand refresh cannot spend a second
        // billing request or race the snapshot a sweep is writing.
        let _sweep = crate::credits::sweep_lock().lock().await;
        match credits::fetch(
            &mut account,
            state.welfare.client(),
            &state.auth,
            &state.pool,
        )
        .await
        {
            Ok(snapshot) => {
                // The local copy is updated as well as the pool: the answer
                // below reads the account it just refreshed, not the stored one.
                account.credits = Some(snapshot.clone());
                if let Err(err) = state.pool.update(&uid, |stored| {
                    stored.credits = Some(snapshot);
                }) {
                    tracing::warn!("cannot persist the credits of {uid}: {err}");
                }
            }
            Err(err) => {
                let message = err.summary();
                let token = account.access_token.clone();
                let _ = state.pool.update(&uid, |stored| {
                    if stored.access_token == token && !stored.token_expired {
                        stored.last_error.clone_from(&message);
                    }
                });
                return Json(serde_json::json!({
                    "ok": false,
                    "uid": uid,
                    "error": err.to_string(),
                    "credits": account.credits,
                }))
                .into_response();
            }
        }
    }
    let Some(snapshot) = account.credits.clone() else {
        return Json(serde_json::json!({
            "ok": true,
            "uid": account.uid,
            "nickname": account.nickname,
            "realm": account.realm,
            "product": account.product,
            "credits": serde_json::Value::Null,
            "neverRefreshed": true,
            "note": "no credit snapshot yet; request ?refresh=1 to fetch it",
        }))
        .into_response();
    };
    let packages: Vec<serde_json::Value> = snapshot
        .packages
        .iter()
        .map(CreditPackage::to_json)
        .collect();
    Json(serde_json::json!({
        "ok": true,
        "uid": account.uid,
        "nickname": account.nickname,
        "realm": account.realm,
        "product": account.product,
        "credits": {
            "remain": snapshot.remain,
            "used": snapshot.used,
            "size": snapshot.size,
            "usedPercent": snapshot.used_percent,
            "remainPercent": snapshot.remain_percent,
            "isPaidUser": snapshot.is_paid_user,
            "enterprise": snapshot.enterprise,
            "earliestExpiring": snapshot.earliest_expiring,
            "packages": packages,
            "updatedAt": snapshot.updated_at,
            "updatedIso": snapshot.updated_iso,
        },
    }))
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
