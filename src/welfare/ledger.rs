//! Persistent per-account growth-task ledger.
//!
//! Daily welfare progress resets each Beijing day, but growth tasks are mostly
//! one-time or limited campaigns: once an account has claimed one, the
//! upstream will never offer it again. The ledger therefore remembers every
//! task the account has seen, its current upstream state, when it was claimed
//! and whether it is still present in the live task list. The scan state in the
//! same block schedules the frequent task-list check independently of the
//! daily routine schedule.

use std::collections::HashSet;

use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};

use super::tasks::{GrowthTask, spec_for};

/// How many retired task records one account keeps.
///
/// Absent unclaimed records are dropped first, then absent claimed history.
/// Records still present in the live task list are never evicted for this
/// cap: losing a currently claimable task is worse than an oversized ledger.
/// Campaigns retire over time, so a normal account still settles below the
/// cap.
const MAX_ENTRIES: usize = 120;

/// How a task can be completed.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum TaskDisposition {
    /// The gateway can accept, light and claim it with desktop-shaped events.
    Auto,
    /// The progress needs a real desktop-client action.
    Desktop,
    /// The progress needs a real-world action (`WeChat`, donation, ...).
    Manual,
    /// The code is not understood; it is shown but not touched.
    #[default]
    Unknown,
}

/// One task as the account has seen it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskRecord {
    /// The upstream task code.
    pub code: String,
    /// The live display title.
    pub title: String,
    /// The live instruction text.
    pub description: String,
    /// The live credit reward.
    pub reward: u32,
    /// The live target count.
    pub target: u32,
    /// The live current count.
    pub progress: u32,
    /// The current task status: the upstream `accept_status`
    /// (`not_accepted`, `accepted`, ...) with local progress/claim
    /// observations applied (`completed`, `claimed`).
    pub status: String,
    /// The upstream `task_type` (`single`, `auto`, ...).
    pub task_type: String,
    /// How the gateway can handle this task.
    pub disposition: TaskDisposition,
    /// The live deep link.
    pub jump_url: String,
    /// The campaign start, when the upstream supplied one.
    pub valid_start: Option<i64>,
    /// The campaign end, when the upstream supplied one.
    pub valid_end: Option<i64>,
    /// Whether the upstream currently locks the task.
    pub locked: bool,
    /// Whether the latest live scan returned this task.
    pub present: bool,
    /// Unix seconds when this account first saw the task.
    pub first_seen_at: i64,
    /// Unix seconds when the latest scan saw the task.
    pub last_seen_at: i64,
    /// Unix seconds when the gateway observed the task claimed.
    pub claimed_at: Option<i64>,
}

/// The schedule state of the growth-task scanner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskScanState {
    /// Unix seconds of the latest scan attempt, or `0`.
    pub last_at: i64,
    /// Whether the latest scan completed without a failed routine.
    pub last_ok: bool,
    /// Unix seconds before which the next scan should not run.
    pub next_at: i64,
    /// Consecutive scan failures.
    pub failures: u32,
    /// The last failure line, when there was one.
    pub last_error: String,
}

impl TaskScanState {
    /// Whether every field is still at its default.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.last_at == 0
            && !self.last_ok
            && self.next_at == 0
            && self.failures == 0
            && self.last_error.is_empty()
    }
}

/// The account's persistent growth-task ledger and scanner state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskLedger {
    /// Tasks the account has seen, newest state per code.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<TaskRecord>,
    /// When the scanner last ran and when it may run again.
    #[serde(default, skip_serializing_if = "TaskScanState::is_empty")]
    pub scan: TaskScanState,
}

impl TaskLedger {
    /// Whether the ledger and its scanner state are both empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.scan.is_empty()
    }

    /// Whether the next growth-task scan is due.
    #[must_use]
    pub fn scan_due(&self, now_secs: i64) -> bool {
        self.scan.next_at <= now_secs
    }

    /// Applies one live task-list answer to the ledger.
    ///
    /// Tasks present in the answer are updated and marked present; records
    /// missing from it are kept as history but marked absent. A claimed task
    /// is terminal: it keeps the first claim timestamp the gateway observed and
    /// a later stale list cannot regress its status or progress, so one-time
    /// history is not erased by a pre-claim cache answer.
    pub fn observe(&mut self, tasks: &[GrowthTask], now: DateTime<FixedOffset>) {
        let now_secs = now.timestamp();
        let seen: HashSet<&str> = tasks.iter().map(|task| task.code.as_str()).collect();
        for task in tasks {
            let disposition = disposition_for(task);
            let valid_start = task.valid_start.map(|at| at.timestamp());
            let valid_end = task.valid_end.map(|at| at.timestamp());
            if let Some(entry) = self
                .entries
                .iter_mut()
                .find(|entry| entry.code == task.code)
            {
                let claimed = entry.claimed_at.is_some() || task.status == "claimed";
                entry.title.clone_from(&task.name);
                entry.description.clone_from(&task.description);
                entry.reward = task.reward_credit;
                entry.target = task.target;
                entry.progress = if claimed { task.target } else { task.current };
                if claimed {
                    "claimed".clone_into(&mut entry.status);
                } else {
                    entry.status.clone_from(&task.status);
                }
                entry.task_type.clone_from(&task.task_type);
                entry.disposition = disposition;
                entry.jump_url.clone_from(&task.jump_url);
                entry.valid_start = valid_start;
                entry.valid_end = valid_end;
                entry.locked = task.locked;
                entry.present = true;
                entry.last_seen_at = now_secs;
                if claimed {
                    entry.claimed_at.get_or_insert(now_secs);
                }
            } else {
                let claimed = task.status == "claimed";
                self.entries.push(TaskRecord {
                    code: task.code.clone(),
                    title: task.name.clone(),
                    description: task.description.clone(),
                    reward: task.reward_credit,
                    target: task.target,
                    progress: if claimed { task.target } else { task.current },
                    status: if claimed {
                        "claimed".to_owned()
                    } else {
                        task.status.clone()
                    },
                    task_type: task.task_type.clone(),
                    disposition,
                    jump_url: task.jump_url.clone(),
                    valid_start,
                    valid_end,
                    locked: task.locked,
                    present: true,
                    first_seen_at: now_secs,
                    last_seen_at: now_secs,
                    claimed_at: claimed.then_some(now_secs),
                });
            }
        }
        for entry in &mut self.entries {
            if !seen.contains(entry.code.as_str()) {
                entry.present = false;
            }
        }
        while self.entries.len() > MAX_ENTRIES {
            let index = self
                .entries
                .iter()
                .position(|entry| !entry.present && entry.claimed_at.is_none())
                .or_else(|| self.entries.iter().position(|entry| !entry.present));
            let Some(index) = index else {
                break;
            };
            self.entries.remove(index);
        }
    }

    /// Records a successful claim for a task the ledger already knows.
    pub fn mark_claimed(&mut self, code: &str, now: DateTime<FixedOffset>) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.code == code) {
            "claimed".clone_into(&mut entry.status);
            entry.progress = entry.target.max(entry.progress);
            entry.present = true;
            entry.last_seen_at = now.timestamp();
            if entry.claimed_at.is_none() {
                entry.claimed_at = Some(now.timestamp());
            }
        }
    }

    /// Records observed progress when the upstream accepted an event batch.
    pub fn mark_progress(&mut self, code: &str, current: u32, status: &str) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.code == code) {
            if entry.claimed_at.is_some() || entry.status == "claimed" {
                return;
            }
            entry.progress = current;
            status.clone_into(&mut entry.status);
        }
    }
}

/// Classifies how the gateway can handle a live task.
fn disposition_for(task: &GrowthTask) -> TaskDisposition {
    if let Some(spec) = spec_for(&task.code) {
        if !spec.unforgeable_reason.is_empty() {
            TaskDisposition::Manual
        } else if spec.desktop_only {
            TaskDisposition::Desktop
        } else {
            TaskDisposition::Auto
        }
    } else if task.expert().is_some() {
        TaskDisposition::Auto
    } else {
        TaskDisposition::Unknown
    }
}

#[cfg(test)]
mod tests {
    use chrono::Duration;

    use super::*;

    fn at(epoch: i64) -> DateTime<FixedOffset> {
        DateTime::from_timestamp(epoch, 0)
            .unwrap_or_else(|| panic!("timestamp"))
            .with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap_or_else(|| panic!("offset")))
    }

    fn task(code: &str, name: &str, status: &str) -> GrowthTask {
        GrowthTask {
            code: code.to_owned(),
            name: name.to_owned(),
            jump_url: String::new(),
            description: String::new(),
            status: status.to_owned(),
            task_type: "single".to_owned(),
            current: 0,
            target: 1,
            reward_credit: 50,
            valid_start: None,
            valid_end: None,
            locked: false,
        }
    }

    #[test]
    fn observed_tasks_keep_identity_and_claim_history() {
        let mut ledger = TaskLedger::default();
        let now = at(1_800_000_000);
        let first = task("first_buddy", "领取一只 Buddy", "accepted");
        ledger.observe(std::slice::from_ref(&first), now);
        assert_eq!(ledger.entries.len(), 1);
        let entry = &ledger.entries[0];
        assert_eq!(entry.disposition, TaskDisposition::Auto);
        assert!(entry.present);
        assert_eq!(entry.first_seen_at, now.timestamp());

        ledger.mark_claimed("first_buddy", now);
        assert_eq!(ledger.entries[0].status, "claimed");
        assert_eq!(ledger.entries[0].claimed_at, Some(now.timestamp()));

        let later = now + Duration::minutes(10);
        ledger.observe(&[task("first_buddy", "领取一只 Buddy", "claimed")], later);
        assert_eq!(ledger.entries[0].first_seen_at, now.timestamp());
        assert_eq!(ledger.entries[0].last_seen_at, later.timestamp());
        assert_eq!(ledger.entries[0].claimed_at, Some(now.timestamp()));
    }

    #[test]
    fn a_missing_task_stays_as_history_and_is_marked_absent() {
        let mut ledger = TaskLedger::default();
        let now = at(1_800_000_000);
        ledger.observe(&[task("first_buddy", "领取一只 Buddy", "claimed")], now);
        ledger.observe(&[], now + Duration::minutes(15));
        assert_eq!(ledger.entries.len(), 1);
        assert!(!ledger.entries[0].present);
        assert_eq!(ledger.entries[0].claimed_at, Some(now.timestamp()));
    }

    #[test]
    fn a_claimed_task_cannot_regress_on_a_stale_scan() {
        let mut ledger = TaskLedger::default();
        let now = at(1_800_000_000);
        ledger.observe(&[task("first_buddy", "领取一只 Buddy", "accepted")], now);
        ledger.mark_claimed("first_buddy", now);
        ledger.mark_progress("first_buddy", 0, "accepted");
        assert_eq!(ledger.entries[0].status, "claimed");
        assert_eq!(ledger.entries[0].progress, ledger.entries[0].target);

        let stale = task("first_buddy", "领取一只 Buddy", "accepted");
        ledger.observe(&[stale], now + Duration::minutes(15));
        let entry = &ledger.entries[0];
        assert_eq!(entry.status, "claimed");
        assert_eq!(entry.progress, entry.target);
        assert_eq!(entry.claimed_at, Some(now.timestamp()));
        assert!(entry.present);

        ledger.observe(&[], now + Duration::minutes(30));
        let entry = &ledger.entries[0];
        assert_eq!(entry.status, "claimed");
        assert_eq!(entry.claimed_at, Some(now.timestamp()));
        assert!(!entry.present);
    }

    #[test]
    fn an_upstream_claimed_task_reads_as_fully_progressed() {
        let mut ledger = TaskLedger::default();
        let now = at(1_800_000_000);
        let mut claimed = task("chat_5", "发起 5 次对话", "claimed");
        claimed.target = 5;
        claimed.current = 0;
        ledger.observe(&[claimed], now);
        let entry = &ledger.entries[0];
        assert_eq!(entry.status, "claimed");
        assert_eq!(entry.progress, 5);
        assert_eq!(entry.claimed_at, Some(now.timestamp()));
    }

    #[test]
    fn dispositions_distinguish_auto_desktop_manual_and_unknown() {
        let mut ledger = TaskLedger::default();
        let now = at(1_800_000_000);
        ledger.observe(
            &[
                task("first_buddy", "领取一只 Buddy", "accepted"),
                task("Buddy_APP_Click", "发现应用", "accepted"),
                task("wb_finder_follow", "关注公众号", "accepted"),
                task("future_task", "未来任务", "accepted"),
            ],
            now,
        );
        let disposition = |code: &str| {
            ledger
                .entries
                .iter()
                .find(|entry| entry.code == code)
                .map(|entry| entry.disposition)
        };
        assert_eq!(disposition("first_buddy"), Some(TaskDisposition::Auto));
        assert_eq!(
            disposition("Buddy_APP_Click"),
            Some(TaskDisposition::Desktop)
        );
        assert_eq!(
            disposition("wb_finder_follow"),
            Some(TaskDisposition::Manual)
        );
        assert_eq!(disposition("future_task"), Some(TaskDisposition::Unknown));
    }

    #[test]
    fn the_scan_state_is_due_until_a_next_time_is_set() {
        let mut ledger = TaskLedger::default();
        assert!(ledger.scan_due(100));
        ledger.scan.next_at = 200;
        assert!(!ledger.scan_due(100));
        assert!(ledger.scan_due(200));
    }
}
