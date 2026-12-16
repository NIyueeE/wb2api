//! The background loop that drives the welfare cycle.
//!
//! The loop wakes once a minute and runs only the routines whose hour window
//! matches, so an operator gets a predictable daily cadence without a cron entry.
//! Accounts are staggered by a couple of seconds: a burst of simultaneous
//! requests from one host is exactly the shape the upstream's anti-bot floor
//! looks for.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::account::Account;
use crate::config::{SchedulerSettings, Settings};
use crate::error::Result;
use crate::http::HttpClient;
use crate::pool::AccountPool;
use crate::welfare::WelfareRunner;

/// How often the loop wakes.
const TICK: Duration = Duration::from_secs(60);
/// The pause between two accounts.
const ACCOUNT_STAGGER: Duration = Duration::from_secs(2);

/// The background welfare loop.
#[derive(Debug)]
pub struct Scheduler {
    /// The runtime settings.
    settings: Arc<Settings>,
    /// The pool the loop reads accounts from.
    pool: Arc<AccountPool>,
    /// The local date on which each account last ran its welfare cycle.
    ///
    /// The loop wakes every minute, and an hour window covers sixty wakes. One
    /// cycle per account per day is the intended cadence; this memory stops the
    /// remaining wakes in the same window from repeating every routine.
    last_cycle: Mutex<HashMap<String, String>>,
}

impl Scheduler {
    /// Builds a scheduler over a pool.
    #[must_use]
    pub fn new(settings: Arc<Settings>, pool: Arc<AccountPool>) -> Self {
        Self {
            settings,
            pool,
            last_cycle: Mutex::new(HashMap::new()),
        }
    }

    /// Runs the loop until `shutdown` is cancelled.
    ///
    /// # Errors
    ///
    /// Returns an error only when the account store cannot be read at startup.
    pub async fn run(&self, shutdown: CancellationToken) -> Result<()> {
        if !self.settings.welfare_enabled {
            tracing::info!("the welfare loop is disabled (WB_WELFARE_ENABLED=false)");
            return Ok(());
        }
        tracing::info!(
            "the welfare loop is running; check-in hours {:?}",
            self.settings.scheduler.checkin_hours
        );
        loop {
            tokio::select! {
                () = shutdown.cancelled() => {
                    tracing::info!("the welfare loop is stopping");
                    return Ok(());
                }
                () = tokio::time::sleep(TICK) => {}
            }
            if let Err(err) = self.cycle().await {
                tracing::warn!("a welfare cycle failed: {err}");
            }
        }
    }

    /// Runs one cycle over every task-enabled account.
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

        let accounts: Vec<Account> = self
            .pool
            .store()?
            .task_accounts()
            .into_iter()
            .cloned()
            .collect();
        if accounts.is_empty() {
            tracing::debug!("no task-enabled accounts; skipping the cycle");
            return Ok(());
        }

        let client = HttpClient::new()?;
        let runner = WelfareRunner::with_gap(client, self.settings.welfare_gap);
        let today = current_date();
        for (index, mut account) in accounts.into_iter().enumerate() {
            if index > 0 {
                tokio::time::sleep(ACCOUNT_STAGGER).await;
            }
            if account.realm_enum() != crate::realm::Realm::Cn {
                continue;
            }
            if !account.enabled {
                continue;
            }
            if run_keepalive && account.needs_refresh() {
                self.refresh(&mut account).await;
            }
            // A parked account is skipped, and so is one the upstream has already
            // restricted: an unattended probe would only confirm the block. The
            // token refresh above runs first so a time-expired credential gets
            // its chance to return to the pool.
            if !account.is_ready() {
                tracing::debug!("skipping {}: {}", account.uid, account.unavailable_reason());
                continue;
            }
            let should_run = run_checkin || run_travel || run_cat;
            if !should_run {
                continue;
            }
            let already_ran = self
                .last_cycle
                .lock()
                .is_ok_and(|runs| runs.get(&account.uid) == Some(&today));
            if already_ran {
                tracing::debug!("{} already ran today", account.uid);
                continue;
            }
            let claim = run_checkin;
            let uid = account.uid.clone();
            // The cycle logs its own outcome, which is what keeps a manually
            // triggered run and a scheduled one indistinguishable in the log.
            let _ = crate::welfare::run_account(
                &self.pool,
                &runner,
                account,
                &crate::welfare::WelfarePlan::full(claim),
            )
            .await;
            if let Ok(mut runs) = self.last_cycle.lock() {
                runs.insert(uid, today.clone());
            }
        }
        Ok(())
    }

    /// Refreshes one account's token, persisting the rotation.
    async fn refresh(&self, account: &mut Account) {
        let Ok(client) = HttpClient::new() else {
            return;
        };
        let flow = crate::auth::AuthFlow::new(client);
        match flow.refresh(account).await {
            Ok(()) => {
                tracing::info!("refreshed the token of {}", account.uid);
                if let Err(err) = self.pool.update(&account.uid, |stored| {
                    *stored = account.clone();
                }) {
                    tracing::warn!("cannot persist the refreshed token: {err}");
                }
            }
            Err(err) => {
                tracing::warn!("the token refresh failed for {}: {err}", account.uid);
                if account.token_expired
                    && let Err(err) = self.pool.update(&account.uid, |stored| {
                        stored.token_expired = true;
                    })
                {
                    tracing::warn!(
                        "cannot persist the expired token state of {}: {err}",
                        account.uid
                    );
                }
            }
        }
    }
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
}
