//! The background loop that drives the welfare cycle.
//!
//! The loop wakes once a minute and runs only the routines whose hour window
//! matches, so an operator gets a predictable daily cadence without a cron entry.
//! Accounts are staggered by a couple of seconds: a burst of simultaneous
//! requests from one host is exactly the shape the upstream's anti-bot floor
//! looks for.

use std::sync::Arc;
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
}

impl Scheduler {
    /// Builds a scheduler over a pool.
    #[must_use]
    pub fn new(settings: Arc<Settings>, pool: Arc<AccountPool>) -> Self {
        Self { settings, pool }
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
        if !run_checkin && !run_travel && !run_keepalive {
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
        for (index, mut account) in accounts.into_iter().enumerate() {
            if index > 0 {
                tokio::time::sleep(ACCOUNT_STAGGER).await;
            }
            if account.realm_enum() != crate::realm::Realm::Cn {
                continue;
            }
            // A parked account is skipped, and so is one the upstream has already
            // restricted: an unattended probe would only confirm the block.
            if !account.is_ready() {
                tracing::debug!("skipping {}: {}", account.uid, account.unavailable_reason());
                continue;
            }
            if run_keepalive && account.needs_refresh() {
                self.refresh(&mut account).await;
            }
            let should_run = run_checkin || run_travel;
            if !should_run {
                continue;
            }
            let claim = run_checkin;
            match runner.run(&mut account, claim).await {
                Ok(report) => {
                    for line in &report.logs {
                        tracing::info!("[{}] {line}", account.uid);
                    }
                    if let Err(err) = self.pool.update(&account.uid, |stored| {
                        stored.last_checkin.clone_from(&account.last_checkin);
                        stored
                            .last_activity_report
                            .clone_from(&account.last_activity_report);
                    }) {
                        tracing::warn!("cannot persist {} after the cycle: {err}", account.uid);
                    }
                }
                Err(err) => tracing::warn!("the welfare cycle failed for {}: {err}", account.uid),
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
            Err(err) => tracing::warn!("the token refresh failed for {}: {err}", account.uid),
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
