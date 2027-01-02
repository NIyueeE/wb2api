//! The background loop that drives the welfare cycle.
//!
//! The loop wakes once a minute and runs whatever is due for the current
//! **Beijing** day. There is no fixed hour table: a routine is due when its
//! Beijing day has reset, it has not succeeded today, and its retry backoff has
//! elapsed. A process that starts after midnight catches up immediately instead
//! of waiting for another slot; failures retry with backoff until the daily
//! cutoff. The only upstream clock window kept is the night-only `black_cat`
//! task, handled by the welfare runner and the schedule state.
//!
//! Accounts are staggered by a couple of seconds and upstream calls by the
//! runner's one-second gap: a burst of simultaneous requests from one host is
//! exactly the shape the upstream's anti-bot floor looks for. Progress is stored
//! on each account file, so a restart resumes rather than repeating or losing
//! the day.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, FixedOffset};
use tokio_util::sync::CancellationToken;

use crate::account::Account;
use crate::clock;
use crate::config::Settings;
use crate::error::Result;
use crate::http::HttpClient;
use crate::pool::{AccountPool, PoolMode};
use crate::welfare::schedule;
use crate::welfare::{Routine, WelfarePlan, WelfareRunner};

/// How often the loop wakes.
const TICK: Duration = Duration::from_secs(60);
/// The pause between two accounts.
const ACCOUNT_STAGGER: Duration = Duration::from_secs(2);
/// How soon a failed auto credit refresh may be retried inside the sweep.
const FAILED_REFRESH_RETRY: Duration = Duration::from_mins(15);
/// How soon a failed background token refresh may be retried.
const FAILED_TOKEN_REFRESH_RETRY: Duration = Duration::from_mins(15);
/// How often a credential the upstream refused is re-checked.
///
/// A refusal is authoritative for the refresh token it presented, but the
/// `tokenExpired` flag is sticky: an account flagged by an older build (back
/// when a token-less answer was treated as death), or refused while the
/// upstream was misbehaving, would otherwise stay out of service until a human
/// re-login. One bounded re-check per window recovers those; a genuinely dead
/// refresh token is refused again and stays parked.
const EXPIRED_TOKEN_RECHECK: Duration = Duration::from_hours(6);

/// The background welfare loop.
#[derive(Debug)]
pub struct Scheduler {
    /// The runtime settings.
    settings: Arc<Settings>,
    /// The pool the loop reads accounts from.
    pool: Arc<AccountPool>,
    /// When each account last had an auto-mode credit refresh attempted.
    ///
    /// A successful attempt clears its entry (the snapshot timestamp then
    /// decides when it is stale); a failed one is retried after a short delay
    /// so a transient billing failure does not wait the full refresh interval.
    last_credit_attempts: Mutex<HashMap<String, Instant>>,
    /// When each account last had a background token-refresh attempt.
    ///
    /// A token near expiry is refreshed on the next tick rather than a fixed
    /// hour; a failure waits a short backoff instead of hammering the auth
    /// endpoint on every minute.
    last_token_refresh_attempts: Mutex<HashMap<String, Instant>>,
}

impl Scheduler {
    /// Builds a scheduler over a pool.
    #[must_use]
    pub fn new(settings: Arc<Settings>, pool: Arc<AccountPool>) -> Self {
        Self {
            settings,
            pool,
            last_credit_attempts: Mutex::new(HashMap::new()),
            last_token_refresh_attempts: Mutex::new(HashMap::new()),
        }
    }

    /// Runs the loop until `shutdown` is cancelled.
    ///
    /// The welfare rhythm is a Beijing-time due scan; token renewal and auto
    /// mode's credit sweep share the same minute tick so credentials stay
    /// usable and a stale balance is refreshed without another task. Token
    /// renewal runs even when welfare is disabled: `WB_WELFARE_ENABLED=false`
    /// turns off reward claiming, not credential maintenance.
    ///
    /// # Errors
    ///
    /// Returns an error only when the account store cannot be read at startup.
    pub async fn run(&self, shutdown: CancellationToken) -> Result<()> {
        if self.settings.welfare_enabled() {
            tracing::info!(
                "the welfare loop is running on a Beijing-time due schedule (daily cutoff {:02}:{:02})",
                schedule::DAILY_DEADLINE_MINUTE / 60,
                schedule::DAILY_DEADLINE_MINUTE % 60
            );
        } else {
            tracing::info!("the welfare loop is disabled (WB_WELFARE_ENABLED=false)");
        }
        // Renewal is independent of the welfare switch: an API-only process
        // with no reward claiming still has to keep its tokens alive.
        if let Err(err) = self.refresh_tokens_if_due().await {
            tracing::warn!("the initial token refresh failed: {err}");
        }
        // Auto mode's first conversation should not have to guess from a
        // missing snapshot; put the first sweep before the minute wait.
        if let Err(err) = self.refresh_credits_if_due().await {
            tracing::warn!("the initial credit refresh failed: {err}");
        }
        // A process started mid-day has to catch up now, not after one tick.
        if self.settings.welfare_enabled()
            && let Err(err) = self.cycle().await
        {
            tracing::warn!("an initial welfare cycle failed: {err}");
        }
        loop {
            tokio::select! {
                () = shutdown.cancelled() => {
                    tracing::info!("the welfare loop is stopping");
                    return Ok(());
                }
                () = tokio::time::sleep(TICK) => {}
            }
            if let Err(err) = self.refresh_tokens_if_due().await {
                tracing::warn!("the token refresh pass failed: {err}");
            }
            if self.settings.welfare_enabled()
                && let Err(err) = self.cycle().await
            {
                tracing::warn!("a welfare cycle failed: {err}");
            }
            if let Err(err) = self.refresh_credits_if_due().await {
                tracing::warn!("the auto credit refresh failed: {err}");
            }
        }
    }

    /// Refreshes every account whose token is inside the renew window.
    ///
    /// This runs on its own minute cadence regardless of the welfare switch,
    /// so a deployment that only serves API traffic still renews credentials.
    /// Accounts are staggered by the fixed two-second pace, and a failed
    /// attempt waits [`FAILED_TOKEN_REFRESH_RETRY`] before the next try. A
    /// credential the upstream refused is re-checked every
    /// [`EXPIRED_TOKEN_RECHECK`], so a stale or false refusal recovers without
    /// a manual login.
    async fn refresh_tokens_if_due(&self) -> Result<()> {
        let accounts = self.pool.list()?;
        let live: HashSet<String> = accounts.iter().map(|account| account.uid.clone()).collect();
        let due: Vec<Account> = accounts
            .into_iter()
            .filter(|account| self.token_refresh_due(account))
            .collect();
        if due.is_empty() {
            if let Ok(mut attempts) = self.last_token_refresh_attempts.lock() {
                attempts.retain(|uid, _| live.contains(uid));
            }
            return Ok(());
        }
        let client = HttpClient::shared();
        let mut worked = false;
        for mut account in due {
            if worked {
                tokio::time::sleep(ACCOUNT_STAGGER).await;
            }
            worked = true;
            self.refresh(&mut account, &client).await;
        }
        if let Ok(mut attempts) = self.last_token_refresh_attempts.lock() {
            attempts.retain(|uid, _| live.contains(uid));
        }
        Ok(())
    }

    /// Runs one due pass over the welfare routines.
    ///
    /// Each account with due routines gets only the still-due subset. The
    /// invariant is that every call to this method re-derives the work from the
    /// current Beijing clock and the persisted per-account progress, so a
    /// delayed tick, a restart, or a long previous cycle cannot lose a day by
    /// missing an exact hour.
    async fn cycle(&self) -> Result<()> {
        if let Some(wait) = self.pool.restriction_hold_remaining() {
            tracing::debug!(
                "welfare cycle skipped while the cross-account restriction hold is active for another {}s",
                wait.as_secs().max(1)
            );
            return Ok(());
        }
        let accounts = self.pool.list()?;
        if accounts.is_empty() {
            return Ok(());
        }
        let now = clock::beijing_now();
        let has_work = accounts
            .iter()
            .any(|account| welfare_work_pending(account, &now));
        if !has_work {
            return Ok(());
        }
        let _cycle = crate::welfare::RUN_LOCK.lock().await;
        // Re-read under the run lock: a manual welfare call or another tick may
        // have just persisted progress for some accounts.
        let accounts = self.pool.list()?;
        let client = HttpClient::shared();
        let runner = WelfareRunner::with_gap(client.clone(), self.settings.welfare_gap);
        let mut worked = false;
        for account in accounts {
            // A restriction recorded by a chat during this pass arms the same
            // pool-wide hold chat dispatch obeys; stop spending requests on
            // welfare traffic once it does.
            if self.pool.restriction_hold_remaining().is_some() {
                tracing::debug!("welfare cycle stopped: the restriction hold became active");
                break;
            }
            let now = clock::beijing_now();
            if !welfare_work_pending(&account, &now) {
                continue;
            }
            if worked {
                tokio::time::sleep(ACCOUNT_STAGGER).await;
            }
            worked = true;
            let now = clock::beijing_now();
            let day = clock::day_key(&now);
            if !schedule::attempt_window_open(&now) || !account.task_ready() {
                continue;
            }
            let due = routines_due(&account, &day, now.timestamp());
            if due.is_empty() {
                continue;
            }
            let plan = WelfarePlan::subset(true, due);
            let outcome = crate::welfare::run_account(&self.pool, &runner, account, &plan).await;
            tracing::debug!(
                "welfare pass for {}: completed {:?}, deferred {:?}, failed {:?}",
                outcome.uid,
                outcome.completed,
                outcome.deferred,
                outcome.failed
            );
        }
        Ok(())
    }

    /// Whether one account's token is near expiry and has no recent attempt.
    fn token_refresh_due(&self, account: &Account) -> bool {
        if account.refresh_token.is_empty() {
            return false;
        }
        let wait = if account.token_expired || account.expires_at == 0 {
            EXPIRED_TOKEN_RECHECK
        } else if account.needs_refresh() {
            FAILED_TOKEN_REFRESH_RETRY
        } else {
            return false;
        };
        self.last_token_refresh_attempts
            .lock()
            .is_ok_and(|attempts| {
                attempts
                    .get(&account.uid)
                    .is_none_or(|at| at.elapsed() >= wait)
            })
    }

    /// One pass of the auto-mode credit sweep.
    ///
    /// One pass runs at most every tick, but each account is governed by its
    /// own snapshot timestamp: a newly added account with no snapshot is picked
    /// up on the next tick, a fresh snapshot is left alone, and a failed
    /// attempt waits `FAILED_REFRESH_RETRY` (capped by the refresh interval)
    /// before retrying. Accounts are spaced by the fixed one-second upstream
    /// pace, disabled or restricted accounts are skipped, and the shared sweep
    /// lock prevents a race with `POST /admin/credits`.
    async fn refresh_credits_if_due(&self) -> Result<()> {
        if self.pool.mode() != PoolMode::Auto || self.settings.credits_refresh.is_zero() {
            if let Ok(mut attempts) = self.last_credit_attempts.lock() {
                attempts.clear();
            }
            return Ok(());
        }
        if let Some(wait) = self.pool.restriction_hold_remaining() {
            tracing::debug!(
                "auto credit refresh skipped while the restriction hold is active for another {}s",
                wait.as_secs().max(1)
            );
            return Ok(());
        }
        let Ok(_sweep) = crate::credits::sweep_lock().try_lock() else {
            tracing::debug!("an auto credit refresh is waiting for an active sweep");
            return Ok(());
        };
        let accounts = self.pool.list()?;
        let now = Instant::now();
        let now_secs = crate::throttle::now_secs();
        let interval = self.settings.credits_refresh;
        let retry_after = interval.min(FAILED_REFRESH_RETRY);
        let live: HashSet<&str> = accounts
            .iter()
            .map(|account| account.uid.as_str())
            .collect();
        let client = HttpClient::shared();
        let auth = crate::auth::AuthFlow::new(client.clone());
        let mut attempted = 0usize;
        let mut refreshed = 0usize;
        let mut first = true;
        for account in &accounts {
            if !account.enabled || account.restriction_active() {
                continue;
            }
            if account.token_expired
                || account.cooldown_active()
                || account.access_token.is_empty()
                || crate::credits::is_api_key(&account.access_token)
            {
                continue;
            }
            if account.is_expired() && account.refresh_token.is_empty() {
                continue;
            }
            if !crate::credits::snapshot_due(account, now_secs, interval) {
                if let Ok(mut attempts) = self.last_credit_attempts.lock() {
                    attempts.remove(&account.uid);
                }
                continue;
            }
            let recently_attempted = self.last_credit_attempts.lock().is_ok_and(|attempts| {
                attempts
                    .get(&account.uid)
                    .is_some_and(|at| now.saturating_duration_since(*at) < retry_after)
            });
            if recently_attempted {
                continue;
            }
            if let Ok(mut attempts) = self.last_credit_attempts.lock() {
                attempts.insert(account.uid.clone(), now);
            }
            if !first {
                tokio::time::sleep(self.settings.welfare_gap).await;
            }
            first = false;
            attempted += 1;
            match crate::credits::refresh_account_snapshot(
                &self.pool,
                &account.uid,
                &client,
                &auth,
                false,
            )
            .await
            {
                Ok(snapshot) => {
                    refreshed += 1;
                    if !snapshot.partial
                        && let Ok(mut attempts) = self.last_credit_attempts.lock()
                    {
                        attempts.remove(&account.uid);
                    }
                }
                Err(err) => {
                    tracing::debug!("the auto credit refresh of {} failed: {err}", account.uid);
                }
            }
        }
        if let Ok(mut attempts) = self.last_credit_attempts.lock() {
            attempts.retain(|uid, _| live.contains(uid.as_str()));
        }
        if attempted > 0 {
            tracing::info!("auto mode refreshed credits for {refreshed}/{attempted} account(s)");
        }
        Ok(())
    }

    /// Refreshes one account's token, persisting the rotation.
    async fn refresh(&self, account: &mut Account, client: &HttpClient) {
        let uid = account.uid.clone();
        let was_refused = account.token_expired;
        if let Ok(mut attempts) = self.last_token_refresh_attempts.lock() {
            attempts.insert(uid.clone(), Instant::now());
        }
        let flow = crate::auth::AuthFlow::new(client.clone());
        match flow
            .refresh_for(&self.pool, &uid, &account.access_token)
            .await
        {
            Ok(updated) => {
                if was_refused {
                    tracing::info!("the previously refused credential of {uid} was accepted again");
                } else {
                    tracing::info!("refreshed the token of {uid}");
                }
                *account = updated;
                // An opaque token can still carry no expiry after a refresh; keep
                // its attempt timestamp so the next renewal waits for the
                // re-check interval instead of firing on every tick.
                if account.expires_at > 0
                    && let Ok(mut attempts) = self.last_token_refresh_attempts.lock()
                {
                    attempts.remove(&uid);
                }
            }
            Err(err) => tracing::warn!("the token refresh failed for {uid}: {err}"),
        }
    }
}

/// The routines that should run for this account at `now_secs`.
///
/// Daily routines follow the Beijing-day due list, while growth tasks are
/// driven by the independent scanner state: a growth run happens when its
/// next scan is due even if today's growth routine is already marked done.
fn routines_due(account: &Account, day: &str, now_secs: i64) -> Vec<Routine> {
    let daily = account.welfare.due_routines(day, now_secs);
    let scan_due = account.welfare.task_scan_due(now_secs);
    Routine::ALL
        .iter()
        .copied()
        .filter(|routine| {
            if *routine == Routine::Growth {
                scan_due
            } else {
                daily.contains(routine)
            }
        })
        .collect()
}

/// Whether an account has any welfare routine or task scan due now.
fn welfare_work_pending(account: &Account, now: &DateTime<FixedOffset>) -> bool {
    if !account.task_ready() || !schedule::attempt_window_open(now) {
        return false;
    }
    let day = clock::day_key(now);
    !routines_due(account, &day, now.timestamp()).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tick_is_a_minute() {
        assert_eq!(TICK, Duration::from_secs(60));
    }

    #[test]
    fn accounts_are_staggered() {
        assert_eq!(ACCOUNT_STAGGER, Duration::from_secs(2));
    }

    fn test_scheduler() -> Scheduler {
        let dir =
            std::env::temp_dir().join(format!("wb2api-scheduler-test-{}", std::process::id()));
        let pool = std::sync::Arc::new(AccountPool::new(
            crate::store::AccountStore::open(&dir).unwrap_or_default(),
        ));
        Scheduler::new(std::sync::Arc::new(Settings::default()), pool)
    }

    fn account() -> Account {
        Account::from_json(&serde_json::json!({
            "uid": "sched-1",
            "realm": "cn",
            "product": "workbuddy",
            "accessToken": "tok",
            "refreshToken": "ref",
            "expiresAt": 4_102_444_800_i64,
        }))
    }

    fn at(hour: u32, minute: u32) -> DateTime<FixedOffset> {
        clock::from_parts(2026, 12, 17, hour, minute, 0)
            .unwrap_or_else(|| panic!("valid Beijing timestamp"))
    }

    #[test]
    fn a_midday_start_has_due_welfare_outside_the_old_windows() {
        let account = account();
        let now = at(10, 0);
        assert!(welfare_work_pending(&account, &now));
        let day = clock::day_key(&now);
        let mut done = account.clone();
        done.welfare.day = day.clone();
        done.welfare.done = crate::welfare::Routine::ALL
            .iter()
            .map(|routine| routine.name().to_owned())
            .collect();
        done.welfare.task_ledger.scan.next_at = now.timestamp() + 600;
        assert!(!welfare_work_pending(&done, &now));
        // A due growth scan is work even when every daily routine is done.
        done.welfare.task_ledger.scan.next_at = now.timestamp() - 1;
        assert!(welfare_work_pending(&done, &now));
        // Before the 00:05 guard nothing starts; at the guard it is due again.
        let before_guard = clock::from_parts(2026, 12, 18, 0, 4, 0)
            .unwrap_or_else(|| panic!("valid Beijing timestamp"));
        assert!(!welfare_work_pending(&account, &before_guard));
        let guard = clock::from_parts(2026, 12, 18, 0, 5, 0)
            .unwrap_or_else(|| panic!("valid Beijing timestamp"));
        assert!(welfare_work_pending(&account, &guard));
    }

    #[test]
    fn a_due_scan_runs_growth_even_when_daily_routines_are_done() {
        let now = at(10, 0);
        let day = clock::day_key(&now);
        let mut account = account();
        account.welfare.day = day.clone();
        account.welfare.done = crate::welfare::Routine::DAILY
            .iter()
            .map(|routine| routine.name().to_owned())
            .collect();
        account.welfare.task_ledger.scan.next_at = now.timestamp() - 1;
        let due = routines_due(&account, &day, now.timestamp());
        assert_eq!(due, vec![Routine::Growth]);
        account.welfare.task_ledger.scan.next_at = now.timestamp() + 600;
        assert_eq!(routines_due(&account, &day, now.timestamp()), Vec::new());
    }

    #[test]
    fn a_failed_token_refresh_waits_before_being_retried() {
        let scheduler = test_scheduler();
        let mut account = account();
        account.expires_at = crate::throttle::now_secs() + 60;
        assert!(scheduler.token_refresh_due(&account));
        if let Ok(mut attempts) = scheduler.last_token_refresh_attempts.lock() {
            attempts.insert(account.uid.clone(), Instant::now());
        }
        assert!(!scheduler.token_refresh_due(&account));
    }

    #[test]
    fn a_dead_credential_is_rechecked_on_a_bounded_interval() {
        let scheduler = test_scheduler();
        let mut account = account();
        account.expires_at = crate::throttle::now_secs() + 60;
        account.token_expired = true;
        assert!(
            scheduler.token_refresh_due(&account),
            "the first re-check is due immediately"
        );
        if let Ok(mut attempts) = scheduler.last_token_refresh_attempts.lock() {
            attempts.insert(account.uid.clone(), Instant::now());
        }
        assert!(
            !scheduler.token_refresh_due(&account),
            "a refused credential is not retried on the next minute"
        );
        if let Ok(mut attempts) = scheduler.last_token_refresh_attempts.lock() {
            let past = Instant::now()
                .checked_sub(EXPIRED_TOKEN_RECHECK + Duration::from_secs(1))
                .unwrap_or_else(Instant::now);
            attempts.insert(account.uid.clone(), past);
        }
        assert!(scheduler.token_refresh_due(&account));
        account.refresh_token.clear();
        assert!(
            !scheduler.token_refresh_due(&account),
            "a credential without a refresh token cannot be re-checked"
        );
    }

    #[test]
    fn an_unknown_expiry_credential_is_renewed_on_a_bounded_interval() {
        let scheduler = test_scheduler();
        let mut account = account();
        account.expires_at = 0;
        assert!(
            scheduler.token_refresh_due(&account),
            "an opaque token with no known expiry is renewed rather than ignored"
        );
        if let Ok(mut attempts) = scheduler.last_token_refresh_attempts.lock() {
            attempts.insert(account.uid.clone(), Instant::now());
        }
        assert!(!scheduler.token_refresh_due(&account));
        if let Ok(mut attempts) = scheduler.last_token_refresh_attempts.lock() {
            let past = Instant::now()
                .checked_sub(EXPIRED_TOKEN_RECHECK + Duration::from_secs(1))
                .unwrap_or_else(Instant::now);
            attempts.insert(account.uid.clone(), past);
        }
        assert!(scheduler.token_refresh_due(&account));
    }

    #[test]
    fn an_account_without_a_refresh_token_is_not_proactively_refreshed() {
        let scheduler = test_scheduler();
        let mut account = account();
        account.expires_at = crate::throttle::now_secs() + 60;
        account.refresh_token.clear();
        assert!(!scheduler.token_refresh_due(&account));
    }

    #[tokio::test]
    async fn an_empty_pool_is_a_quiet_cycle() {
        let scheduler = test_scheduler();
        scheduler
            .cycle()
            .await
            .unwrap_or_else(|err| panic!("{err}"));
    }

    #[tokio::test]
    async fn an_auto_mode_refresh_with_no_accounts_is_quiet_and_recorded() {
        let dir = std::env::temp_dir().join(format!(
            "wb2api-scheduler-auto-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let pool = std::sync::Arc::new(AccountPool::with_mode(
            crate::store::AccountStore::open(&dir).unwrap_or_default(),
            PoolMode::Auto,
        ));
        let settings = Settings {
            credits_refresh: Duration::from_secs(60),
            ..Settings::default()
        };
        settings.set_welfare_enabled(false);
        let scheduler = Scheduler::new(std::sync::Arc::new(settings), pool);
        scheduler
            .refresh_credits_if_due()
            .await
            .unwrap_or_else(|err| panic!("{err}"));
        assert!(
            scheduler
                .last_credit_attempts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty(),
            "an empty auto sweep records no account attempts"
        );
    }
}
