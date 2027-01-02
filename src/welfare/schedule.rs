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
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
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
/// than spinning, but only when that retry is still actionable: a retry that
/// would cross the 23:30 cutoff moves to the next day's 00:05 guard, and one
/// that would cross the 08:00 window close moves to the same day's 23:00.
/// Persisted `nextAt` values therefore always name a time the scheduler can
/// act on.
#[must_use]
pub(crate) fn next_night_opening_epoch(now: &DateTime<FixedOffset>) -> i64 {
    let now_epoch = now.timestamp();
    let minute = clock::minute_of_day(now);
    let second = i64::from(now.second());
    let until_midnight = i64::from(24 * 60 - minute) * 60 - second;
    let next_guard = now_epoch
        .saturating_add(until_midnight)
        .saturating_add(i64::from(RESET_GUARD_MINUTE * 60));
    // 08:00–22:59: outside the night window; the coming 23:00 opening.
    if (NIGHT_END_HOUR * 60..NIGHT_START_HOUR * 60).contains(&minute) {
        let delta = i64::from(NIGHT_START_HOUR * 60 - minute) * 60 - second;
        return now_epoch.saturating_add(delta.max(0));
    }
    // 23:30 onward: the attempt window is closed until the next day's guard.
    if minute >= DAILY_DEADLINE_MINUTE {
        return next_guard;
    }
    // Inside the night window (23:00–23:29 or 00:00–07:59). Retry after the
    // base backoff only when that retry stays actionable; otherwise move to the
    // next opening so a persisted nextAt never names a closed window.
    let retry = now_epoch.saturating_add(backoff_secs(1));
    let retry_at =
        DateTime::from_timestamp(retry, 0).map_or(*now, |utc| utc.with_timezone(now.offset()));
    if in_night_window_at(&retry_at) && attempt_window_open(&retry_at) {
        return retry;
    }
    // After 23:25 the retry crosses the 23:30 cutoff (or midnight before the
    // 00:05 guard): wait for the next day's guard.
    if minute >= DAILY_DEADLINE_MINUTE - 5 {
        return next_guard;
    }
    // At 07:55–07:59 the retry crosses 08:00, when the night window closes;
    // the next opening is the same day's 23:00.
    let delta = i64::from(NIGHT_START_HOUR * 60 - minute) * 60 - second;
    now_epoch.saturating_add(delta.max(0))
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
        // Clamp through the attempt window, like the task scanner: a failure at
        // 23:25 with a 15-minute backoff must wait for the next 00:05 guard
        // instead of persisting a retry time the scheduler may never act on.
        attempt.next_at = next_scan_after(now, backoff_secs(attempt.failures));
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
    fn the_next_night_opening_stays_inside_an_actionable_window() {
        // 07:55–07:59 is still inside the night window, but the five-minute
        // retry crosses the 08:00 close; the next useful opening is 23:00.
        assert_eq!(
            next_night_opening_epoch(&at(2026, 12, 17, 7, 55, 0)),
            at(2026, 12, 17, 23, 0, 0).timestamp()
        );
        assert_eq!(
            next_night_opening_epoch(&at(2026, 12, 17, 7, 54, 59)),
            at(2026, 12, 17, 7, 59, 59).timestamp()
        );
        // 23:25–23:29 is still inside the night window and before the cutoff,
        // but a five-minute retry lands past 23:30; wait for the 00:05 guard.
        assert_eq!(
            next_night_opening_epoch(&at(2026, 12, 17, 23, 25, 0)),
            at(2026, 12, 18, 0, 5, 0).timestamp()
        );
        assert_eq!(
            next_night_opening_epoch(&at(2026, 12, 17, 23, 29, 59)),
            at(2026, 12, 18, 0, 5, 0).timestamp()
        );
        // A retry that still lands inside both windows keeps the base backoff.
        assert_eq!(
            next_night_opening_epoch(&at(2026, 12, 17, 23, 24, 59)),
            at(2026, 12, 17, 23, 29, 59).timestamp()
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
    fn a_failed_routine_near_the_cutoff_waits_for_the_next_opening() {
        let day = "2026-12-17";
        let now = at(2026, 12, 17, 23, 25, 0);
        let mut progress = WelfareProgress {
            day: day.to_owned(),
            ..WelfareProgress::default()
        };
        // A second failure is a 15-minute backoff, landing at 23:40.
        progress.attempts.insert(
            "travel".to_owned(),
            WelfareAttempt {
                last_at: now.timestamp() - 60,
                failures: 1,
                next_at: now.timestamp(),
            },
        );
        record_progress(&mut progress, day, &now, &[], &[], &[Routine::Travel]);
        let attempt = progress
            .attempts
            .get("travel")
            .unwrap_or_else(|| panic!("the failed routine keeps its retry state"));
        assert_eq!(attempt.failures, 2);
        assert_eq!(
            attempt.next_at,
            at(2026, 12, 18, 0, 5, 0).timestamp(),
            "a retry past the 23:30 cutoff must wait for the 00:05 guard"
        );
        // At the persisted retry instant the routine is not due yet, and the
        // scheduler's attempt window is closed until the guard.
        assert!(
            !progress
                .due_routines(day, now.timestamp() + 60)
                .contains(&Routine::Travel)
        );
        assert!(attempt_window_open(&at(2026, 12, 18, 0, 5, 0)));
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
