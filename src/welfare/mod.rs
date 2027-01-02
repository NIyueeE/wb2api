//! The welfare cycle: one account, one pass, every routine.
//!
//! The runner sequences the routines with a gap between upstream calls, because
//! the upstream's anti-bot floor is roughly one request per second per account.
//! It stops early on the routines that would be wasted work: an enterprise
//! account has no growth system, and a task that is already claimed needs
//! nothing.

mod business;
pub mod events;
pub mod ledger;
pub mod routines;
pub mod schedule;
pub mod tasks;

pub use ledger::{TaskDisposition, TaskLedger, TaskRecord, TaskScanState};
pub use schedule::{WelfareAttempt, WelfareProgress};

use std::sync::LazyLock;
use std::time::Duration;

use chrono::{DateTime, FixedOffset};

use crate::account::Account;
use crate::catalog::ModelChoice;
use crate::clock;
use crate::error::Result;
use crate::http::HttpClient;
use crate::welfare::routines::{ActivityReport, BuddyBox, CatTravel, Checkin, StreakButler};
use crate::welfare::tasks::{GrowthClient, GrowthTask, TaskKind, TaskSpec};

/// The pause between two upstream calls.
const DEFAULT_GAP: Duration = Duration::from_millis(1000);

/// Serialises whole welfare cycles across the scheduler and manual routes.
///
/// Two cycles reading the same "not checked in / tasks open" state would both
/// POST the same daily actions. The lock is process-local; a second gateway
/// process on the same accounts directory is already outside the storage
/// contract.
pub(crate) static RUN_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

/// How long to wait for the upstream to land a task's progress.
const PROGRESS_POLLS: usize = 6;

/// What one welfare cycle produced.
#[derive(Debug, Clone, Default)]
pub struct WelfareReport {
    /// One line per routine, in the order they ran.
    pub logs: Vec<String>,
    /// The credits that landed.
    pub earned_credit: u32,
    /// Whether every routine that had work to do succeeded.
    pub ok: bool,
    /// The routines that finished all their work for this cycle.
    pub completed: Vec<Routine>,
    /// The routines whose remaining work is only possible in a later allowed
    /// window, such as the night-only growth task.
    pub deferred: Vec<Routine>,
    /// The routines that failed or left work unfinished and should be retried.
    pub failed: Vec<Routine>,
    /// One failure note per failed routine, taken from that routine's own log
    /// segment. Kept separate from the shared log so a later routine's error
    /// cannot become the task scanner's `lastError`.
    pub(crate) failure_notes: Vec<(Routine, String)>,
}

/// One routine of the welfare cycle.
///
/// The cycle is a fixed sequence, but an operator sometimes wants one step of
/// it: to see what the check-in alone would do, or to re-run the growth tasks
/// after a partial failure without waiting for the window. Naming a routine is
/// therefore part of the request rather than a separate command per routine —
/// there is one cycle, and a caller says which parts of it to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Routine {
    /// The daily check-in.
    Checkin,
    /// The activity report that keeps the streak alive.
    Activity,
    /// The growth tasks: accept, light, claim.
    Growth,
    /// The cat travel.
    Travel,
    /// The buddy blind boxes.
    Box,
    /// The streak butler.
    Butler,
}

impl Routine {
    /// Every routine, in the order the cycle runs them.
    pub const ALL: &'static [Routine] = &[
        Routine::Checkin,
        Routine::Activity,
        Routine::Growth,
        Routine::Travel,
        Routine::Box,
        Routine::Butler,
    ];

    /// The daily routines, excluding growth tasks.
    ///
    /// Growth tasks are account-lifetime campaigns scanned independently; the
    /// panel and scheduler treat only these five as "today's welfare".
    pub const DAILY: &'static [Routine] = &[
        Routine::Checkin,
        Routine::Activity,
        Routine::Travel,
        Routine::Box,
        Routine::Butler,
    ];

    /// The name a request spells.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Routine::Checkin => "checkin",
            Routine::Activity => "activity",
            Routine::Growth => "growth",
            Routine::Travel => "travel",
            Routine::Box => "box",
            Routine::Butler => "butler",
        }
    }

    /// Reads one name, case-insensitively.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "checkin" | "check-in" | "signin" => Some(Routine::Checkin),
            "activity" => Some(Routine::Activity),
            "growth" | "tasks" => Some(Routine::Growth),
            "travel" => Some(Routine::Travel),
            "box" | "buddybox" => Some(Routine::Box),
            "butler" | "streak" => Some(Routine::Butler),
            _ => None,
        }
    }

    /// Every name, for an error that has to say what is valid.
    #[must_use]
    pub fn names() -> Vec<&'static str> {
        Self::ALL.iter().map(Self::name).collect()
    }
}

/// What one welfare run should do.
#[derive(Debug, Clone)]
pub struct WelfarePlan {
    /// Whether the rewards may be claimed.
    pub claim: bool,
    /// The routines to run, in the order they run.
    pub routines: Vec<Routine>,
}

impl WelfarePlan {
    /// The whole cycle, in its fixed order.
    #[must_use]
    pub fn full(claim: bool) -> Self {
        Self {
            claim,
            routines: Routine::ALL.to_vec(),
        }
    }

    /// The named routines only.
    #[must_use]
    pub fn subset(claim: bool, routines: Vec<Routine>) -> Self {
        Self { claim, routines }
    }
}

/// What one account's cycle produced, for a caller that has to report it.
///
/// The scheduler logs this; the admin route serialises it. Keeping it a plain
/// struct rather than a JSON value is what lets both callers share the run.
#[derive(Debug, Clone)]
pub struct WelfareOutcome {
    /// The account that ran.
    pub uid: String,
    /// Whether the cycle completed and every routine that had work succeeded.
    pub ok: bool,
    /// The routines that completed in this cycle.
    pub completed: Vec<Routine>,
    /// Routines whose remaining work waits for a later allowed window.
    pub deferred: Vec<Routine>,
    /// Routines that failed or left work unfinished.
    pub failed: Vec<Routine>,
    /// The credits that landed.
    pub earned_credit: u32,
    /// One line per routine, in the order they ran.
    pub logs: Vec<String>,
    /// Why the cycle could not run at all, when it could not.
    pub error: Option<String>,
}

/// The next discovery scan after a deferral.
///
/// A deferred night-only task must not stop the account from discovering new
/// daytime campaigns. The scanner keeps its 15-minute cadence, but wakes at the
/// next 23:00 opening when that comes sooner so the night task is attempted
/// promptly.
fn deferred_scan_next_at(now: &chrono::DateTime<chrono::FixedOffset>) -> i64 {
    let until_night = schedule::next_night_opening_epoch(now).saturating_sub(now.timestamp());
    let delay = until_night.clamp(0, schedule::TASK_SCAN_INTERVAL_SECS);
    schedule::next_scan_after(now, delay)
}

/// Records the task-scanner schedule after a growth run.
///
/// The scan is independent of the daily routine `done` list: a successful scan
/// schedules the next periodic check, a deferred scan keeps discovering while
/// waking at the next night opening, and a failed scan backs off like any
/// other routine. This state is persisted with the ledger even when `claim` is
/// false.
fn record_task_scan(account: &mut Account, plan: &WelfarePlan, report: &WelfareReport) {
    if !plan.routines.contains(&Routine::Growth) {
        return;
    }
    let now = clock::beijing_now();
    let scan = &mut account.welfare.task_ledger.scan;
    scan.last_at = now.timestamp();
    if report.failed.contains(&Routine::Growth) {
        scan.failures = scan.failures.saturating_add(1);
        scan.last_ok = false;
        scan.next_at = schedule::next_scan_after(&now, schedule::backoff_secs(scan.failures));
        scan.last_error = report
            .failure_notes
            .iter()
            .rev()
            .find(|(routine, _)| *routine == Routine::Growth)
            .map_or_default(|(_, note)| note.clone());
    } else if report.deferred.contains(&Routine::Growth) {
        scan.failures = 0;
        scan.last_ok = true;
        scan.next_at = deferred_scan_next_at(&now);
        scan.last_error.clear();
    } else {
        scan.failures = 0;
        scan.last_ok = true;
        scan.next_at = schedule::next_scan_after(&now, schedule::TASK_SCAN_INTERVAL_SECS);
        scan.last_error.clear();
    }
}

/// Runs one account's cycle and persists what it learned.
///
/// Both the background scheduler and `POST /admin/welfare` go through here, so
/// this is the one place that decides which fields a finished cycle writes back
/// to the credential file — and the one place that logs it. A persistence
/// failure is logged, not returned: the cycle itself succeeded, and the next one
/// redoes the work.
pub async fn run_account(
    pool: &crate::pool::AccountPool,
    runner: &WelfareRunner,
    mut account: Account,
    plan: &WelfarePlan,
) -> WelfareOutcome {
    let uid = account.uid.clone();
    if !account.has_personal_welfare() {
        return WelfareOutcome {
            uid,
            ok: true,
            completed: plan.routines.clone(),
            deferred: Vec::new(),
            failed: Vec::new(),
            earned_credit: 0,
            logs: vec!["该账号没有个人成长/福利体系（企业号或 API Key），跳过".to_owned()],
            error: None,
        };
    }
    // The day and attempt clock are fixed when the attempt starts: a cycle that
    // crosses midnight still records its work against the day it was due for,
    // and its retry timestamps are derived from the same instant instead of a
    // later wall-clock reading from the next day.
    let started_at = clock::beijing_now();
    let started_day = clock::day_key(&started_at);
    match runner.run(&mut account, plan).await {
        Ok(report) => {
            // Welfare is the main source of new credits, so a cycle that earned
            // something refreshes the stored snapshot while it still knows the
            // result. A failed billing call is logged by the refresh itself and
            // never turned into a welfare failure.
            let fetch_credits = report.earned_credit > 0;
            let snapshot = if fetch_credits {
                let client = runner.client().clone();
                let auth = crate::auth::AuthFlow::new(client.clone());
                match crate::credits::fetch(&mut account, &client, &auth, pool).await {
                    Ok(snapshot) => Some(snapshot),
                    Err(err) => {
                        tracing::debug!("the credit refresh after welfare failed for {uid}: {err}");
                        None
                    }
                }
            } else {
                None
            };
            record_task_scan(&mut account, plan, &report);
            if let Err(err) = pool.update(&uid, |stored| {
                stored.last_checkin.clone_from(&account.last_checkin);
                stored
                    .last_activity_report
                    .clone_from(&account.last_activity_report);
                if let Some(snapshot) = snapshot {
                    stored.credits = Some(snapshot);
                }
                if plan.claim {
                    schedule::record_progress(
                        &mut stored.welfare,
                        &started_day,
                        &started_at,
                        &report.completed,
                        &report.deferred,
                        &report.failed,
                    );
                }
                if plan.routines.contains(&Routine::Growth) {
                    stored
                        .welfare
                        .task_ledger
                        .clone_from(&account.welfare.task_ledger);
                }
            }) {
                tracing::warn!("cannot persist the welfare state of {uid}: {err}");
            }
            // The cycle is logged here rather than by the caller, so a cycle the
            // operator triggered by hand leaves the same record as one the
            // scheduler triggered — which is what makes the log a feed. A line
            // that starts with `!` is a routine's own failure report, and those
            // are the ones worth a warn.
            for line in &report.logs {
                if line.starts_with('!') {
                    tracing::warn!("[{uid}] {line}");
                } else {
                    tracing::info!("[{uid}] {line}");
                }
            }
            let ok = report.failed.is_empty();
            WelfareOutcome {
                uid,
                ok,
                completed: report.completed,
                deferred: report.deferred,
                failed: report.failed,
                earned_credit: report.earned_credit,
                logs: report.logs,
                error: None,
            }
        }
        Err(err) => {
            tracing::warn!("the welfare cycle failed for {uid}: {err}");
            WelfareOutcome {
                uid,
                ok: false,
                completed: Vec::new(),
                deferred: Vec::new(),
                failed: plan.routines.clone(),
                earned_credit: 0,
                logs: Vec::new(),
                error: Some(err.to_string()),
            }
        }
    }
}

/// What one routine produced in this cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoutineStatus {
    /// Finished all work it can do today.
    Completed,
    /// Remaining work is only possible in a later allowed window.
    Deferred,
    /// Failed or left work unfinished; retry with backoff.
    Failed,
}

impl RoutineStatus {
    /// Maps the routines' historical `ok` flag onto a status.
    fn from_ok(ok: bool) -> Self {
        if ok { Self::Completed } else { Self::Failed }
    }
}

/// What one growth task produced.
///
/// Ordered by severity so aggregating a task list is a `max`: an incomplete
/// task outranks a deferred night task, and both outrank a task that is done
/// or permanently skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum TaskState {
    /// Claimed, skipped permanently, or not claimable by design.
    Done,
    /// Only a night-window task remains.
    Deferred,
    /// Work failed or progress did not land; retry later.
    Incomplete,
}

/// Runs the welfare cycle for one account.
#[derive(Debug)]
pub struct WelfareRunner {
    /// The shared HTTP client.
    client: HttpClient,
    /// The growth-task client.
    growth: GrowthClient,
    /// The pause between two upstream calls.
    gap: Duration,
}

impl WelfareRunner {
    /// Builds a runner over a shared client.
    #[must_use]
    pub fn new(client: HttpClient) -> Self {
        Self::with_gap(client, DEFAULT_GAP)
    }

    /// Builds a runner with an explicit pause.
    #[must_use]
    pub fn with_gap(client: HttpClient, gap: Duration) -> Self {
        Self {
            growth: GrowthClient::new(client.clone()),
            client,
            gap,
        }
    }

    /// The shared HTTP client, for callers that need the same connection pool.
    #[must_use]
    pub fn client(&self) -> &HttpClient {
        &self.client
    }

    /// Runs one full cycle.
    ///
    /// # Errors
    ///
    /// Returns an error only when a routine fails in a way that should abort the
    /// cycle; a routine that simply had nothing to do reports it in the log.
    pub async fn run(&self, account: &mut Account, plan: &WelfarePlan) -> Result<WelfareReport> {
        let mut report = WelfareReport {
            ok: true,
            ..WelfareReport::default()
        };
        let label = if account.nickname.is_empty() {
            account.uid.chars().take(8).collect::<String>()
        } else {
            account.nickname.clone()
        };
        report
            .logs
            .push(format!("开始为账号 {label} 运行福利自动化..."));
        // A free model only matters to the two routines that report synthetic
        // chat events. Resolving it once per cycle avoids both a paid model
        // name and a per-task catalogue lookup; failure falls back to the
        // bundled free entry, never to a model call.
        let free_model = if plan
            .routines
            .iter()
            .any(|routine| matches!(routine, Routine::Activity | Routine::Growth))
        {
            let model = crate::catalog::free_model_for(account, &self.client).await;
            self.pause().await;
            model
        } else {
            None
        };

        for routine in &plan.routines {
            let log_start = report.logs.len();
            let status = match routine {
                Routine::Checkin => self.checkin(account, plan.claim, &mut report).await,
                Routine::Activity => {
                    self.activity(account, free_model.as_ref(), &mut report)
                        .await
                }
                Routine::Growth => {
                    self.growth(account, plan.claim, free_model.as_ref(), &mut report)
                        .await
                }
                Routine::Travel => self.travel(account, plan.claim, &mut report).await,
                Routine::Box => self.buddy_box(account, plan.claim, &mut report).await,
                Routine::Butler => self.butler(account, plan.claim, &mut report).await,
            };
            if status == RoutineStatus::Failed {
                let note = report.logs[log_start..]
                    .iter()
                    .rev()
                    .find(|line| line.starts_with('!'))
                    .or_else(|| report.logs[log_start..].last())
                    .cloned()
                    .unwrap_or_else(|| format!("{} routine failed", routine.name()));
                report.failure_notes.push((*routine, note));
            }
            match status {
                RoutineStatus::Completed => report.completed.push(*routine),
                RoutineStatus::Deferred => report.deferred.push(*routine),
                RoutineStatus::Failed => {
                    report.failed.push(*routine);
                    report.ok = false;
                }
            }
        }

        Ok(report)
    }

    /// The daily check-in.
    async fn checkin(
        &self,
        account: &mut Account,
        claim: bool,
        report: &mut WelfareReport,
    ) -> RoutineStatus {
        let checkin = Checkin::new(self.client.clone());
        let status = match checkin.run(account, claim).await {
            Ok(outcome) => {
                report.logs.push(outcome.message);
                RoutineStatus::from_ok(outcome.ok)
            }
            Err(err) => {
                report.logs.push(format!("! 签到失败: {err}"));
                RoutineStatus::Failed
            }
        };
        self.pause().await;
        status
    }

    /// The activity report, when the account is due for one.
    async fn activity(
        &self,
        account: &mut Account,
        model: Option<&ModelChoice>,
        report: &mut WelfareReport,
    ) -> RoutineStatus {
        if !account.can_report_activity() {
            return RoutineStatus::Completed;
        }
        let activity = ActivityReport::new(self.client.clone());
        let status = match activity.run(account, &self.growth, model).await {
            Ok(outcome) => {
                report.logs.push(outcome.message);
                RoutineStatus::from_ok(outcome.ok)
            }
            Err(err) => {
                report.logs.push(format!("! 活跃上报失败: {err}"));
                RoutineStatus::Failed
            }
        };
        self.pause().await;
        status
    }

    /// The growth tasks: accept, light, claim.
    async fn growth(
        &self,
        account: &mut Account,
        claim: bool,
        model: Option<&ModelChoice>,
        report: &mut WelfareReport,
    ) -> RoutineStatus {
        match self.growth_tasks(account, claim, model, report).await {
            Ok((earned, state)) => {
                report.earned_credit += earned;
                match state {
                    TaskState::Done => RoutineStatus::Completed,
                    TaskState::Deferred => RoutineStatus::Deferred,
                    TaskState::Incomplete => RoutineStatus::Failed,
                }
            }
            Err(err) => {
                report.logs.push(format!("! 成长任务失败: {err}"));
                RoutineStatus::Failed
            }
        }
    }

    /// The cat travel.
    async fn travel(
        &self,
        account: &mut Account,
        claim: bool,
        report: &mut WelfareReport,
    ) -> RoutineStatus {
        let travel = CatTravel::new(self.client.clone());
        let status = match travel.run(account, claim).await {
            Ok(outcome) => {
                report.logs.push(format!("猫猫日常: {}", outcome.message));
                report.earned_credit += outcome.credit;
                RoutineStatus::from_ok(outcome.ok)
            }
            Err(err) => {
                report.logs.push(format!("! 猫猫旅行失败: {err}"));
                RoutineStatus::Failed
            }
        };
        self.pause().await;
        status
    }

    /// The buddy blind boxes.
    async fn buddy_box(
        &self,
        account: &mut Account,
        claim: bool,
        report: &mut WelfareReport,
    ) -> RoutineStatus {
        let box_routine = BuddyBox::new(self.client.clone());
        let status = match box_routine.run(account, claim).await {
            Ok(outcome) => {
                report.logs.push(format!("Buddy 盲盒: {}", outcome.message));
                RoutineStatus::from_ok(outcome.ok)
            }
            Err(err) => {
                report.logs.push(format!("! Buddy 盲盒失败: {err}"));
                RoutineStatus::Failed
            }
        };
        self.pause().await;
        status
    }

    /// The streak butler.
    async fn butler(
        &self,
        account: &mut Account,
        claim: bool,
        report: &mut WelfareReport,
    ) -> RoutineStatus {
        let butler = StreakButler::new(self.client.clone());
        match butler.run(account, claim).await {
            Ok(outcome) => {
                report.logs.push(format!("连登管家: {}", outcome.message));
                RoutineStatus::from_ok(outcome.ok)
            }
            Err(err) => {
                report.logs.push(format!("! 连登管家失败: {err}"));
                RoutineStatus::Failed
            }
        }
    }

    /// Lights and claims the growth tasks.
    async fn growth_tasks(
        &self,
        account: &mut Account,
        claim: bool,
        model: Option<&ModelChoice>,
        report: &mut WelfareReport,
    ) -> Result<(u32, TaskState)> {
        let tasks = self.growth.tasks(account).await?;
        account
            .welfare
            .task_ledger
            .observe(&tasks, clock::beijing_now());
        if tasks.is_empty() {
            report
                .logs
                .push("活动任务清单为空，暂无进行中的活动任务".to_owned());
            return Ok((0, TaskState::Done));
        }
        let mut earned = 0;
        let mut state = TaskState::Done;

        // The `auto` tasks need no acceptance and gate everything else, so they
        // go first.
        for task in tasks.iter().filter(|task| task.task_type == "auto") {
            let (credit, task_state) = self.progress_one(account, task, claim, model, report).await;
            earned += credit;
            state = state.max(task_state);
        }

        // Accept everything that is still unaccepted and currently valid.
        let now = clock::beijing_now();
        let needs_accept: Vec<String> = tasks
            .iter()
            .filter(|task| task_needs_accept(task, now))
            .map(|task| task.code.clone())
            .collect();
        if !needs_accept.is_empty() {
            let outcome = self.growth.accept(account, &needs_accept).await?;
            log_accept(report, &outcome, "已接取");
            self.pause().await;
        }

        // Re-read so the progress below sees the accepted state. The upstream
        // occasionally rejects a whole batch transiently, so retry the codes
        // that are still unaccepted once before giving up on them.
        let mut tasks = self.growth.tasks(account).await?;
        account
            .welfare
            .task_ledger
            .observe(&tasks, clock::beijing_now());
        let now = clock::beijing_now();
        let still: Vec<String> = tasks
            .iter()
            .filter(|task| task_needs_accept(task, now))
            .map(|task| task.code.clone())
            .collect();
        if !still.is_empty() {
            report
                .logs
                .push(format!("仍有 {} 个任务未接取，重试一次", still.len()));
            let outcome = self.growth.accept(account, &still).await?;
            log_accept(report, &outcome, "重新接取");
            self.pause().await;
            tasks = self.growth.tasks(account).await?;
            account
                .welfare
                .task_ledger
                .observe(&tasks, clock::beijing_now());
        }
        let now = clock::beijing_now();
        let pending = tasks
            .iter()
            .filter(|task| task_needs_accept(task, now))
            .count();
        if pending > 0 {
            report
                .logs
                .push(format!("! 仍有 {pending} 个任务未接取，本轮跳过这些任务"));
            state = state.max(TaskState::Incomplete);
        }
        for task in tasks.iter().filter(|task| task.task_type != "auto") {
            let (credit, task_state) = self.progress_one(account, task, claim, model, report).await;
            earned += credit;
            state = state.max(task_state);
        }
        Ok((earned, state))
    }

    /// Lights one task and claims its reward when it is ready.
    async fn progress_one(
        &self,
        account: &mut Account,
        task: &GrowthTask,
        claim: bool,
        model: Option<&ModelChoice>,
        report: &mut WelfareReport,
    ) -> (u32, TaskState) {
        let spec = crate::welfare::tasks::spec_for(&task.code);
        let name = task_label(task, spec);
        if task.status == "claimed" {
            return (0, TaskState::Done);
        }
        if let Some(state) = unavailable_task_state(task, &name, report) {
            return (0, state);
        }
        // Claiming a completed task does not fabricate its progress. Check it
        // before the per-kind skip so a desktop-only, real-world or unknown
        // task the operator finished by hand is still claimed on the next scan.
        if task.current >= task.target || task.status == "completed" {
            if !claim {
                report
                    .logs
                    .push(format!("⏸ 任务 [{name}] 已达成，等待手动领取"));
                return (0, TaskState::Done);
            }
            return self.claim(account, task, report).await;
        }
        let Some(kind) = kind_for_task(task, spec) else {
            report.logs.push(format!(
                "⏭ 未识别的成长任务 [{}] ({})，跳过",
                task.code, task.name
            ));
            return (0, TaskState::Done);
        };
        if let Some(spec) = spec
            && !spec.unforgeable_reason.is_empty()
        {
            report.logs.push(unforgeable_message(task, spec, &name));
            return (0, TaskState::Done);
        }
        if let Some(spec) = spec
            && spec.desktop_only
        {
            report.logs.push(desktop_only_message(task, spec, &name));
            return (0, TaskState::Done);
        }
        if crate::welfare::tasks::NIGHT_TASK_CODES.contains(&task.code.as_str())
            && !in_night_window()
        {
            report.logs.push(format!(
                "🌙 任务 [{name}] 仅 23:00-08:00 上报计数，当前不在窗口，跳过"
            ));
            return (0, TaskState::Deferred);
        }
        if task.status == "not_accepted" && task.task_type != "auto" {
            report.logs.push(format!("⏭ 任务 [{name}] 仍未接取，跳过"));
            return (0, TaskState::Incomplete);
        }

        let need = (task.target - task.current).max(1);
        report
            .logs
            .push(format!("正在点亮任务 [{name}] (需上报 {need} 次)..."));
        let expert = if matches!(
            kind,
            TaskKind::Expert | TaskKind::Team | TaskKind::Lighthouse
        ) {
            task.expert()
        } else {
            None
        };
        self.report_task_events(account, task, kind, expert.as_ref(), model, report)
            .await;

        // Wait for the upstream to land the progress before claiming.
        let landed = self.wait_for_progress(account, task).await;
        account.welfare.task_ledger.mark_progress(
            &task.code,
            landed,
            if landed >= task.target {
                "completed"
            } else {
                "accepted"
            },
        );
        if landed < task.target {
            report.logs.push(format!(
                "? 任务 [{name}] 已上报但进度 {landed}/{} 未达成，领奖顺延",
                task.target
            ));
            return (0, TaskState::Incomplete);
        }
        if !claim {
            report
                .logs
                .push(format!("⏸ 任务 [{name}] 已点亮，等待手动领取"));
            return (0, TaskState::Done);
        }
        self.claim(account, task, report).await
    }

    /// Reports the desktop-shaped events for one task.
    async fn report_task_events(
        &self,
        account: &mut Account,
        task: &GrowthTask,
        kind: TaskKind,
        expert: Option<&(String, String)>,
        model: Option<&ModelChoice>,
        report: &mut WelfareReport,
    ) {
        let need = (task.target - task.current).max(1);
        let name = task_label(task, crate::welfare::tasks::spec_for(&task.code));
        for index in 0..need {
            // Continue the event ids from the task's current progress; reusing
            // an id the upstream has already counted never advances it.
            let base = task.current.saturating_add(index);
            let expert = expert.map(|(id, expert_name)| (id.as_str(), expert_name.as_str()));
            let events = crate::welfare::events::build_events_with(
                account,
                kind,
                base,
                expert,
                model,
                Some(crate::welfare::events::TaskContext {
                    jump_url: task.jump_url.as_str(),
                    description: task.description.as_str(),
                }),
            );
            match self.growth.report(account, &events).await {
                Ok(true) => {}
                Ok(false) => report.logs.push(format!("! 任务 [{name}] 事件被上游拒绝")),
                Err(err) => report
                    .logs
                    .push(format!("! 任务 [{name}] 事件上报失败: {err}")),
            }
            if index + 1 < need {
                self.pause().await;
            }
        }
        self.pause().await;
    }

    /// Claims one task's reward.
    async fn claim(
        &self,
        account: &mut Account,
        task: &GrowthTask,
        report: &mut WelfareReport,
    ) -> (u32, TaskState) {
        let name = if task.name.is_empty() {
            crate::welfare::tasks::spec_for(&task.code)
                .map_or_else(|| task.code.clone(), |spec| spec.name.to_owned())
        } else {
            task.name.clone()
        };
        match self.growth.claim(account, &task.code).await {
            Ok(outcome) if outcome.ok => {
                account
                    .welfare
                    .task_ledger
                    .mark_claimed(&task.code, clock::beijing_now());
                report.logs.push(format!(
                    "✓ 任务 [{name}] 领奖成功: +{} 积分",
                    outcome.credit
                ));
                (outcome.credit, TaskState::Done)
            }
            Ok(outcome) if outcome.terminal => {
                // "Already claimed" or a closed campaign is a final answer,
                // not a transient failure: marking the task claimed stops the
                // routine from retrying it every scan for the rest of the day.
                account
                    .welfare
                    .task_ledger
                    .mark_claimed(&task.code, clock::beijing_now());
                report.logs.push(format!(
                    "✓ 任务 [{name}] 无需重复领取（{}），标记为已完成",
                    outcome.message
                ));
                (0, TaskState::Done)
            }
            Ok(outcome) => {
                report
                    .logs
                    .push(format!("! 任务 [{name}] 领奖失败: {}", outcome.message));
                (0, TaskState::Incomplete)
            }
            Err(err) => {
                report.logs.push(format!("! 任务 [{name}] 领奖失败: {err}"));
                (0, TaskState::Incomplete)
            }
        }
    }

    /// Polls the task list until the progress lands or the budget runs out.
    async fn wait_for_progress(&self, account: &Account, task: &GrowthTask) -> u32 {
        let mut current = task.current;
        for attempt in 0..PROGRESS_POLLS {
            self.pause().await;
            let Ok(tasks) = self.growth.tasks(account).await else {
                break;
            };
            let Some(fresh) = tasks.iter().find(|candidate| candidate.code == task.code) else {
                break;
            };
            current = fresh.current;
            if current >= task.target || fresh.status == "completed" || fresh.status == "claimed" {
                break;
            }
            if current > task.current {
                // The progress is still moving, so keep polling until the
                // budget runs out.
                continue;
            }
            if attempt < 2 {
                // The first few polls are the normal landing window: a task
                // that has not moved yet may still be about to.
                continue;
            }
            break;
        }
        current
    }

    /// Waits the anti-bot gap.
    async fn pause(&self) {
        if !self.gap.is_zero() {
            tokio::time::sleep(self.gap).await;
        }
    }
}

/// Logs why a task cannot run now, or returns `None` when it is current.
fn unavailable_task_state(
    task: &GrowthTask,
    name: &str,
    report: &mut WelfareReport,
) -> Option<TaskState> {
    let now = clock::beijing_now();
    if task.locked {
        report
            .logs
            .push(format!("🔒 任务 [{name}] 已被上游锁定，跳过"));
        return Some(TaskState::Done);
    }
    if task.expired(now) {
        report
            .logs
            .push(format!("⌛ 任务 [{name}] 活动已过期，跳过"));
        return Some(TaskState::Done);
    }
    if task.not_started(now) {
        report
            .logs
            .push(format!("⏳ 任务 [{name}] 活动尚未开始，稍后重试"));
        return Some(TaskState::Incomplete);
    }
    None
}

/// The display label for task logs: live title, then catalogue name, then code.
fn task_label(task: &GrowthTask, spec: Option<&TaskSpec>) -> String {
    if task.name.is_empty() {
        spec.map_or_else(|| task.code.clone(), |spec| spec.name.to_owned())
    } else {
        task.name.clone()
    }
}

/// The log line for a task that only a real-world action can complete.
fn unforgeable_message(task: &GrowthTask, spec: &TaskSpec, name: &str) -> String {
    let reason = if task.description.is_empty() {
        spec.unforgeable_reason
    } else {
        task.description.as_str()
    };
    format!("⏭ 任务 [{name}] 需真实操作完成: {reason}（完成后下次检查会自动领取）")
}

/// The log line for a task that only the desktop client can advance.
fn desktop_only_message(task: &GrowthTask, spec: &TaskSpec, name: &str) -> String {
    let fallback = crate::welfare::tasks::DESKTOP_ONLY_TASKS
        .iter()
        .find(|(code, _)| *code == spec.code)
        .map_or("workbuddy://chat", |(_, hint)| hint);
    let instruction = if task.description.is_empty() {
        fallback
    } else {
        task.description.as_str()
    };
    format!(
        "⏭ 任务 [{name}] 需真实操作完成: {instruction} (深链 {})，不伪造事件；完成后下次检查会自动领取",
        task.jump_url
    )
}

/// The event kind for a fetched task.
///
/// Unknown tasks can still be expert tasks when the live metadata carries an
/// expert id; everything else unknown is skipped rather than guessed.
fn kind_for_task(task: &GrowthTask, spec: Option<&TaskSpec>) -> Option<TaskKind> {
    spec.map(|spec| spec.kind)
        .or_else(|| task.expert().map(|_| TaskKind::Expert))
}

/// Whether a fetched task still needs to be accepted.
fn task_needs_accept(task: &GrowthTask, now: DateTime<FixedOffset>) -> bool {
    task.status == "not_accepted"
        && task.task_type != "auto"
        && task.is_current(now)
        && crate::welfare::tasks::spec_for(&task.code)
            .is_none_or(|spec| spec.unforgeable_reason.is_empty())
}

/// Reports the outcome of one acceptance batch.
fn log_accept(
    report: &mut WelfareReport,
    outcome: &crate::welfare::tasks::AcceptOutcome,
    verb: &str,
) {
    if !outcome.accepted.is_empty() {
        report
            .logs
            .push(format!("{verb} {} 个任务", outcome.accepted.len()));
    }
    if !outcome.ok || !outcome.failed.is_empty() {
        let failed = outcome.failed.len();
        let why = if outcome.message.is_empty() {
            String::new()
        } else {
            format!("（{}）", outcome.message)
        };
        report.logs.push(format!("! 接取未成功 {failed} 个{why}"));
    }
}

/// Whether the current Beijing hour is inside the 23:00–08:00 window.
#[must_use]
pub fn in_night_window() -> bool {
    schedule::in_night_window_at(&clock::beijing_now())
}

/// Re-exported so the scheduler can name the report type.
pub use events::build_events as build_task_events;

/// The task list, re-exported for the CLI.
pub use tasks::GrowthTask as Task;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_night_window_covers_the_small_hours() {
        // The window is 23:00–08:00 Beijing; schedule tests pin the exact clock
        // boundaries, while this keeps the historical arithmetic honest.
        for hour in [23u32, 0, 7] {
            assert!(!(8..23).contains(&hour), "{hour} must be inside the window");
        }
        for hour in [8u32, 12, 22] {
            assert!((8..23).contains(&hour), "{hour} must be outside the window");
        }
    }

    /// A minimal fetched task for pure classification tests.
    fn growth_task(code: &str, jump_url: &str) -> GrowthTask {
        GrowthTask {
            code: code.to_owned(),
            name: code.to_owned(),
            jump_url: jump_url.to_owned(),
            description: String::new(),
            status: "accepted".to_owned(),
            task_type: "single".to_owned(),
            current: 0,
            target: 1,
            reward_credit: 0,
            valid_start: None,
            valid_end: None,
            locked: false,
        }
    }

    #[test]
    fn every_code_maps_to_its_catalogue_kind() {
        for spec in crate::welfare::tasks::TASK_SPECS {
            let task = growth_task(spec.code, "");
            assert_eq!(kind_for_task(&task, Some(spec)), Some(spec.kind));
        }
    }

    #[test]
    fn an_unknown_code_without_an_expert_is_skipped() {
        let task = growth_task("future_task", "");
        assert!(kind_for_task(&task, None).is_none());
    }

    #[test]
    fn every_desktop_only_spec_has_a_deep_link() {
        for spec in crate::welfare::tasks::TASK_SPECS {
            if spec.desktop_only {
                assert!(
                    crate::welfare::tasks::DESKTOP_ONLY_TASKS
                        .iter()
                        .any(|(known, _)| *known == spec.code),
                    "{} needs a desktop deep link",
                    spec.code
                );
            }
        }
    }

    #[test]
    fn task_acceptance_respects_validity_and_manual_actions() {
        let now = DateTime::parse_from_rfc3339("2026-12-17T12:00:00+08:00")
            .unwrap_or_else(|err| panic!("timestamp: {err}"));
        let make = |code: &str, task_type: &str, valid_end, locked| GrowthTask {
            code: code.to_owned(),
            name: code.to_owned(),
            jump_url: String::new(),
            description: String::new(),
            status: "not_accepted".to_owned(),
            task_type: task_type.to_owned(),
            current: 0,
            target: 1,
            reward_credit: 0,
            valid_start: None,
            valid_end,
            locked,
        };
        assert!(task_needs_accept(
            &make("chat_5", "single", None, false),
            now
        ));
        assert!(!task_needs_accept(
            &make(
                "chat_5",
                "single",
                Some(now - chrono::Duration::seconds(1)),
                false
            ),
            now
        ));
        assert!(!task_needs_accept(
            &make("chat_5", "single", None, true),
            now
        ));
        assert!(!task_needs_accept(
            &make("wb_finder_follow", "single", None, false),
            now
        ));
        assert!(!task_needs_accept(
            &make("chat_5", "auto", None, false),
            now
        ));
    }

    #[test]
    fn a_task_scan_schedules_the_next_check_and_backoff() {
        let mut account = Account::from_json(&serde_json::json!({
            "uid": "scan-1", "realm": "cn", "product": "workbuddy",
            "accessToken": "tok", "refreshToken": "ref", "expiresAt": 4_102_444_800_i64,
        }));
        let plan = WelfarePlan::subset(true, vec![Routine::Growth]);
        let mut report = WelfareReport {
            completed: vec![Routine::Growth],
            ..WelfareReport::default()
        };
        record_task_scan(&mut account, &plan, &report);
        let scan = &account.welfare.task_ledger.scan;
        assert!(scan.last_ok);
        assert_eq!(scan.failures, 0);
        assert!(scan.last_at > 0);
        assert!(scan.next_at > scan.last_at);

        report.completed.clear();
        report.failed.push(Routine::Growth);
        report
            .failure_notes
            .push((Routine::Growth, "! 成长任务失败: test".to_owned()));
        report
            .failure_notes
            .push((Routine::Travel, "! 猫猫旅行失败: later".to_owned()));
        record_task_scan(&mut account, &plan, &report);
        let scan = &account.welfare.task_ledger.scan;
        assert!(!scan.last_ok);
        assert_eq!(scan.failures, 1);
        assert!(scan.next_at > scan.last_at);
        assert!(scan.last_error.contains("成长任务"));

        report.failed.clear();
        report.deferred.push(Routine::Growth);
        record_task_scan(&mut account, &plan, &report);
        let scan = &account.welfare.task_ledger.scan;
        assert!(scan.last_ok);
        assert_eq!(scan.failures, 0);
        assert!(scan.next_at > scan.last_at);
    }

    #[test]
    fn a_deferred_scan_keeps_discovering_during_the_day() {
        let parse = |text: &str| {
            DateTime::parse_from_rfc3339(text)
                .unwrap_or_else(|err| panic!("valid timestamp {text}: {err}"))
        };
        let day = parse("2026-12-17T10:00:00+08:00");
        assert_eq!(
            deferred_scan_next_at(&day),
            parse("2026-12-17T10:15:00+08:00").timestamp()
        );
        let before_night = parse("2026-12-17T22:50:00+08:00");
        assert_eq!(
            deferred_scan_next_at(&before_night),
            parse("2026-12-17T23:00:00+08:00").timestamp()
        );
    }

    #[test]
    fn an_unknown_task_with_an_expert_id_is_an_expert_task() {
        let task = GrowthTask {
            code: "expert_use_custom".to_owned(),
            name: "自定义专家".to_owned(),
            jump_url: "https://www.workbuddy.cn/chat?deeplink=workbuddy%3A%2F%2Fexperts%3FexpertId%3Dex_custom999".to_owned(),
            description: String::new(),
            status: "accepted".to_owned(),
            task_type: "single".to_owned(),
            current: 0,
            target: 1,
            reward_credit: 100,
            valid_start: None,
            valid_end: None,
            locked: false,
        };
        assert_eq!(kind_for_task(&task, None), Some(TaskKind::Expert));
        assert!(task.expert().is_some_and(|(id, _)| id == "ex_custom999"));
    }

    #[test]
    fn a_routine_name_round_trips() {
        for routine in Routine::ALL {
            assert_eq!(Routine::parse(routine.name()), Some(*routine));
        }
    }

    #[test]
    fn a_routine_name_is_case_and_space_insensitive() {
        assert_eq!(Routine::parse(" CheckIn "), Some(Routine::Checkin));
        assert_eq!(Routine::parse("GROWTH"), Some(Routine::Growth));
    }

    #[test]
    fn an_unknown_routine_name_is_refused_rather_than_guessed() {
        assert!(Routine::parse("everything").is_none());
        assert!(Routine::parse("").is_none());
    }

    #[test]
    fn every_routine_has_a_distinct_name() {
        let mut names = Routine::names();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count, "two routines share a name");
    }

    #[test]
    fn a_full_plan_runs_every_routine_in_order() {
        let plan = WelfarePlan::full(true);
        assert_eq!(plan.routines.len(), Routine::ALL.len());
        assert!(plan.claim);
        assert_eq!(plan.routines[0], Routine::Checkin);
        assert_eq!(plan.routines[Routine::ALL.len() - 1], Routine::Butler);
    }

    #[test]
    fn a_subset_plan_runs_only_what_was_named() {
        let plan = WelfarePlan::subset(false, vec![Routine::Checkin]);
        assert!(!plan.claim);
        assert_eq!(plan.routines, vec![Routine::Checkin]);
    }
}
