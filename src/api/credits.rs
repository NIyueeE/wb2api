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
        Err(err) => return Json(serde_json::json!({"error": err.to_string()})).into_response(),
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
    if !super::authorized(&headers, &state.settings) {
        return super::ApiError::openai(crate::error::Error::TokenExpired(
            "missing or invalid API key".to_owned(),
        ))
        .into_response();
    }
    let accounts: Vec<Account> = match list(&state.pool) {
        Ok(accounts) => accounts,
        Err(err) => return Json(serde_json::json!({"error": err.to_string()})).into_response(),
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
/// The pause between accounts is the upstream's anti-bot floor, the same one the
/// welfare loop uses. A sweep already in flight is reported rather than queued:
/// the caller still gets the current snapshots, which are usable numbers.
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
    for (index, mut account) in accounts.into_iter().enumerate() {
        if index > 0 {
            tokio::time::sleep(state.settings.welfare_gap).await;
        }
        if !account.is_ready() && (account.refresh_token.is_empty() || !account.is_expired()) {
            continue;
        }
        match credits::fetch(
            &mut account,
            state.welfare.client(),
            &state.auth,
            &state.pool,
        )
        .await
        {
            Ok(snapshot) => {
                let updated = account.clone();
                if let Err(err) = state.pool.update(&account.uid, |stored| {
                    copy_credentials(stored, &updated);
                    stored.credits = Some(snapshot.clone());
                }) {
                    tracing::warn!("cannot persist the credits of {}: {err}", account.uid);
                }
                refreshed += 1;
            }
            Err(err) => {
                tracing::debug!("the credit refresh failed for {}: {err}", account.uid);
                let failed_account = account.clone();
                let _ = state.pool.update(&account.uid, |stored| {
                    copy_credentials(stored, &failed_account);
                    stored.last_error = err.to_string();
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
/// `?refresh=1` fetches first; without it the answer is the stored snapshot, and
/// an account that has never been refreshed says so instead of inventing zeros.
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
        return Json(serde_json::json!({"error": format!("no account with uid {uid}")}))
            .into_response();
    };
    let never_refreshed = account.credits.is_none();
    if query.wants_refresh() || never_refreshed {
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
                let updated = account.clone();
                if let Err(err) = state.pool.update(&uid, |stored| {
                    copy_credentials(stored, &updated);
                    stored.credits = Some(snapshot);
                }) {
                    tracing::warn!("cannot persist the credits of {uid}: {err}");
                }
            }
            Err(err) => {
                let failed = account.clone();
                let _ = state.pool.update(&uid, |stored| {
                    copy_credentials(stored, &failed);
                    stored.last_error = err.to_string();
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
    let snapshot = account.credits.clone().unwrap_or_default();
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

/// Copies the credential fields a refresh may have changed.
///
/// A credit request can refresh an expired token on its way through. Saving
/// only the balance would throw that rotated token pair away and leave the
/// account holding the refresh token the upstream just consumed.
fn copy_credentials(stored: &mut Account, source: &Account) {
    stored.access_token.clone_from(&source.access_token);
    stored.refresh_token.clone_from(&source.refresh_token);
    stored.expires_at = source.expires_at;
    stored.token_expired = source.token_expired;
    stored.cooldown_until = source.cooldown_until;
    stored.last_error.clone_from(&source.last_error);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_credit_refresh_persists_the_rotated_tokens() {
        let mut stored = Account::from_json(&serde_json::json!({
            "uid": "u1", "accessToken": "old", "refreshToken": "old-refresh",
        }));
        let source = Account::from_json(&serde_json::json!({
            "uid": "u1", "accessToken": "new", "refreshToken": "new-refresh",
            "expiresAt": 1_800_000_000,
        }));
        copy_credentials(&mut stored, &source);
        assert_eq!(stored.access_token, "new");
        assert_eq!(stored.refresh_token, "new-refresh");
        assert_eq!(stored.expires_at, 1_800_000_000);
    }
}
