//! The daily welfare routines.
//!
//! Each routine is one upstream conversation, and each one swallows its own
//! errors: a single dead endpoint must not abort a whole cycle, because the
//! remaining routines still have work to do. The runner in
//! [`crate::welfare`] sequences them with a gap between calls.

use std::sync::LazyLock;

use serde_json::Value;

use crate::account::{Account, HeaderPurpose};
use crate::catalog::ModelChoice;
use crate::clock;
use crate::error::Result;
use crate::http::HttpClient;
use crate::welfare::business::{BusinessOutcome, classify_result, parse_error_envelope};

/// The endpoint that reports whether today's check-in is still open.
const CHECKIN_STATUS_PATH: &str = "/v2/billing/meter/checkin-activity-status";
/// The endpoint that performs the check-in.
const CHECKIN_PATH: &str = "/v2/billing/meter/daily-checkin";

/// How the upstream classified a check-in answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckinState {
    /// The check-in landed today.
    Checked,
    /// The account had already checked in today.
    Already,
    /// The upstream is still working on it.
    Pending,
    /// The upstream refused.
    Failed,
}

impl CheckinState {
    /// Whether the routine may record a check-in time.
    #[must_use]
    pub fn counts(self) -> bool {
        matches!(self, Self::Checked | Self::Already)
    }
}

/// Classifies a check-in answer.
///
/// The order is the reference's, and each step is there for a reason. A pending
/// answer is checked first: "处理中，请勿重复操作" is not a failure, and treating
/// it as one would abandon a check-in the upstream is still working on. The
/// failure hint is only consulted for `code = 0`, because it is the one hard
/// word — "签到成功，距离 7 天奖励还不足" contains "不足" and would otherwise read
/// as a failure. `10001` is the "already" code, and only then does "已签到"
/// count: inside "签到失败，已签到天数不足 7 天" the substring would otherwise
/// turn a failure into a success.
#[must_use]
pub fn checkin_state(code: i64, message: &str) -> CheckinState {
    const PENDING: [&str; 4] = ["处理中", "请勿重复操作", "系统繁忙", "稍后再试"];
    const ALREADY: [&str; 1] = ["已签到"];
    const FAILURE: [&str; 1] = ["失败"];
    if PENDING.iter().any(|hint| message.contains(hint)) {
        return CheckinState::Pending;
    }
    if code == 0 {
        return if FAILURE.iter().any(|hint| message.contains(hint)) {
            CheckinState::Failed
        } else {
            CheckinState::Checked
        };
    }
    if code == 10001 {
        return if ALREADY.iter().any(|hint| message.contains(hint)) {
            CheckinState::Already
        } else {
            CheckinState::Failed
        };
    }
    CheckinState::Failed
}

/// One welfare routine's outcome.
#[derive(Debug, Clone, Default)]
pub struct RoutineOutcome {
    /// Whether the routine did its work.
    pub ok: bool,
    /// A line for the operator's log.
    pub message: String,
    /// The credits that landed.
    pub credit: u32,
    /// The action the routine took, when it has one.
    pub action: String,
}

/// Serialises check-in attempts across the process.
///
/// The scheduler and a manual `/admin/welfare` run can otherwise both read
/// "not checked in" and post twice. One lock for all accounts is enough: a
/// check-in is a daily action and the requests are already staggered.
static CHECKIN_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

/// Whether an upstream JSON envelope reports success.
fn envelope_ok(payload: &Value) -> bool {
    payload.get("code").and_then(Value::as_i64) == Some(0)
}

/// Reads the error message from a failed upstream envelope.
fn envelope_message(payload: &Value, fallback: &str) -> String {
    payload
        .get("msg")
        .or_else(|| payload.get("message"))
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .unwrap_or(fallback)
        .to_owned()
}

/// The daily check-in.
#[derive(Debug)]
pub struct Checkin {
    /// The shared HTTP client.
    client: HttpClient,
}

impl Checkin {
    /// Builds the routine over a shared client.
    #[must_use]
    pub fn new(client: HttpClient) -> Self {
        Self { client }
    }

    /// Runs the check-in for one account.
    ///
    /// # Errors
    ///
    /// Returns an error only when the request itself fails; a refusal is
    /// reported in the outcome.
    pub async fn run(&self, account: &mut Account, claim: bool) -> Result<RoutineOutcome> {
        let _guard = CHECKIN_LOCK.lock().await;
        if !account.can_checkin() {
            return Ok(RoutineOutcome {
                ok: true,
                message: "今日已签到，跳过".to_owned(),
                ..RoutineOutcome::default()
            });
        }
        let realm = account.realm_enum();
        let headers = account.headers(HeaderPurpose::Billing);
        // Ask first. An unknown answer or a closed activity must not send a
        // check-in POST: that is how a reader turns "already done" into a
        // duplicate action.
        let status_url = format!("{}{CHECKIN_STATUS_PATH}", realm.billing_upstream());
        let status = self
            .client
            .post_json(&status_url, &headers, Some(b"{}"))
            .await?;
        match checkin_activity(&status) {
            CheckinActivity::Ready => {}
            CheckinActivity::Already => {
                if claim {
                    account.last_checkin = clock::beijing_today();
                }
                return Ok(RoutineOutcome {
                    ok: true,
                    message: "签到: 今日已签到".to_owned(),
                    ..RoutineOutcome::default()
                });
            }
            CheckinActivity::Unavailable => {
                return Ok(RoutineOutcome {
                    ok: false,
                    message: "签到: 活动未开放，跳过".to_owned(),
                    ..RoutineOutcome::default()
                });
            }
            CheckinActivity::Unknown => {
                return Ok(RoutineOutcome {
                    ok: false,
                    message: "签到状态查询失败，跳过".to_owned(),
                    ..RoutineOutcome::default()
                });
            }
        }
        if !claim {
            return Ok(RoutineOutcome {
                ok: true,
                message: "签到: 今日可签到（claim=false，未执行）".to_owned(),
                ..RoutineOutcome::default()
            });
        }
        let url = format!("{}{CHECKIN_PATH}", realm.billing_upstream());
        let (code, message) = match self.client.post_json(&url, &headers, Some(b"{}")).await {
            Ok(payload) => (
                payload.get("code").and_then(Value::as_i64).unwrap_or(-1),
                payload
                    .get("msg")
                    .and_then(Value::as_str)
                    .unwrap_or("ok")
                    .to_owned(),
            ),
            Err(crate::error::Error::Upstream {
                status: 400,
                detail,
            }) => {
                // A race with an earlier check-in answers `400` instead of
                // `200` with an "already checked in" body. Classify the body
                // the same way rather than reporting a failure.
                let (code, message) = parse_error_envelope(&detail);
                (code, message)
            }
            Err(err) => return Err(err),
        };
        let state = checkin_state(code, &message);
        if state.counts() {
            account.last_checkin = clock::beijing_today();
        }
        Ok(RoutineOutcome {
            ok: state.counts(),
            message: format!("签到: {message}"),
            ..RoutineOutcome::default()
        })
    }
}

/// What the status probe says about today's check-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckinActivity {
    /// The activity is open and today's check-in has not happened.
    Ready,
    /// Today's check-in is already recorded.
    Already,
    /// The activity is not open.
    Unavailable,
    /// The answer was missing or not the strict shape the API documents.
    Unknown,
}

/// Reads the strict `active` / `today_checked_in` pair.
///
/// `code` must be zero, both fields must be JSON booleans, and a closed
/// activity is not the same thing as an unchecked one. The reference makes the
/// same distinction; treating an unknown answer as "not checked" would send a
/// duplicate check-in.
fn checkin_activity(payload: &Value) -> CheckinActivity {
    if payload.get("code").and_then(Value::as_i64) != Some(0) {
        return CheckinActivity::Unknown;
    }
    let Some(data) = payload.get("data").and_then(Value::as_object) else {
        return CheckinActivity::Unknown;
    };
    let checked = data
        .get("today_checked_in")
        .and_then(Value::as_bool)
        .or_else(|| data.get("checked").and_then(Value::as_bool));
    let Some(checked) = checked else {
        return CheckinActivity::Unknown;
    };
    let Some(active) = data.get("active").and_then(Value::as_bool) else {
        return CheckinActivity::Unknown;
    };
    match (active, checked) {
        (_, true) => CheckinActivity::Already,
        (true, false) => CheckinActivity::Ready,
        (false, false) => CheckinActivity::Unavailable,
    }
}

/// The daily activity report that keeps the growth streak alive.
#[derive(Debug)]
pub struct ActivityReport {
    /// The shared HTTP client.
    client: HttpClient,
}

impl ActivityReport {
    /// Builds the routine over a shared client.
    #[must_use]
    pub fn new(client: HttpClient) -> Self {
        Self { client }
    }

    /// Reports one chat event and reads the streak back.
    ///
    /// # Errors
    ///
    /// Returns an error only when the request itself fails.
    pub async fn run(
        &self,
        account: &mut Account,
        growth: &crate::welfare::tasks::GrowthClient,
        model: Option<&ModelChoice>,
    ) -> Result<RoutineOutcome> {
        let event = crate::welfare::events::build_events_with(
            account,
            crate::welfare::tasks::TaskKind::Chat,
            0,
            None,
            model,
            None,
        );
        if !growth.report(account, &event).await? {
            return Ok(RoutineOutcome {
                ok: false,
                message: "活跃上报被上游拒绝".to_owned(),
                ..RoutineOutcome::default()
            });
        }
        account.last_activity_report = clock::beijing_today();
        let days = self.streak_days(account).await;
        let message = match days {
            Some(0) => "对话活跃上报成功（连登天数仍为 0，可能被上游静默丢弃）".to_owned(),
            Some(days) => format!("对话活跃上报成功（连续打卡 {days} 天）"),
            None => "对话活跃上报成功（连登天数未知）".to_owned(),
        };
        Ok(RoutineOutcome {
            ok: true,
            message,
            ..RoutineOutcome::default()
        })
    }

    /// Reads the current streak length.
    async fn streak_days(&self, account: &Account) -> Option<u32> {
        let url = format!("{}/activity/growth/streak", account.chat_base_url());
        let headers = account.headers(HeaderPurpose::Chat);
        let payload = self.client.get_json(&url, &headers).await.ok()?;
        payload
            .get("data")
            .and_then(|data| data.get("streak"))
            .and_then(|streak| streak.get("days"))
            .and_then(Value::as_u64)
            .and_then(|days| u32::try_from(days).ok())
    }
}

/// The cat travel routine.
#[derive(Debug)]
pub struct CatTravel {
    /// The shared HTTP client.
    client: HttpClient,
}

impl CatTravel {
    /// Builds the routine over a shared client.
    #[must_use]
    pub fn new(client: HttpClient) -> Self {
        Self { client }
    }

    /// Claims a finished trip or sends the cat out again.
    ///
    /// # Errors
    ///
    /// Returns an error only when the request itself fails.
    pub async fn run(&self, account: &mut Account, claim: bool) -> Result<RoutineOutcome> {
        let base = account.chat_base_url();
        let headers = account.headers(HeaderPurpose::Chat);
        let status_url = format!("{base}/activity/growth/buddy/travel/status");
        let status = match self.client.get_json(&status_url, &headers).await {
            Ok(payload) if envelope_ok(&payload) => {
                let Some(data) = payload.get("data").filter(|data| data.is_object()).cloned()
                else {
                    return Ok(RoutineOutcome {
                        ok: false,
                        message: "查询旅行状态失败: 响应缺少 data 对象".to_owned(),
                        ..RoutineOutcome::default()
                    });
                };
                data
            }
            Ok(payload) => {
                return Ok(RoutineOutcome {
                    ok: false,
                    message: format!(
                        "查询旅行状态失败: {}",
                        envelope_message(&payload, "上游返回错误")
                    ),
                    ..RoutineOutcome::default()
                });
            }
            Err(err) => {
                return Ok(RoutineOutcome {
                    ok: false,
                    message: format!("查询旅行状态失败: {err}"),
                    ..RoutineOutcome::default()
                });
            }
        };
        // A missing state is a malformed answer, not a completed day: report it
        // so the routine retries instead of recording travel as done.
        let Some(state) = status
            .get("state")
            .and_then(Value::as_str)
            .filter(|state| !state.is_empty())
        else {
            return Ok(RoutineOutcome {
                ok: false,
                message: "查询旅行状态失败: 响应缺少 state".to_owned(),
                ..RoutineOutcome::default()
            });
        };
        let state = state.to_owned();

        if state == "arrived" {
            if !claim {
                return Ok(RoutineOutcome {
                    ok: true,
                    action: "claim-skipped".to_owned(),
                    message: "旅行归来，未领取奖励（claim=false）".to_owned(),
                    ..RoutineOutcome::default()
                });
            }
            return self.claim_arrived(&base, &headers).await;
        }

        if state == "idle" {
            if status
                .get("daily_limit_reached")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                return Ok(RoutineOutcome {
                    ok: true,
                    action: "idle".to_owned(),
                    message: "猫猫今日已完成旅行，明日 00:00 刷新".to_owned(),
                    ..RoutineOutcome::default()
                });
            }
            return self.depart(&base, &headers).await;
        }

        if state == "traveling" {
            return Ok(RoutineOutcome {
                ok: true,
                action: "traveling".to_owned(),
                message: "猫猫正在旅行途中，请稍后再来查看".to_owned(),
                ..RoutineOutcome::default()
            });
        }

        Ok(RoutineOutcome {
            ok: true,
            action: state.clone(),
            message: format!("当前状态: {state}"),
            ..RoutineOutcome::default()
        })
    }

    /// Claims the reward for a trip that has already arrived.
    async fn claim_arrived(
        &self,
        base: &str,
        headers: &[(String, String)],
    ) -> Result<RoutineOutcome> {
        let claim_url = format!("{base}/activity/growth/buddy/travel/claim");
        let payload = self
            .client
            .post_json(&claim_url, headers, Some(b"{}"))
            .await?;
        if !envelope_ok(&payload) {
            return Ok(RoutineOutcome {
                ok: false,
                action: "claim".to_owned(),
                message: format!(
                    "旅行归来领奖失败: {}",
                    envelope_message(&payload, "上游返回错误")
                ),
                ..RoutineOutcome::default()
            });
        }
        let credit = payload
            .get("data")
            .and_then(|data| data.get("reward_credit"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        Ok(RoutineOutcome {
            ok: true,
            action: "claim".to_owned(),
            credit,
            message: format!("旅行归来领奖成功，获得 {credit} 积分"),
        })
    }

    /// Sends the cat out, adopting a Buddy first when the upstream asks for one.
    async fn depart(&self, base: &str, headers: &[(String, String)]) -> Result<RoutineOutcome> {
        let location = self.first_location(base, headers).await;
        let body =
            serde_json::to_vec(&serde_json::json!({"location_id": location})).unwrap_or_default();
        let url = format!("{base}/activity/growth/buddy/travel/depart");
        match self.client.post_json(&url, headers, Some(&body)).await {
            Ok(payload) => {
                if !envelope_ok(&payload) {
                    let detail = envelope_message(&payload, "上游返回错误");
                    if detail.to_ascii_lowercase().contains("no active buddy") {
                        return Ok(RoutineOutcome {
                            ok: false,
                            action: "need_buddy".to_owned(),
                            message: "还没有 Buddy：需先完成并领取「领取一只 Buddy」任务"
                                .to_owned(),
                            ..RoutineOutcome::default()
                        });
                    }
                    return Ok(RoutineOutcome {
                        ok: false,
                        message: format!("派出旅行失败: {detail}"),
                        ..RoutineOutcome::default()
                    });
                }
                let name = payload
                    .get("data")
                    .and_then(|data| data.get("location"))
                    .and_then(|location| location.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                Ok(RoutineOutcome {
                    ok: true,
                    action: "depart".to_owned(),
                    message: format!("猫猫已出发前往「{name}」"),
                    ..RoutineOutcome::default()
                })
            }
            Err(err) => {
                // `no active buddy` means the account has not adopted one yet;
                // the `first_buddy` task's reward is the Buddy itself.
                let detail = err.to_string();
                if !detail.to_ascii_lowercase().contains("no active buddy") {
                    return Ok(RoutineOutcome {
                        ok: false,
                        message: format!("派出旅行失败: {detail}"),
                        ..RoutineOutcome::default()
                    });
                }
                Ok(RoutineOutcome {
                    ok: false,
                    action: "need_buddy".to_owned(),
                    message: "还没有 Buddy：需先完成并领取「领取一只 Buddy」任务".to_owned(),
                    ..RoutineOutcome::default()
                })
            }
        }
    }

    /// Reads the first travel destination.
    async fn first_location(&self, base: &str, headers: &[(String, String)]) -> Value {
        let url = format!("{base}/activity/growth/buddy/travel/config");
        let Ok(payload) = self.client.get_json(&url, headers).await else {
            return Value::from(1);
        };
        payload
            .get("data")
            .and_then(|data| data.get("locations"))
            .and_then(Value::as_array)
            .and_then(|locations| locations.first())
            .and_then(|location| location.get("id"))
            .cloned()
            .unwrap_or_else(|| Value::from(1))
    }
}

/// The Buddy blind-box routine.
#[derive(Debug)]
pub struct BuddyBox {
    /// The shared HTTP client.
    client: HttpClient,
}

impl BuddyBox {
    /// Builds the routine over a shared client.
    #[must_use]
    pub fn new(client: HttpClient) -> Self {
        Self { client }
    }

    /// Spends accumulated energy on blind boxes.
    ///
    /// # Errors
    ///
    /// Returns an error only when the request itself fails.
    pub async fn run(&self, account: &Account, claim: bool) -> Result<RoutineOutcome> {
        let base = account.chat_base_url();
        let headers = account.headers(HeaderPurpose::Chat);
        let quota_url = format!("{base}/v2/activity/growth/buddy/quota");
        let quota = match self.client.get_json(&quota_url, &headers).await {
            Ok(payload) if envelope_ok(&payload) => {
                let Some(data) = payload.get("data").filter(|data| data.is_object()).cloned()
                else {
                    return Ok(RoutineOutcome {
                        ok: false,
                        message: "查询盲盒配额失败: 响应缺少 data 对象".to_owned(),
                        ..RoutineOutcome::default()
                    });
                };
                data
            }
            Ok(payload) => {
                return Ok(RoutineOutcome {
                    ok: false,
                    message: format!(
                        "查询盲盒配额失败: {}",
                        envelope_message(&payload, "上游返回错误")
                    ),
                    ..RoutineOutcome::default()
                });
            }
            Err(err) => {
                return Ok(RoutineOutcome {
                    ok: false,
                    message: format!("查询盲盒配额失败: {err}"),
                    ..RoutineOutcome::default()
                });
            }
        };
        // A missing count is a malformed answer: report failure so the routine
        // retries instead of recording the day as done on a schema change.
        let Some(affordable) = affordable_boxes(&quota) else {
            return Ok(RoutineOutcome {
                ok: false,
                message: "查询盲盒配额失败: 响应缺少 affordable".to_owned(),
                ..RoutineOutcome::default()
            });
        };
        if affordable == 0 {
            return Ok(RoutineOutcome {
                ok: true,
                action: "idle".to_owned(),
                message: "成长能量不足以开启 Buddy 盲盒".to_owned(),
                ..RoutineOutcome::default()
            });
        }
        if !claim {
            return Ok(RoutineOutcome {
                ok: true,
                action: "claim-skipped".to_owned(),
                message: "已跳过开启 Buddy 盲盒（claim=false）".to_owned(),
                ..RoutineOutcome::default()
            });
        }
        let max_open = quota
            .get("max_open_count")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1);
        let count = affordable.min(max_open);
        let token = uuid::Uuid::new_v4().to_string();
        let body = serde_json::to_vec(&serde_json::json!({"count": count, "client_token": token}))
            .unwrap_or_default();
        let open_url = format!("{base}/v2/activity/growth/buddy/open");
        let payload = self
            .client
            .post_json(&open_url, &headers, Some(&body))
            .await?;
        if envelope_ok(&payload) {
            return Ok(RoutineOutcome {
                ok: true,
                action: "open".to_owned(),
                message: format!("开启 Buddy 盲盒 ×{count} 成功"),
                ..RoutineOutcome::default()
            });
        }
        Ok(RoutineOutcome {
            ok: false,
            message: format!(
                "开盲盒失败: {}",
                payload
                    .get("msg")
                    .and_then(Value::as_str)
                    .unwrap_or("未知原因")
            ),
            ..RoutineOutcome::default()
        })
    }
}

/// The number of affordable blind boxes in one quota answer.
///
/// Accepts the integer the upstream normally sends, a whole-number float and a
/// numeric string, matching the lenient coercion used for quota numbers
/// elsewhere. A missing or non-numeric count is `None` so the routine reports a
/// failure and retries instead of silently reading it as zero.
fn affordable_boxes(quota: &Value) -> Option<u64> {
    match quota.get("affordable")? {
        Value::Number(number) => number.as_u64().or_else(|| {
            number
                .as_f64()
                .filter(|value| value.is_finite() && *value >= 0.0 && value.fract() == 0.0)
                .and_then(|value| format!("{value:.0}").parse::<u64>().ok())
        }),
        Value::String(text) => text.trim().parse::<u64>().ok(),
        _ => None,
    }
}

/// The streak butler: make-up cards, gift packs, tier redemption and the lottery.
#[derive(Debug)]
pub struct StreakButler {
    /// The shared HTTP client.
    client: HttpClient,
}

impl StreakButler {
    /// Builds the routine over a shared client.
    #[must_use]
    pub fn new(client: HttpClient) -> Self {
        Self { client }
    }

    /// Runs the whole butler cycle for one account.
    ///
    /// Every step is idempotent: an unlocked tier, an already-claimed gift or a
    /// spent lottery is skipped silently rather than reported as a failure.
    ///
    /// # Errors
    ///
    /// Returns an error only when a request fails in a way the caller must see.
    pub async fn run(&self, account: &Account, claim: bool) -> Result<RoutineOutcome> {
        let base = account.chat_base_url();
        let headers = account.headers(HeaderPurpose::Chat);
        let mut log = Vec::new();
        let mut failed = false;

        failed |= self.makeup_yesterday(&base, &headers, &mut log).await;
        if claim {
            failed |= self.claim_gifts(account, &mut log).await;
            failed |= self.redeem_tiers(&base, &headers, &mut log).await;
            let (drawn, draw_failed) = self.draw_lottery(&base, &headers, &mut log).await;
            failed |= draw_failed;
            if drawn > 0 {
                log.push(format!("完成成长抽奖 {drawn} 次"));
            }
        } else {
            log.push("领取已关闭，跳过礼包、档位兑换和抽奖".to_owned());
        }

        Ok(RoutineOutcome {
            ok: !failed,
            message: if log.is_empty() {
                "连登状态正常（无需兑换/无抽奖次数）".to_owned()
            } else {
                log.join("; ")
            },
            ..RoutineOutcome::default()
        })
    }

    /// Spends a make-up card on yesterday when it was missed.
    async fn makeup_yesterday(
        &self,
        base: &str,
        headers: &[(String, String)],
        log: &mut Vec<String>,
    ) -> bool {
        let heatmap_url = format!("{base}/activity/growth/heatmap");
        let payload = match self.client.get_json(&heatmap_url, headers).await {
            Ok(payload) if envelope_ok(&payload) => payload,
            Ok(payload) => {
                log.push(format!(
                    "! 连登管家查询热力图失败: {}",
                    envelope_message(&payload, "上游返回错误")
                ));
                return true;
            }
            Err(err) => {
                log.push(format!("! 连登管家查询热力图失败: {err}"));
                return true;
            }
        };
        let cells = payload
            .get("data")
            .and_then(|data| data.get("cells"))
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let yesterday = clock::beijing_yesterday();
        let missed = cells.iter().any(|cell| {
            cell.get("date").and_then(Value::as_str) == Some(yesterday.as_str())
                && cell.get("score").and_then(Value::as_u64) == Some(0)
        });
        if !missed {
            return false;
        }
        let streak_url = format!("{base}/activity/growth/streak");
        let payload = match self.client.get_json(&streak_url, headers).await {
            Ok(payload) if envelope_ok(&payload) => payload,
            Ok(payload) => {
                log.push(format!(
                    "! 连登管家查询补签卡失败: {}",
                    envelope_message(&payload, "上游返回错误")
                ));
                return true;
            }
            Err(err) => {
                log.push(format!("! 连登管家查询补签卡失败: {err}"));
                return true;
            }
        };
        let cards = payload
            .get("data")
            .and_then(|data| data.get("makeup_cards"))
            .and_then(|cards| cards.get("balance"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if cards == 0 {
            return false;
        }
        let body =
            serde_json::to_vec(&serde_json::json!({"target_date": yesterday})).unwrap_or_default();
        let use_url = format!("{base}/activity/growth/makeup-cards/use");
        match self.client.post_json(&use_url, headers, Some(&body)).await {
            Ok(payload) if envelope_ok(&payload) => {
                log.push(format!("已消耗 1 张补签卡补签昨日 ({yesterday})"));
                false
            }
            Ok(_) => false,
            Err(err) => {
                log.push(format!("! 连登管家补签昨日失败: {err}"));
                true
            }
        }
    }

    /// Claims the newcomer gift pack and the activity compensation.
    async fn claim_gifts(&self, account: &Account, log: &mut Vec<String>) -> bool {
        let billing = account.realm_enum().billing_upstream();
        let headers = account.headers(HeaderPurpose::Billing);
        let mut failed = false;
        for (path, name) in [
            ("/billing/meter/claim-gift", "新手礼包"),
            ("/billing/meter/claim-compensation", "活动补偿"),
        ] {
            let url = format!("{billing}{path}");
            let result = self.client.post_json(&url, &headers, Some(b"{}")).await;
            let (outcome, message) = classify_result(&result);
            match outcome {
                BusinessOutcome::Success => {
                    let payload = result.as_ref().unwrap_or(&Value::Null);
                    let credit = payload
                        .get("data")
                        .and_then(|data| data.get("credit"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    log.push(format!("领取{name} +{credit}积分"));
                }
                BusinessOutcome::Already => log.push(format!("{name}已领取，跳过")),
                BusinessOutcome::Unavailable => {
                    log.push(format!("{name}暂不可领取（{message}），跳过"));
                }
                BusinessOutcome::Failed => {
                    log.push(format!("! 连登管家领取{name}失败: {message}"));
                    failed = true;
                }
            }
        }
        failed
    }

    /// Redeems every streak tier that is unlocked and unclaimed.
    async fn redeem_tiers(
        &self,
        base: &str,
        headers: &[(String, String)],
        log: &mut Vec<String>,
    ) -> bool {
        let streak_url = format!("{base}/activity/growth/streak");
        let payload = match self.client.get_json(&streak_url, headers).await {
            Ok(payload) if envelope_ok(&payload) => payload,
            Ok(payload) => {
                log.push(format!(
                    "! 连登管家查询档位失败: {}",
                    envelope_message(&payload, "上游返回错误")
                ));
                return true;
            }
            Err(err) => {
                log.push(format!("! 连登管家查询档位失败: {err}"));
                return true;
            }
        };
        let redemption = payload
            .get("data")
            .and_then(|data| data.get("redemption_status"))
            .and_then(Value::as_object);
        let Some(redemption) = redemption else {
            return false;
        };
        let mut failed = false;
        let tiers = redemption
            .get("tiers")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        for tier in tiers {
            let name = tier.get("tier").and_then(Value::as_str).unwrap_or("");
            let status = redemption
                .get(&format!("tier_{name}_status"))
                .and_then(Value::as_str)
                .unwrap_or("locked");
            if status == "locked" || status == "claimed" {
                continue;
            }
            let token = uuid::Uuid::new_v4().to_string();
            let body =
                serde_json::to_vec(&serde_json::json!({"tier": name, "client_token": token}))
                    .unwrap_or_default();
            let url = format!("{base}/activity/growth/redeem");
            let result = self.client.post_json(&url, headers, Some(&body)).await;
            let (outcome, message) = classify_result(&result);
            match outcome {
                BusinessOutcome::Success => {
                    log.push(format!("成功兑换连登 {name} 档位"));
                }
                BusinessOutcome::Already => {
                    log.push(format!("连登 {name} 档位已兑换，跳过"));
                }
                BusinessOutcome::Unavailable => {
                    log.push(format!("连登 {name} 档位暂不可兑换（{message}），跳过"));
                }
                BusinessOutcome::Failed => {
                    log.push(format!("! 连登管家兑换 {name} 档位失败: {message}"));
                    failed = true;
                }
            }
        }
        failed
    }

    /// Draws every lottery chance the account holds.
    async fn draw_lottery(
        &self,
        base: &str,
        headers: &[(String, String)],
        log: &mut Vec<String>,
    ) -> (u32, bool) {
        let summary_url = format!("{base}/activity/growth/lottery/summary");
        let payload = match self.client.get_json(&summary_url, headers).await {
            Ok(payload) if envelope_ok(&payload) => payload,
            Ok(payload) => {
                log.push(format!(
                    "! 连登管家查询抽奖次数失败: {}",
                    envelope_message(&payload, "上游返回错误")
                ));
                return (0, true);
            }
            Err(err) => {
                log.push(format!("! 连登管家查询抽奖次数失败: {err}"));
                return (0, true);
            }
        };
        let chances = payload
            .get("data")
            .and_then(|data| data.get("chances"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let mut drawn = 0;
        let mut failed = false;
        for _ in 0..chances {
            let token = uuid::Uuid::new_v4().to_string();
            let body =
                serde_json::to_vec(&serde_json::json!({"client_token": token})).unwrap_or_default();
            let url = format!("{base}/activity/growth/lottery/draw");
            let result = self.client.post_json(&url, headers, Some(&body)).await;
            let (outcome, message) = classify_result(&result);
            match outcome {
                BusinessOutcome::Success => {
                    drawn += 1;
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
                BusinessOutcome::Already | BusinessOutcome::Unavailable => {
                    log.push(format!("抽奖机会已用完（{message}）"));
                    break;
                }
                BusinessOutcome::Failed => {
                    log.push(format!("! 连登管家抽奖失败: {message}"));
                    failed = true;
                    break;
                }
            }
        }
        (drawn, failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clean_success_is_checked() {
        assert_eq!(checkin_state(0, "ok"), CheckinState::Checked);
    }

    #[test]
    fn the_already_code_without_its_marker_is_a_failure() {
        // `10001` is the "already" code, but only together with the wording: a
        // bare `10001` says nothing about the day's state, and calling it a
        // success would write `last_checkin` for a check-in that did not happen.
        assert_eq!(checkin_state(10001, "ok"), CheckinState::Failed);
        assert!(!checkin_state(10001, "ok").counts());
    }

    #[test]
    fn the_already_marker_is_only_read_on_its_own_code() {
        assert_eq!(checkin_state(10001, "今天已签到"), CheckinState::Already);
        assert!(checkin_state(10001, "今天已签到").counts());
        // On `code = 0` the same wording is an ordinary success, which is what
        // the reference reports — and both write `last_checkin` either way.
        assert_eq!(checkin_state(0, "今天已签到"), CheckinState::Checked);
        assert!(checkin_state(0, "今天已签到").counts());
    }

    #[test]
    fn a_failure_containing_the_already_marker_is_still_a_failure() {
        // "已签到" is a substring of "已签到天数不足", so on `code = 0` the
        // failure hint has to win or this reads as a success.
        assert_eq!(
            checkin_state(0, "签到失败，已签到天数不足 7 天"),
            CheckinState::Failed
        );
    }

    #[test]
    fn a_pending_marker_is_not_a_success() {
        for hint in ["处理中", "请勿重复操作", "系统繁忙", "稍后再试"] {
            let state = checkin_state(0, &format!("请求{hint}"));
            assert_eq!(state, CheckinState::Pending, "{hint}");
            assert!(!state.counts());
        }
    }

    #[test]
    fn a_failure_marker_is_not_a_success() {
        assert_eq!(
            checkin_state(0, "签到失败，已签到天数不足 7 天"),
            CheckinState::Failed
        );
        assert!(!checkin_state(0, "签到失败").counts());
    }

    #[test]
    fn an_unknown_code_is_a_failure() {
        assert_eq!(checkin_state(400, "bad request"), CheckinState::Failed);
    }

    #[test]
    fn only_checked_and_already_count() {
        assert!(CheckinState::Checked.counts());
        assert!(CheckinState::Already.counts());
        assert!(!CheckinState::Pending.counts());
        assert!(!CheckinState::Failed.counts());
    }

    #[test]
    fn checkin_status_requires_the_strict_boolean_pair() {
        let status = |body: &str| {
            checkin_activity(
                &serde_json::from_str::<Value>(body).unwrap_or_else(|err| panic!("{err}")),
            )
        };
        assert_eq!(
            status(r#"{"code":0,"data":{"active":true,"today_checked_in":false}}"#),
            CheckinActivity::Ready
        );
        assert_eq!(
            status(r#"{"code":0,"data":{"active":true,"today_checked_in":true}}"#),
            CheckinActivity::Already
        );
        assert_eq!(
            status(r#"{"code":0,"data":{"active":false,"today_checked_in":false}}"#),
            CheckinActivity::Unavailable
        );
        assert_eq!(
            status(r#"{"code":1,"data":{"active":true,"today_checked_in":false}}"#),
            CheckinActivity::Unknown
        );
        assert_eq!(
            status(r#"{"code":0,"data":{"active":true,"today_checked_in":"false"}}"#),
            CheckinActivity::Unknown
        );
        assert_eq!(
            status(r#"{"code":0,"data":{"active":false,"today_checked_in":true}}"#),
            CheckinActivity::Already
        );
        assert_eq!(
            status(r#"{"code":0,"data":{"today_checked_in":false}}"#),
            CheckinActivity::Unknown,
            "a missing active flag must not count as open"
        );
    }

    #[test]
    fn a_missing_box_quota_is_unknown_rather_than_zero() {
        let boxes = |body: &str| {
            affordable_boxes(
                &serde_json::from_str::<Value>(body).unwrap_or_else(|err| panic!("{err}")),
            )
        };
        assert_eq!(boxes(r#"{"affordable":3}"#), Some(3));
        assert_eq!(boxes(r#"{"affordable":0}"#), Some(0));
        assert_eq!(boxes(r#"{"affordable":2.0}"#), Some(2));
        assert_eq!(boxes(r#"{"affordable":"4"}"#), Some(4));
        assert_eq!(boxes(r#"{"max_open_count":1}"#), None);
        assert_eq!(boxes(r#"{"affordable":null}"#), None);
        assert_eq!(boxes(r#"{"affordable":-1}"#), None);
    }
}
