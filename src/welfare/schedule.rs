//! The internal welfare schedule: Beijing-day due state, retries and the one
//! upstream window that actually has a fixed clock.
//!
//! There is no operator-facing hour table. A routine is due when its Beijing
//! day has reset, it has not succeeded today, and its retry backoff has
//! elapsed. The scheduler catches up whatever is still possible when the
//! process starts late, and retries failures until the daily cutoff. The only
//! clock constraint kept is the upstream night window (23:00–08:00 Beijing) for
//! the `black_cat` growth task.
//!
//! Progress lives on the account file so a restart does not lose it; the
//! upstream remains the final truth because every routine is idempotent (or
//! checks its own state) and a repeated attempt is safe.

use std::collections::HashMap;

use chrono::{DateTime, FixedOffset, Timelike};
use serde::{Deserialize, Serialize};

use super::Routine;
use crate::clock;
use crate::welfare::ledger::TaskLedger;

/// The first minute after midnight at which daily routines may start.
///
/// Five minutes keeps the gateway from racing the upstream's own 00:00 reset;
/// a failure after this point is retried by the normal backoff instead of
/// waiting for another fixed hour.
pub(crate) const RESET_GUARD_MINUTE: u32 = 5;

/// The last minute at which a daily routine may start (23:30 Beijing).
///
/// Thirty minutes before the next reset leaves room for a running routine to
/// finish and avoids starting a new one into the reset boundary. Anything not
/// done by then is left for the next Beijing day; the upstream would reset it
/// anyway.
pub(crate) const DAILY_DEADLINE_MINUTE: u32 = 23 * 60 + 30;

/// The night window's opening hour (Beijing), when night-only tasks count.
const NIGHT_START_HOUR: u32 = 23;

/// The night window's ending hour (Beijing, exclusive).
const NIGHT_END_HOUR: u32 = 8;

/// Retry delays after consecutive failures: 5m, 15m, 30m, 1h, then 2h.
const BACKOFF_SECS: [i64; 5] = [5 * 60, 15 * 60, 30 * 60, 60 * 60, 120 * 60];

/// How often the growth-task scanner checks the live task list.
///
/// Growth tasks are mostly one-time or limited campaigns, so they must not be
/// tied to the once-per-day routine schedule. Fifteen minutes keeps a newly
/// published task discoverable well inside its validity window while leaving
/// the upstream's anti-bot pacing untouched.
pub(crate) const TASK_SCAN_INTERVAL_SECS: i64 = 15 * 60;

/// One routine's retry state for the current Beijing day.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WelfareAttempt {
    /// Unix seconds of the most recent attempt, or `0`.
    pub last_at: i64,
    /// Consecutive failed attempts today.
    pub failures: u32,
    /// Unix seconds before which the routine must not be retried.
    pub next_at: i64,
}

/// Per-account welfare progress for the current Beijing day.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WelfareProgress {
    /// The Beijing date (`YYYY-MM-DD`) this progress belongs to.
    pub day: String,
    /// Routine names that fully succeeded on that date.
    pub done: Vec<String>,
    /// Retry state for routines that have not completed yet.
    pub attempts: HashMap<String, WelfareAttempt>,
    /// Persistent growth-task ledger and scanner state. It survives the
    /// Beijing-day reset: one-time tasks cannot be claimed again, so their
    /// history must outlive the daily progress block.
    #[serde(default, skip_serializing_if = "TaskLedger::is_empty")]
    pub task_ledger: TaskLedger,
}

impl WelfareProgress {
    /// Whether the whole block is empty, so account files stay clean.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.day.is_empty()
            && self.done.is_empty()
            && self.attempts.is_empty()
            && self.task_ledger.is_empty()
    }

    /// Starts a fresh day's progress, clearing yesterday's routine state.
    ///
    /// The task ledger is deliberately left alone: one-time tasks are account
    /// history, not daily work.
    pub fn reset_for_day(&mut self, day: &str) {
        if self.day != day {
            day.clone_into(&mut self.day);
            self.done.clear();
            self.attempts.clear();
        }
    }

    /// Whether the next growth-task scan is due at `now_secs`.
    #[must_use]
    pub fn task_scan_due(&self, now_secs: i64) -> bool {
        self.task_ledger.scan_due(now_secs)
    }

    /// Whether one routine already succeeded on `day`.
    #[must_use]
    pub fn is_done(&self, day: &str, routine: Routine) -> bool {
        self.day == day && self.done.iter().any(|name| name == routine.name())
    }

    /// The routines that are due for this account at `now_secs`.
    ///
    /// Completed routines are skipped for the rest of the Beijing day; a
    /// failed or deferred routine is skipped until its `next_at`; a new day
    /// ignores all previous state and makes every routine due again.
    #[must_use]
    pub fn due_routines(&self, day: &str, now_secs: i64) -> Vec<Routine> {
        Routine::ALL
            .iter()
            .copied()
            .filter(|routine| {
                if self.is_done(day, *routine) {
                    return false;
                }
                if self.day == day
                    && self
                        .attempts
                        .get(routine.name())
                        .is_some_and(|attempt| attempt.next_at > now_secs)
                {
                    return false;
                }
                true
            })
            .collect()
    }
}

/// Whether the ordinary attempt window is open at `now` (Beijing time).
#[must_use]
pub(crate) fn attempt_window_open(now: &DateTime<FixedOffset>) -> bool {
    let minute = clock::minute_of_day(now);
    (RESET_GUARD_MINUTE..DAILY_DEADLINE_MINUTE).contains(&minute)
}

/// Whether the upstream's night-only tasks count at `now` (Beijing time).
///
/// The window is 23:00–08:00 Beijing; 08:00 itself is outside it.
#[must_use]
pub fn in_night_window_at(now: &DateTime<FixedOffset>) -> bool {
    let hour = clock::hour(now);
    !(NIGHT_END_HOUR..NIGHT_START_HOUR).contains(&hour)
}

/// The retry delay after `failures` consecutive failures.
#[must_use]
pub(crate) fn backoff_secs(failures: u32) -> i64 {
    let last = BACKOFF_SECS.len().saturating_sub(1);
    let index = usize::try_from(failures.saturating_sub(1))
        .unwrap_or(last)
        .min(last);
    BACKOFF_SECS[index]
}

/// The Unix instant of the next night-window opening at or after `now`.
///
/// Outside the night window this is the coming 23:00 Beijing; after the daily
/// deadline it is the next day's 00:05 guard. If a caller somehow defers work
/// while the window is already open, it retries after the base backoff rather
/// than spinning.
#[must_use]
pub(crate) fn next_night_opening_epoch(now: &DateTime<FixedOffset>) -> i64 {
    let now_epoch = now.timestamp();
    let minute = clock::minute_of_day(now);
    let second = i64::from(now.second());
    if (NIGHT_END_HOUR * 60..NIGHT_START_HOUR * 60).contains(&minute) {
        let delta = i64::from(NIGHT_START_HOUR * 60 - minute) * 60 - second;
        return now_epoch.saturating_add(delta.max(0));
    }
    if minute >= DAILY_DEADLINE_MINUTE {
        let until_midnight = i64::from(24 * 60 - minute) * 60 - second;
        return now_epoch
            .saturating_add(until_midnight)
            .saturating_add(i64::from(RESET_GUARD_MINUTE * 60));
    }
    now_epoch.saturating_add(backoff_secs(1))
}

/// The Unix instant of the next ordinary attempt-window opening at or after
/// `now`, when `now` itself is outside the window.
///
/// Before 00:05 this is the same day's guard; from 23:30 onward it is the
/// next day's guard. The caller only passes a time outside the window.
fn next_attempt_opening_epoch(now: &DateTime<FixedOffset>) -> i64 {
    let minute = clock::minute_of_day(now);
    let second = i64::from(now.second());
    if minute < RESET_GUARD_MINUTE {
        now.timestamp().saturating_add(
            i64::from(RESET_GUARD_MINUTE - minute)
                .saturating_mul(60)
                .saturating_sub(second),
        )
    } else {
        let until_midnight = i64::from(24 * 60 - minute)
            .saturating_mul(60)
            .saturating_sub(second);
        now.timestamp()
            .saturating_add(until_midnight)
            .saturating_add(i64::from(RESET_GUARD_MINUTE * 60))
    }
}

/// The first instant at or after `now + delay_secs` when a scan may run.
///
/// A candidate outside the 00:05–23:30 attempt window moves to the next
/// opening, so persisted `nextAt` values name a time the scheduler can
/// actually act on instead of an instant during the closed window.
#[must_use]
pub(crate) fn next_scan_after(now: &DateTime<FixedOffset>, delay_secs: i64) -> i64 {
    let candidate = DateTime::from_timestamp(now.timestamp().saturating_add(delay_secs), 0)
        .map_or(*now, |utc| utc.with_timezone(now.offset()));
    if attempt_window_open(&candidate) {
        candidate.timestamp()
    } else {
        next_attempt_opening_epoch(&candidate)
    }
}

/// Applies one cycle's outcome to the persistent progress block.
///
/// Only the five daily routines are recorded. Growth tasks have their own
/// ledger and scanner state, so a growth result must not enter `done` or
/// `attempts`; legacy `growth` entries are dropped when the block is next
/// written. `completed` routines are remembered for the day, `deferred`
/// routines wait for the next night opening, and `failed` routines back off.
/// The day is reset first when it changed, so an attempt that starts just
/// before midnight cannot mark tomorrow's routines as done.
pub fn record_progress(
    progress: &mut WelfareProgress,
    day: &str,
    now: &DateTime<FixedOffset>,
    completed: &[Routine],
    deferred: &[Routine],
    failed: &[Routine],
) {
    progress.reset_for_day(day);
    progress.done.retain(|name| name != Routine::Growth.name());
    progress.attempts.remove(Routine::Growth.name());
    let now_secs = now.timestamp();
    for routine in completed
        .iter()
        .filter(|routine| Routine::DAILY.contains(routine))
    {
        let name = routine.name();
        if !progress.done.iter().any(|existing| existing == name) {
            progress.done.push(name.to_owned());
        }
        progress.attempts.remove(name);
    }
    for routine in deferred
        .iter()
        .filter(|routine| Routine::DAILY.contains(routine))
    {
        let name = routine.name();
        if progress.done.iter().any(|existing| existing == name) {
            continue;
        }
        let attempt = progress.attempts.entry(name.to_owned()).or_default();
        attempt.last_at = now_secs;
        attempt.failures = 0;
        attempt.next_at = next_night_opening_epoch(now);
    }
    for routine in failed
        .iter()
        .filter(|routine| Routine::DAILY.contains(routine))
    {
        let name = routine.name();
        if progress.done.iter().any(|existing| existing == name) {
            continue;
        }
        let attempt = progress.attempts.entry(name.to_owned()).or_default();
        attempt.last_at = now_secs;
        attempt.failures = attempt.failures.saturating_add(1);
        attempt.next_at = now_secs.saturating_add(backoff_secs(attempt.failures));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> DateTime<FixedOffset> {
        clock::from_parts(year, month, day, hour, minute, second)
            .unwrap_or_else(|| panic!("valid Beijing timestamp"))
    }

    #[test]
    fn the_attempt_window_starts_after_the_reset_guard_and_closes_before_midnight() {
        assert!(!attempt_window_open(&at(2026, 12, 17, 0, 4, 59)));
        assert!(attempt_window_open(&at(2026, 12, 17, 0, 5, 0)));
        assert!(attempt_window_open(&at(2026, 12, 17, 23, 29, 59)));
        assert!(!attempt_window_open(&at(2026, 12, 17, 23, 30, 0)));
    }

    #[test]
    fn the_night_window_is_beijing_23_to_08() {
        assert!(!in_night_window_at(&at(2026, 12, 17, 22, 59, 59)));
        assert!(in_night_window_at(&at(2026, 12, 17, 23, 0, 0)));
        assert!(in_night_window_at(&at(2026, 12, 18, 0, 0, 0)));
        assert!(in_night_window_at(&at(2026, 12, 18, 7, 59, 59)));
        assert!(!in_night_window_at(&at(2026, 12, 18, 8, 0, 0)));
    }

    #[test]
    fn the_next_night_opening_is_23_or_the_reset_guard() {
        assert_eq!(
            next_night_opening_epoch(&at(2026, 12, 17, 10, 0, 0)),
            at(2026, 12, 17, 23, 0, 0).timestamp()
        );
        assert_eq!(
            next_night_opening_epoch(&at(2026, 12, 17, 22, 59, 59)),
            at(2026, 12, 17, 23, 0, 0).timestamp()
        );
        assert_eq!(
            next_night_opening_epoch(&at(2026, 12, 17, 23, 35, 0)),
            at(2026, 12, 18, 0, 5, 0).timestamp()
        );
    }

    #[test]
    fn next_scan_times_land_inside_the_attempt_window() {
        assert_eq!(
            next_scan_after(&at(2026, 12, 17, 23, 25, 0), 15 * 60),
            at(2026, 12, 18, 0, 5, 0).timestamp()
        );
        assert_eq!(
            next_scan_after(&at(2026, 12, 17, 23, 20, 0), 5 * 60),
            at(2026, 12, 17, 23, 25, 0).timestamp()
        );
        assert_eq!(
            next_scan_after(&at(2026, 12, 17, 0, 2, 0), 5 * 60),
            at(2026, 12, 17, 0, 7, 0).timestamp()
        );
        assert_eq!(
            next_scan_after(&at(2026, 12, 17, 23, 40, 0), 5 * 60),
            at(2026, 12, 18, 0, 5, 0).timestamp()
        );
    }

    #[test]
    fn retry_backoff_grows_then_caps() {
        assert_eq!(backoff_secs(0), 5 * 60);
        assert_eq!(backoff_secs(1), 5 * 60);
        assert_eq!(backoff_secs(2), 15 * 60);
        assert_eq!(backoff_secs(3), 30 * 60);
        assert_eq!(backoff_secs(4), 60 * 60);
        assert_eq!(backoff_secs(5), 120 * 60);
        assert_eq!(backoff_secs(99), 120 * 60);
    }

    #[test]
    fn a_failed_routine_backs_off_and_a_completed_one_clears_its_retry() {
        let day = "2026-12-17";
        let now = at(2026, 12, 17, 0, 5, 0);
        let mut progress = WelfareProgress::default();
        record_progress(
            &mut progress,
            day,
            &now,
            &[Routine::Checkin],
            &[],
            &[Routine::Travel],
        );
        assert!(progress.is_done(day, Routine::Checkin));
        assert!(!progress.is_done(day, Routine::Travel));
        assert_eq!(
            progress
                .attempts
                .get("travel")
                .map(|attempt| attempt.next_at),
            Some(now.timestamp() + 5 * 60)
        );
        let due = progress.due_routines(day, now.timestamp());
        assert!(!due.contains(&Routine::Checkin));
        assert!(!due.contains(&Routine::Travel));
        assert!(due.contains(&Routine::Activity));
        assert!(
            !progress
                .due_routines(day, now.timestamp() + 5 * 60 - 1)
                .contains(&Routine::Travel)
        );
        assert!(
            progress
                .due_routines(day, now.timestamp() + 5 * 60)
                .contains(&Routine::Travel)
        );

        let later = at(2026, 12, 17, 0, 10, 0);
        record_progress(&mut progress, day, &later, &[Routine::Travel], &[], &[]);
        assert!(progress.is_done(day, Routine::Travel));
        assert!(!progress.attempts.contains_key("travel"));
    }

    #[test]
    fn growth_results_stay_out_of_daily_progress() {
        let day = "2026-12-17";
        let now = at(2026, 12, 17, 10, 0, 0);
        let mut progress = WelfareProgress::default();
        record_progress(
            &mut progress,
            day,
            &now,
            &[Routine::Checkin, Routine::Growth],
            &[Routine::Growth],
            &[Routine::Growth],
        );
        assert!(progress.done.iter().any(|name| name == "checkin"));
        assert!(!progress.done.iter().any(|name| name == "growth"));
        assert!(!progress.attempts.contains_key("growth"));
    }

    #[test]
    fn a_new_beijing_day_keeps_the_task_ledger() {
        let mut progress = WelfareProgress::default();
        let day = "2026-12-17";
        let now = at(2026, 12, 17, 12, 0, 0);
        progress.task_ledger.scan.next_at = 1_800_000_000;
        record_progress(&mut progress, day, &now, &[Routine::Checkin], &[], &[]);
        let next = at(2026, 12, 18, 0, 5, 0);
        record_progress(
            &mut progress,
            "2026-12-18",
            &next,
            &[Routine::Activity],
            &[],
            &[],
        );
        assert_eq!(progress.task_ledger.scan.next_at, 1_800_000_000);
        assert_eq!(progress.day, "2026-12-18");
    }

    #[test]
    fn a_new_beijing_day_resets_done_and_attempts() {
        let mut progress = WelfareProgress::default();
        let day = "2026-12-17";
        let now = at(2026, 12, 17, 12, 0, 0);
        record_progress(
            &mut progress,
            day,
            &now,
            &[Routine::Checkin],
            &[],
            &[Routine::Travel],
        );
        assert!(progress.attempts.contains_key("travel"));
        assert!(
            !progress
                .due_routines(day, now.timestamp())
                .contains(&Routine::Checkin)
        );
        let next = "2026-12-18";
        let next_now = at(2026, 12, 18, 0, 5, 0);
        assert_eq!(
            progress.due_routines(next, next_now.timestamp()),
            Routine::ALL.to_vec()
        );
        record_progress(
            &mut progress,
            next,
            &next_now,
            &[Routine::Checkin],
            &[],
            &[],
        );
        assert_eq!(progress.day, next);
        assert!(progress.done.iter().any(|name| name == "checkin"));
        assert!(!progress.attempts.contains_key("travel"));
    }
}
