//! The background loop that drives the welfare cycle.
//!
//! The loop wakes once a minute and runs only the routines whose hour window
//! matches, so an operator gets a predictable daily cadence without a cron entry.
//! Accounts are staggered by a couple of seconds: a burst of simultaneous
//! requests from one host is exactly the shape the upstream's anti-bot floor
//! looks for.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use crate::account::Account;
use crate::config::{SchedulerSettings, Settings};
use crate::error::Result;
use crate::http::HttpClient;
use crate::pool::{AccountPool, PoolMode};
use crate::welfare::{Routine, WelfarePlan, WelfareRunner};

/// How often the loop wakes.
const TICK: Duration = Duration::from_secs(60);
/// The pause between two accounts.
const ACCOUNT_STAGGER: Duration = Duration::from_secs(2);
/// How soon a failed credit refresh may be retried inside the auto sweep.
const FAILED_REFRESH_RETRY: Duration = Duration::from_mins(15);

/// The background welfare loop.
#[derive(Debug)]
pub struct Scheduler {
    /// The runtime settings.
    settings: Arc<Settings>,
    /// The pool the loop reads accounts from.
    pool: Arc<AccountPool>,
    /// The routines each account has completed today.
    ///
    /// The loop wakes every minute and a day has several windows. A routine
    /// that succeeded is skipped for the rest of the day; a routine that failed
    /// stays eligible for the next window, which is where the retry comes from.
    progress: Mutex<HashMap<String, DayProgress>>,
    /// When each account last had an auto-mode credit refresh attempted.
    ///
    /// A successful attempt clears its entry (the snapshot timestamp then
    /// decides when it is stale); a failed one is retried after a short delay
    /// so a transient billing failure does not wait the full refresh interval.
    last_credit_attempts: Mutex<HashMap<String, Instant>>,
}

/// The routines one account has finished on one local day.
#[derive(Debug, Clone, Default)]
struct DayProgress {
    /// The local date, `YYYY-MM-DD`.
    date: String,
    /// The routines that succeeded on that date.
    done: Vec<Routine>,
}

impl Scheduler {
    /// Builds a scheduler over a pool.
    #[must_use]
    pub fn new(settings: Arc<Settings>, pool: Arc<AccountPool>) -> Self {
        Self {
            settings,
            pool,
            progress: Mutex::new(HashMap::new()),
            last_credit_attempts: Mutex::new(HashMap::new()),
        }
    }

    /// Runs the loop until `shutdown` is cancelled.
    ///
    /// The welfare rhythm stays hourly, and auto mode's credit sweep shares the
    /// same minute tick so a stale balance is refreshed without another task.
    ///
    /// # Errors
    ///
    /// Returns an error only when the account store cannot be read at startup.
    pub async fn run(&self, shutdown: CancellationToken) -> Result<()> {
        if self.settings.welfare_enabled() {
            tracing::info!(
                "the welfare loop is running; check-in hours {:?}",
                self.settings.scheduler.checkin_hours
            );
        } else {
            tracing::info!("the welfare loop is disabled (WB_WELFARE_ENABLED=false)");
        }
        // Auto mode's first conversation should not have to guess from a
        // missing snapshot; put the first sweep before the minute wait.
        if let Err(err) = self.refresh_credits_if_due().await {
            tracing::warn!("the initial credit refresh failed: {err}");
        }
        loop {
            tokio::select! {
                () = shutdown.cancelled() => {
                    tracing::info!("the welfare loop is stopping");
                    return Ok(());
                }
                () = tokio::time::sleep(TICK) => {}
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

    /// Runs one cycle over every account.
    ///
    /// Each window names its own routines: check-in hours run the check-in,
    /// activity report and growth tasks; travel hours run travel, the blind box
    /// and the streak butler; cat hours give the night-owl growth task its
    /// window. A routine that already succeeded today is skipped, and a routine
    /// that failed stays eligible for the next window. Keepalive runs for every
    /// account regardless of whether its tasks are enabled.
    async fn cycle(&self) -> Result<()> {
        let hour = current_hour();
        let windows = &self.settings.scheduler;
        let run_checkin = windows.checkin_hours.contains(&hour);
        let run_travel = windows.travel_hours.contains(&hour);
        let run_keepalive = windows.keepalive_hours.contains(&hour);
        let run_cat = windows.cat_hours.contains(&hour);
        if !run_checkin && !run_travel && !run_keepalive && !run_cat {
            return Ok(());
        }

        let accounts = self.pool.list()?;
        if accounts.is_empty() {
            tracing::debug!("no accounts; skipping the cycle");
            return Ok(());
        }
        let _cycle = crate::welfare::RUN_LOCK.lock().await;
        let routines = routines_for(run_checkin, run_travel, run_cat);
        let client = HttpClient::new()?;
        let runner = WelfareRunner::with_gap(client, self.settings.welfare_gap);
        let today = current_date();
        for (index, mut account) in accounts.into_iter().enumerate() {
            if index > 0 {
                tokio::time::sleep(ACCOUNT_STAGGER).await;
            }
            // A token that is about to expire gets refreshed in whichever
            // window happens to catch it; keepalive hours do this even for
            // accounts whose tasks are off.
            if account.needs_refresh() {
                self.refresh(&mut account).await;
            }
            if routines.is_empty() {
                continue;
            }
            if let Some(wait) = self.pool.restriction_hold_remaining() {
                tracing::debug!(
                    "skipping welfare while the upstream restriction hold has {}s left",
                    wait.as_secs()
                );
                continue;
            }
            let uid = account.uid.clone();
            if !account.task_ready() {
                tracing::debug!("skipping {}: tasks disabled or credential not usable", uid);
                continue;
            }
            let todo = self.todo_for(&uid, &today, &routines);
            if todo.is_empty() {
                tracing::debug!("{uid} already completed its routines today");
                continue;
            }
            let plan = WelfarePlan::subset(true, todo);
            let outcome = crate::welfare::run_account(&self.pool, &runner, account, &plan).await;
            self.record_progress(&uid, &today, &outcome.completed);
        }
        Ok(())
    }

    /// Refreshes stale credit snapshots while auto mode is active.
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
        let client = HttpClient::new()?;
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
                Ok(_) => {
                    refreshed += 1;
                    if let Ok(mut attempts) = self.last_credit_attempts.lock() {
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

    /// The routines still due for one account today.
    fn todo_for(&self, uid: &str, today: &str, routines: &[Routine]) -> Vec<Routine> {
        let Ok(progress) = self.progress.lock() else {
            return routines.to_vec();
        };
        progress
            .get(uid)
            .filter(|entry| entry.date == today)
            .map_or_else(
                || routines.to_vec(),
                |entry| {
                    routines
                        .iter()
                        .filter(|routine| !entry.done.contains(routine))
                        .copied()
                        .collect()
                },
            )
    }

    /// Records the routines that completed on one local day.
    fn record_progress(&self, uid: &str, today: &str, completed: &[Routine]) {
        let Ok(mut progress) = self.progress.lock() else {
            return;
        };
        let entry = progress.entry(uid.to_owned()).or_default();
        if entry.date != today {
            today.clone_into(&mut entry.date);
            entry.done.clear();
        }
        for routine in completed {
            if !entry.done.contains(routine) {
                entry.done.push(*routine);
            }
        }
    }

    /// Refreshes one account's token, persisting the rotation.
    async fn refresh(&self, account: &mut Account) {
        let Ok(client) = HttpClient::new() else {
            return;
        };
        let flow = crate::auth::AuthFlow::new(client);
        match flow
            .refresh_for(&self.pool, &account.uid, &account.access_token)
            .await
        {
            Ok(updated) => {
                tracing::info!("refreshed the token of {}", account.uid);
                *account = updated;
            }
            Err(err) => tracing::warn!("the token refresh failed for {}: {err}", account.uid),
        }
    }
}

/// The routines a set of matching windows asks for.
///
/// The order follows the cycle: check-in group, travel group, then growth for
/// the night window, with duplicates removed so a routine that belongs to two
/// windows runs once per day.
fn routines_for(checkin: bool, travel: bool, cat: bool) -> Vec<Routine> {
    let mut routines = Vec::new();
    let mut push = |routine: Routine| {
        if !routines.contains(&routine) {
            routines.push(routine);
        }
    };
    if checkin {
        for routine in [Routine::Checkin, Routine::Activity, Routine::Growth] {
            push(routine);
        }
    }
    if travel {
        for routine in [Routine::Travel, Routine::Box, Routine::Butler] {
            push(routine);
        }
    }
    if cat {
        push(Routine::Growth);
    }
    routines
}

/// The current local hour.
fn current_hour() -> u32 {
    chrono::Local::now()
        .format("%H")
        .to_string()
        .parse()
        .unwrap_or(0)
}

/// The local date, the cadence key for the daily welfare cycle.
fn current_date() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Builds the default hour windows for a fresh install.
#[must_use]
pub fn default_windows() -> SchedulerSettings {
    SchedulerSettings::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_windows_are_inside_a_day() {
        let windows = default_windows();
        for hour in windows
            .checkin_hours
            .iter()
            .chain(windows.travel_hours.iter())
            .chain(windows.keepalive_hours.iter())
            .chain(windows.cat_hours.iter())
        {
            assert!(*hour < 24, "{hour} is not an hour");
        }
    }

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

    #[test]
    fn each_window_names_only_its_own_routines() {
        assert_eq!(
            routines_for(true, false, false),
            vec![Routine::Checkin, Routine::Activity, Routine::Growth]
        );
        assert_eq!(
            routines_for(false, true, false),
            vec![Routine::Travel, Routine::Box, Routine::Butler]
        );
        assert_eq!(routines_for(false, false, true), vec![Routine::Growth]);
        assert_eq!(
            routines_for(true, true, true),
            vec![
                Routine::Checkin,
                Routine::Activity,
                Routine::Growth,
                Routine::Travel,
                Routine::Box,
                Routine::Butler,
            ]
        );
        assert_eq!(routines_for(false, false, false), [] as [Routine; 0]);
    }

    #[test]
    fn a_failed_routine_stays_due_for_the_next_window() {
        let scheduler = test_scheduler();
        let routines = routines_for(true, false, false);
        assert_eq!(scheduler.todo_for("u1", "2026-01-01", &routines), routines);
        // Check-in and activity succeeded, growth failed: only growth remains.
        scheduler.record_progress("u1", "2026-01-01", &[Routine::Checkin, Routine::Activity]);
        assert_eq!(
            scheduler.todo_for("u1", "2026-01-01", &routines),
            vec![Routine::Growth]
        );
        scheduler.record_progress("u1", "2026-01-01", &[Routine::Growth]);
        assert_eq!(
            scheduler.todo_for("u1", "2026-01-01", &routines),
            [] as [Routine; 0]
        );
        // A new day resets the record.
        assert_eq!(scheduler.todo_for("u1", "2026-01-02", &routines), routines);
    }
}
