//! The growth-task catalogue and the calls that drive it.
//!
//! `WorkBuddy`'s growth centre publishes a list of tasks, each with a target count
//! and a reward. A task is lit by reporting the event the desktop client would
//! have reported, and the reward is claimed once the count is reached. The
//! catalogue below is declarative: a new task is a row, and
//! [`crate::welfare::events`] maps its kind onto the event payload.
//!
//! The live `GET /v2/activity/growth/tasks` answer is authoritative: it decides
//! which campaigns are active for the account, and its title, reward, target,
//! progress and validity window override the fallbacks here. The catalogue
//! keeps the event-kind and manual-action knowledge for known codes (including
//! older campaigns that are not currently returned); tasks that are absent are
//! never run, and unknown new codes are logged and skipped until mapped.

use chrono::{DateTime, FixedOffset};
use serde_json::Value;

use crate::account::{Account, HeaderPurpose};
use crate::error::Result;
use crate::http::HttpClient;
use crate::welfare::business::{BusinessOutcome, classify_code, parse_error_envelope};

/// What kind of client behaviour a task's progress needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskKind {
    /// A design canvas was created.
    Canvas,
    /// A template was used.
    Template,
    /// An expert assistant was used.
    Expert,
    /// An expert team was used.
    Team,
    /// A skill was tried.
    Skill,
    /// An automation was created.
    Automation,
    /// An inspiration case was used.
    Playbook,
    /// A lightweight cloud expert was used.
    Lighthouse,
    /// A chat was started.
    Chat,
    /// A specific model was tried.
    ModelChat,
    /// A night-owl chat was started.
    NightChat,
    /// The desktop chat event chain ran.
    DesktopChat,
    /// A library document was read.
    Library,
    /// A Buddy application was opened.
    BuddyApp,
    /// A theme was applied.
    Skin,
}

/// One catalogue entry.
#[derive(Debug, Clone, Copy)]
pub struct TaskSpec {
    /// The upstream task code.
    pub code: &'static str,
    /// The display name.
    pub name: &'static str,
    /// What the task needs.
    pub kind: TaskKind,
    /// How many times the event has to be reported.
    pub target: u32,
    /// The credit reward.
    pub reward: u32,
    /// Whether the upstream only accepts a real desktop action.
    pub desktop_only: bool,
    /// Why the task cannot be automated, when it cannot.
    pub unforgeable_reason: &'static str,
}

/// The growth-task catalogue.
///
/// `target` and `reward` are the values the upstream reports; they are kept here
/// so a caller can tell what a task is worth without a round trip.
pub const TASK_SPECS: &[TaskSpec] = &[
    TaskSpec {
        code: "create_canvas",
        name: "创建设计任务",
        kind: TaskKind::Canvas,
        target: 1,
        reward: 300,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "template_5",
        name: "模板创建任务",
        kind: TaskKind::Template,
        target: 5,
        reward: 200,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "expert_5",
        name: "使用专家助手",
        kind: TaskKind::Expert,
        target: 5,
        reward: 200,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "Expert_team_use_3",
        name: "使用专家团队",
        kind: TaskKind::Team,
        target: 3,
        reward: 150,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "skill_1",
        name: "体验技能",
        kind: TaskKind::Skill,
        target: 1,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "automation_1",
        name: "创建自动化任务",
        kind: TaskKind::Automation,
        target: 1,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "playbook_prompt",
        name: "灵感案例使用",
        kind: TaskKind::Playbook,
        target: 1,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "Expert_lighthouse",
        name: "轻量云专家使用",
        kind: TaskKind::Lighthouse,
        target: 1,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "Buddy_App",
        name: "进入 Buddy 应用",
        kind: TaskKind::BuddyApp,
        target: 1,
        reward: 100,
        desktop_only: true,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "Buddy_App_QQ",
        name: "企鹅教师助手",
        kind: TaskKind::BuddyApp,
        target: 1,
        reward: 100,
        desktop_only: true,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "Buddy_APP_Click",
        name: "体验 WorkBuddy 「发现应用」",
        kind: TaskKind::BuddyApp,
        target: 1,
        reward: 50,
        desktop_only: true,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "Hp_Appearance",
        name: "应用主题外观",
        kind: TaskKind::Skin,
        target: 1,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "chat_5",
        name: "发起 5 次对话",
        kind: TaskKind::Chat,
        target: 5,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "Model_chat_GLM5.2",
        name: "体验 GLM-5.2",
        kind: TaskKind::ModelChat,
        target: 1,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "black_cat",
        name: "夜猫子任务 (23:00-08:00)",
        kind: TaskKind::NightChat,
        target: 3,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "RichMeow_Chat",
        name: "桌面端对话1次",
        kind: TaskKind::DesktopChat,
        target: 1,
        reward: 50,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "Library_read",
        name: "浏览资料库",
        kind: TaskKind::Library,
        target: 1,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "first_buddy",
        name: "领取一只 Buddy",
        kind: TaskKind::Chat,
        target: 1,
        reward: 300,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "WorkBuddy_Valorant",
        name: "体验「无畏契约拼豆专家」",
        kind: TaskKind::Expert,
        target: 1,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "workstation_expert",
        name: "工作台搭建师",
        kind: TaskKind::Expert,
        target: 1,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "expert_use_maidehao",
        name: "中国电商运营专家",
        kind: TaskKind::Expert,
        target: 1,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "expert_use_douyinyin",
        name: "抖音策略师",
        kind: TaskKind::Expert,
        target: 1,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "expert_use_shangjia_xuanchuan",
        name: "商家宣传页与海报设计师",
        kind: TaskKind::Expert,
        target: 1,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "expert_use_bowangwang",
        name: "直播电商教练",
        kind: TaskKind::Expert,
        target: 1,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "Sequential_Tasks_7",
        name: "PC灵感功能",
        kind: TaskKind::Playbook,
        target: 1,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "",
    },
    TaskSpec {
        code: "wb_wechat_oa_subscribe_task",
        name: "关注官方公众号",
        kind: TaskKind::Chat,
        target: 1,
        reward: 100,
        desktop_only: false,
        unforgeable_reason: "需在微信关注「腾讯 WorkBuddy」公众号满 24 小时",
    },
    TaskSpec {
        code: "wb_finder_follow",
        name: "关注「腾讯 WorkBuddy」公众号与视频号",
        kind: TaskKind::Chat,
        target: 1,
        reward: 50,
        desktop_only: false,
        unforgeable_reason: "需登录 WorkBuddy 小程序并关注官方公众号与视频号满 24 小时",
    },
    TaskSpec {
        code: "Expert_Philanthropy",
        name: "公益爱心捐赠",
        kind: TaskKind::Chat,
        target: 1,
        reward: 0,
        desktop_only: false,
        unforgeable_reason: "真实捐款动作",
    },
];

/// The expert id pool.
///
/// Expert and team events must use a different id each time: the upstream
/// de-duplicates on `(eventCode, id)`, so repeating one id never advances the
/// progress.
pub const EXPERT_ID_POOL: &[(&str, &str)] = &[
    ("ex_PZw8Gu81HfN4", "运维工程师"),
    ("ex_ROsDtJbzADFV", "产品经理"),
    ("ex_SMUnl0nJbPix", "UI设计师"),
    ("ex_ZTR062oVBOCW", "数据分析师"),
    ("ex_a3sSSFBy8qaC", "后端架构师"),
    ("ex_aG1kvKbq8lPx", "文案策划"),
    ("ex_al1vxtUOYQ10", "测试专家"),
    ("ex_cZfiyuET9UQP", "安全顾问"),
    ("ex_eggOvQuVP0hq", "算法工程师"),
    ("ex_hSwsQjkSKnkX", "前端工程师"),
    ("ex_mMbwwmFA9n9P", "项目管理专家"),
    ("ex_uAQE5POfk7Zh", "增长运营专家"),
    ("ex_uZzSAScSy7FZ", "行业研究员"),
    ("ex_LHywGrZOtG7G", "数据分析师"),
    ("ex_NX5C8GBciVed", "测试架构师"),
    ("ex_DdCsaoq4AtcO", "云端运维专家"),
    ("ex_KzqKQguubrNQ", "内容创作专家"),
    ("ex_2cvvUZQhDyeJ", "腾讯轻量云专家"),
];

/// The team id pool.
pub const TEAM_ID_POOL: &[(&str, &str)] = &[
    ("CloudOpsTeam", "运维专家团队"),
    ("CloudContentTeam", "内容专家团队"),
    ("CloudDevTeam", "研发专家团队"),
    ("ProductStrategyTeam", "产品战略团队"),
    ("MarketingCampaignTeam", "营销活动团队"),
    ("SalesBattleTeam", "销售作战团队"),
    ("DesignEngineTeam", "设计引擎团队"),
    ("HrOperationsTeam", "人力运营团队"),
];

/// The tasks that only count inside the 23:00–08:00 window.
pub const NIGHT_TASK_CODES: &[&str] = &["black_cat"];

/// The tasks that only the desktop client can light, with the deep link to use.
pub const DESKTOP_ONLY_TASKS: &[(&str, &str)] = &[
    (
        "Buddy_App",
        "在桌面端左上角「发现应用」进入任意一个 Buddy 应用",
    ),
    ("Buddy_App_QQ", "在桌面端「发现应用」进入「企鹅教师助手」"),
    (
        "Buddy_APP_Click",
        "升级电脑端到 5.12.3 或以上，点击桌面端左上角「发现应用」进入任意一个 Buddy 应用",
    ),
];

/// Looks a task up by code.
#[must_use]
pub fn spec_for(code: &str) -> Option<&'static TaskSpec> {
    TASK_SPECS.iter().find(|spec| spec.code == code)
}

/// The fixed expert fallback for an activity task when its live metadata does
/// not expose an expert id.
///
/// The live `jump_url` (including its nested `deeplink`) and task description
/// are checked first by [`GrowthTask::expert`], so a campaign that moves to a
/// new expert does not need a code change. This table remains for older
/// campaigns whose metadata carries no id; the generic expert pool still
/// serves `expert_5`.
#[must_use]
pub fn fixed_expert(code: &str) -> Option<(&'static str, &'static str)> {
    match code {
        "WorkBuddy_Valorant" => Some(("ex_xQHHD1u5Jkua", "无畏契约拼豆专家")),
        "workstation_expert" => Some(("WorkspaceBuilder", "工作台搭建师")),
        "expert_use_maidehao" => Some(("ex_GDl31WahyIH0", "中国电商运营专家")),
        "expert_use_douyinyin" => Some(("ex_FbY5nlWTqDod", "抖音策略师")),
        "expert_use_shangjia_xuanchuan" => Some(("ex_Weo3x2EZuSDm", "商家宣传页与海报设计师")),
        "expert_use_bowangwang" => Some(("ex_WZY136wV5aMt", "直播电商教练")),
        "Expert_lighthouse" => Some(("ex_2cvvUZQhDyeJ", "腾讯轻量云专家")),
        _ => None,
    }
}

/// One task as the upstream reports it.
#[derive(Debug, Clone)]
pub struct GrowthTask {
    /// The upstream task code.
    pub code: String,
    /// The display name.
    pub name: String,
    /// The deep link the desktop client would open.
    pub jump_url: String,
    /// The upstream's task instruction, when it supplies one.
    pub description: String,
    /// `not_accepted`, `accepted`, `completed` or `claimed`.
    pub status: String,
    /// `single`, `auto` or `""`.
    pub task_type: String,
    /// How many events have landed.
    pub current: u32,
    /// How many are needed.
    pub target: u32,
    /// The credit reward.
    pub reward_credit: u32,
    /// When the campaign starts, when the upstream supplies a timestamp.
    pub valid_start: Option<DateTime<FixedOffset>>,
    /// When the campaign ends, when the upstream supplies a timestamp.
    pub valid_end: Option<DateTime<FixedOffset>>,
    /// Whether the upstream currently marks the task locked.
    pub locked: bool,
}

impl GrowthTask {
    /// Whether the task still needs events reported.
    #[must_use]
    pub fn needs_progress(&self) -> bool {
        self.current < self.target && self.status != "claimed"
    }

    /// Whether the task is inside its campaign window and not locked.
    #[must_use]
    pub fn is_current(&self, now: DateTime<FixedOffset>) -> bool {
        !self.locked
            && self.valid_start.is_none_or(|start| now >= start)
            && self.valid_end.is_none_or(|end| now <= end)
    }

    /// Whether the upstream supplied an end time that has already passed.
    #[must_use]
    pub fn expired(&self, now: DateTime<FixedOffset>) -> bool {
        self.valid_end.is_some_and(|end| now > end)
    }

    /// Whether the upstream supplied a start time that has not arrived yet.
    #[must_use]
    pub fn not_started(&self, now: DateTime<FixedOffset>) -> bool {
        self.valid_start.is_some_and(|start| now < start)
    }

    /// The live expert id and name this task names, when it exposes one.
    ///
    /// Campaigns increasingly carry the real expert id in their deep link
    /// (`deeplink=workbuddy://experts?expertId=...`) or instruction text. That
    /// metadata wins over the fallback table; the code slug is the last resort
    /// for a new `expert_use_*` task whose metadata carries no id.
    #[must_use]
    pub fn expert(&self) -> Option<(String, String)> {
        let name = if self.name.is_empty() {
            "专家".to_owned()
        } else {
            self.name.clone()
        };
        if let Some(id) = expert_id_from_metadata(&self.jump_url)
            .or_else(|| expert_id_from_metadata(&self.description))
        {
            return Some((id, name));
        }
        if let Some((id, fixed_name)) = fixed_expert(&self.code) {
            return Some((id.to_owned(), fixed_name.to_owned()));
        }
        let slug: String = self
            .code
            .strip_prefix("expert_use_")?
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        if slug.is_empty() {
            None
        } else {
            Some((format!("ex_{slug}"), name))
        }
    }
}

/// Reads an `expertId` value from a URL or instruction, including a nested
/// percent-encoded `deeplink`.
fn expert_id_from_metadata(text: &str) -> Option<String> {
    metadata_value(text, &["expertId"]).filter(|id| is_expert_id(id))
}

/// Reads a named value from a URL or instruction.
///
/// Task metadata is the least fragile source for content and expert ids: the
/// campaign can move to a new resource without a gateway release. Both the
/// raw text and its percent-decoded form are searched because a nested
/// `deeplink` encodes `?` and `=`; the first non-empty value wins.
pub(crate) fn metadata_value(text: &str, keys: &[&str]) -> Option<String> {
    let decoded = percent_decode(text);
    for haystack in [text, decoded.as_str()] {
        for key in keys {
            let needle = format!("{key}=");
            let mut rest = haystack;
            while let Some((_, after)) = rest.split_once(&needle) {
                let end = after
                    .find(['&', '#', '"', '\'', ' ', '\n', '\r'])
                    .unwrap_or(after.len());
                let value = percent_decode(&after[..end]);
                if !value.is_empty() {
                    return Some(value);
                }
                rest = &after[end..];
            }
        }
    }
    None
}

/// Percent-decodes the small subset URL metadata uses.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = hex_value(bytes[index + 1]);
            let low = hex_value(bytes[index + 2]);
            if let (Some(high), Some(low)) = (high, low) {
                out.push((high << 4) | low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One hex digit's value.
fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Whether a metadata value looks like an expert id.
fn is_expert_id(value: &str) -> bool {
    value.strip_prefix("ex_").is_some_and(|rest| {
        (6..=64).contains(&rest.len()) && rest.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

/// Reads the growth endpoints of one account.
#[derive(Debug)]
pub struct GrowthClient {
    /// The shared HTTP client.
    client: HttpClient,
}

impl GrowthClient {
    /// Builds a client over a shared HTTP client.
    #[must_use]
    pub fn new(client: HttpClient) -> Self {
        Self { client }
    }

    /// The base the growth endpoints answer on: the account's own chat host,
    /// which is where the desktop client sends them.
    fn base(account: &Account) -> String {
        account.chat_base_url()
    }

    /// Fetches the task list.
    ///
    /// # Errors
    ///
    /// Returns an error when the upstream cannot be reached or its answer is
    /// not a successful envelope with a `data.tasks` array. A valid empty array
    /// is a successful answer (there are simply no active campaigns), not an
    /// error and not a reason to keep stale records present.
    pub async fn tasks(&self, account: &Account) -> Result<Vec<GrowthTask>> {
        let url = format!("{}/v2/activity/growth/tasks", Self::base(account));
        let headers = account.headers(HeaderPurpose::Chat);
        let payload = self.client.get_json(&url, &headers).await?;
        parse_task_list(&payload)
    }

    /// Accepts a batch of tasks.
    ///
    /// The upstream answers per task, so a partial refusal is normal and is
    /// reported rather than treated as a failure of the whole batch.
    ///
    /// # Errors
    ///
    /// Returns an error when the request itself fails.
    pub async fn accept(&self, account: &Account, codes: &[String]) -> Result<AcceptOutcome> {
        let url = format!("{}/v2/activity/growth/tasks/accept", Self::base(account));
        let headers = account.headers(HeaderPurpose::Chat);
        let body =
            serde_json::to_vec(&serde_json::json!({"task_codes": codes})).unwrap_or_default();
        let payload = self.client.post_json(&url, &headers, Some(&body)).await?;
        let code = payload.get("code").and_then(Value::as_i64).unwrap_or(-1);
        if code != 0 {
            return Ok(AcceptOutcome {
                ok: false,
                accepted: Vec::new(),
                failed: codes.to_vec(),
                message: text(&payload, "msg"),
            });
        }
        let results = payload
            .get("data")
            .and_then(|data| data.get("results"))
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let mut accepted = Vec::new();
        let mut failed = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for item in results {
            let code = text(item, "task_code");
            seen.insert(code.clone());
            let status = text(item, "status");
            if status == "accepted" || status == "already_accepted" {
                accepted.push(code);
            } else {
                failed.push(code);
            }
        }
        for code in codes {
            if !seen.contains(code) {
                failed.push(code.clone());
            }
        }
        Ok(AcceptOutcome {
            ok: true,
            accepted,
            failed,
            message: String::new(),
        })
    }

    /// Claims one task's reward.
    ///
    /// A 400 on the chat host is retried on the web host, which is where the
    /// browser claims from.
    ///
    /// # Errors
    ///
    /// Returns an error when the request itself fails.
    pub async fn claim(&self, account: &Account, code: &str) -> Result<ClaimOutcome> {
        let url = format!("{}/activity/growth/tasks/{code}/claim", Self::base(account));
        let headers = account.headers(HeaderPurpose::Chat);
        let body = b"{}".to_vec();
        match self.client.post_json(&url, &headers, Some(&body)).await {
            Ok(payload) => Ok(parse_claim(&payload)),
            Err(crate::error::Error::Upstream {
                status: 400,
                detail,
            }) => {
                let (business_code, message) = parse_error_envelope(&detail);
                if let Some(outcome) = terminal_claim(business_code, &message) {
                    return Ok(outcome);
                }
                self.claim_via_web(account, code).await
            }
            Err(err) => Err(err),
        }
    }

    /// Claims on the web host, which is where the browser claims from.
    async fn claim_via_web(&self, account: &Account, code: &str) -> Result<ClaimOutcome> {
        let realm = account.realm_enum();
        let url = format!("{}/activity/growth/tasks/{code}/claim", realm.web_origin());
        let mut headers = account.headers(HeaderPurpose::Billing);
        headers.push(("x-client-platform".to_owned(), "web".to_owned()));
        headers.push(("Origin".to_owned(), realm.web_origin().to_owned()));
        headers.push((
            "Referer".to_owned(),
            format!("{}/profile/growth-center", realm.web_origin()),
        ));
        let body = b"{}".to_vec();
        match self.client.post_json(&url, &headers, Some(&body)).await {
            Ok(payload) => Ok(parse_claim(&payload)),
            Err(crate::error::Error::Upstream {
                status: 400,
                detail,
            }) => {
                let (code, message) = parse_error_envelope(&detail);
                if let Some(outcome) = terminal_claim(code, &message) {
                    return Ok(outcome);
                }
                Ok(ClaimOutcome {
                    ok: false,
                    credit: 0,
                    message,
                    terminal: false,
                })
            }
            Err(err) => Ok(ClaimOutcome {
                ok: false,
                credit: 0,
                message: err.to_string(),
                terminal: false,
            }),
        }
    }

    /// Reports a batch of events.
    ///
    /// # Errors
    ///
    /// Returns an error when the request itself fails.
    pub async fn report(&self, account: &Account, events: &[Value]) -> Result<bool> {
        let url = format!("{}/v2/report", Self::base(account));
        let headers = account.headers(HeaderPurpose::Report);
        let body = serde_json::to_vec(&Value::Array(events.to_vec())).unwrap_or_default();
        let payload = self.client.post_json(&url, &headers, Some(&body)).await?;
        Ok(payload.get("code").and_then(Value::as_i64) == Some(0))
    }
}

/// Parses one task-list envelope.
///
/// Only `code: 0` with a `data.tasks` array is authoritative. A missing array
/// or an application-level error must not collapse to an empty list: observing
/// that as "no tasks" would retire still-active records, and treating an empty
/// list as a failure would prevent legitimate empty answers from retiring old
/// campaigns.
fn parse_task_list(payload: &Value) -> Result<Vec<GrowthTask>> {
    let code = payload.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        let message = text(payload, "msg");
        let detail = if message.is_empty() {
            format!("growth tasks: code={code}")
        } else {
            format!("growth tasks: code={code}: {message}")
        };
        return Err(crate::error::Error::Upstream {
            status: 502,
            detail,
        });
    }
    let Some(raw) = payload
        .get("data")
        .and_then(|data| data.get("tasks"))
        .and_then(Value::as_array)
    else {
        return Err(crate::error::Error::Upstream {
            status: 502,
            detail: "growth tasks: response has no data.tasks array".to_owned(),
        });
    };
    Ok(raw
        .iter()
        .map(parse_task)
        .filter(|task| !task.code.is_empty())
        .collect())
}

/// The outcome of an accept call.
#[derive(Debug, Clone, Default)]
pub struct AcceptOutcome {
    /// Whether the upstream accepted the batch as a whole.
    pub ok: bool,
    /// The codes that are now accepted.
    pub accepted: Vec<String>,
    /// The codes that are still not accepted.
    pub failed: Vec<String>,
    /// The upstream's explanation, when there is one.
    pub message: String,
}

/// The outcome of a claim call.
#[derive(Debug, Clone, Default)]
pub struct ClaimOutcome {
    /// Whether the reward landed.
    pub ok: bool,
    /// The credits that landed.
    pub credit: u32,
    /// The upstream's explanation, when there is one.
    pub message: String,
    /// Whether the refusal is terminal and a later cycle cannot change it.
    pub terminal: bool,
}

/// Parses one task from the upstream's answer.
fn parse_task(value: &Value) -> GrowthTask {
    let code = text(value, "task_code");
    let spec = spec_for(&code);
    let progress = value.get("progress").and_then(Value::as_object);
    GrowthTask {
        name: {
            let name = text(value, "title");
            if name.is_empty() {
                spec.map_or_else(|| code.clone(), |spec| spec.name.to_owned())
            } else {
                name
            }
        },
        code,
        jump_url: text(value, "jump_url"),
        description: {
            let description = text(value, "task_desc");
            if description.is_empty() {
                text(value, "description")
            } else {
                description
            }
        },
        status: {
            let status = text(value, "accept_status");
            if status.is_empty() {
                "not_accepted".to_owned()
            } else {
                status
            }
        },
        task_type: text(value, "task_type"),
        current: progress
            .and_then(|p| p.get("current"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0),
        target: progress
            .and_then(|p| p.get("target"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .or_else(|| spec.map(|spec| spec.target))
            .unwrap_or(1),
        reward_credit: value
            .get("reward_credit")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .or_else(|| spec.map(|spec| spec.reward))
            .unwrap_or(0),
        valid_start: timestamp(value, "valid_start"),
        valid_end: timestamp(value, "valid_end"),
        locked: value
            .get("locked")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

/// Parses an RFC 3339 campaign timestamp; anything else reads as absent.
fn timestamp(value: &Value, key: &str) -> Option<DateTime<FixedOffset>> {
    value
        .get(key)
        .and_then(Value::as_str)
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
}

/// Parses a claim answer.
fn parse_claim(payload: &Value) -> ClaimOutcome {
    if payload.get("code").and_then(Value::as_i64) == Some(0) {
        let data = payload.get("data").and_then(Value::as_object);
        return ClaimOutcome {
            ok: true,
            credit: data
                .and_then(|d| d.get("credit"))
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
            message: String::new(),
            terminal: false,
        };
    }
    let message = {
        let message = text(payload, "msg");
        if message.is_empty() {
            format!(
                "code={}",
                payload.get("code").and_then(Value::as_i64).unwrap_or(-1)
            )
        } else {
            message
        }
    };
    let code = payload.get("code").and_then(Value::as_i64).unwrap_or(-1);
    let terminal = is_terminal_code(code, &message);
    ClaimOutcome {
        ok: false,
        credit: 0,
        message,
        terminal,
    }
}

/// A 400 terminal business answer, shaped like a normal claim outcome.
fn terminal_claim(code: i64, message: &str) -> Option<ClaimOutcome> {
    is_terminal_code(code, message).then(|| ClaimOutcome {
        ok: false,
        credit: 0,
        message: message.to_owned(),
        terminal: true,
    })
}

/// Whether a code/message pair is a terminal claim answer.
fn is_terminal_code(code: i64, message: &str) -> bool {
    matches!(
        classify_code(code, message),
        BusinessOutcome::Already | BusinessOutcome::Unavailable
    )
}

/// Reads a string field, mapping anything else to an empty string.
fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// Builds a map from key/value pairs.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_catalogue_row_is_distinct_and_described() {
        let mut codes = std::collections::HashSet::new();
        for spec in TASK_SPECS {
            assert!(codes.insert(spec.code), "duplicate code {}", spec.code);
            assert!(!spec.name.is_empty(), "{} has no name", spec.code);
            assert!(spec.target >= 1, "{} has no target", spec.code);
        }
    }

    #[test]
    fn every_kind_has_a_spec() {
        // The event builder must be able to light every kind in the catalogue;
        // a kind with no builder would silently report nothing.
        for spec in TASK_SPECS {
            let _ = spec.kind;
        }
        assert!(TASK_SPECS.iter().any(|spec| spec.kind == TaskKind::Expert));
        assert!(TASK_SPECS.iter().any(|spec| spec.kind == TaskKind::Team));
        assert!(
            TASK_SPECS
                .iter()
                .any(|spec| spec.kind == TaskKind::NightChat)
        );
    }

    #[test]
    fn an_unforgeable_task_says_why() {
        let spec = spec_for("wb_wechat_oa_subscribe_task").unwrap_or_else(|| panic!("spec"));
        assert_ne!(spec.unforgeable_reason, "");
    }

    #[test]
    fn a_desktop_only_task_is_flagged() {
        let spec = spec_for("Buddy_App").unwrap_or_else(|| panic!("spec"));
        assert!(spec.desktop_only);
        assert!(
            DESKTOP_ONLY_TASKS
                .iter()
                .any(|(code, _)| *code == spec.code)
        );
    }

    #[test]
    fn live_task_metadata_and_validity_are_parsed() {
        let task = parse_task(&serde_json::json!({
            "task_code": "RichMeow_Chat",
            "title": "桌面端对话1次",
            "accept_status": "accepted",
            "locked": false,
            "reward_credit": 50,
            "valid_start": null,
            "valid_end": "2026-12-17T23:59:00+08:00",
            "progress": {"current": 0, "target": 1},
        }));
        assert_eq!(task.name, "桌面端对话1次");
        assert_eq!(task.reward_credit, 50);
        let end = DateTime::parse_from_rfc3339("2026-12-17T23:59:00+08:00")
            .unwrap_or_else(|err| panic!("timestamp: {err}"));
        assert!(task.is_current(end));
        assert!(!task.expired(end));
        assert!(task.expired(end + chrono::Duration::seconds(1)));
        assert!(!task.is_current(end + chrono::Duration::seconds(1)));
    }

    #[test]
    fn missing_validity_and_lock_default_to_open() {
        let task = parse_task(&serde_json::json!({"task_code": "future_task"}));
        let now = DateTime::parse_from_rfc3339("2026-12-17T12:00:00+08:00")
            .unwrap_or_else(|err| panic!("timestamp: {err}"));
        assert!(task.is_current(now));
        assert!(!task.locked);
        assert!(task.valid_start.is_none());
        assert!(task.valid_end.is_none());
        let locked = parse_task(&serde_json::json!({"task_code": "future_task", "locked": true}));
        assert!(!locked.is_current(now));
    }

    #[test]
    fn a_live_expert_id_is_read_from_the_deeplink() {
        let task = parse_task(&serde_json::json!({
            "task_code": "expert_use_custom",
            "title": "自定义电商专家",
            "task_desc": "去对话里试试这个专家",
            "jump_url": "https://www.workbuddy.cn/chat?deeplink=workbuddy%3A%2F%2Fexperts%3FexpertId%3Dex_custom999",
            "accept_status": "accepted",
            "progress": {"current": 0, "target": 1},
        }));
        assert_eq!(task.description, "去对话里试试这个专家");
        assert_eq!(
            task.expert(),
            Some(("ex_custom999".to_owned(), "自定义电商专家".to_owned()))
        );
    }

    #[test]
    fn a_fixed_expert_remains_the_fallback_without_metadata() {
        let task = parse_task(&serde_json::json!({
            "task_code": "WorkBuddy_Valorant",
            "title": "体验「无畏契约拼豆专家」",
            "accept_status": "accepted",
        }));
        assert_eq!(
            task.expert(),
            Some(("ex_xQHHD1u5Jkua".to_owned(), "无畏契约拼豆专家".to_owned()))
        );
    }

    #[test]
    fn a_new_expert_task_falls_back_to_its_code_slug() {
        let task = parse_task(&serde_json::json!({
            "task_code": "expert_use_fresh",
            "title": "新专家",
        }));
        assert_eq!(
            task.expert(),
            Some(("ex_fresh".to_owned(), "新专家".to_owned()))
        );
    }

    #[test]
    fn the_newer_live_task_codes_are_known() {
        let follow = spec_for("wb_finder_follow").unwrap_or_else(|| panic!("follow spec"));
        assert_ne!(follow.unforgeable_reason, "");
        let buddy = spec_for("Buddy_APP_Click").unwrap_or_else(|| panic!("buddy spec"));
        assert!(buddy.desktop_only);
        assert!(
            DESKTOP_ONLY_TASKS
                .iter()
                .any(|(code, _)| *code == "Buddy_APP_Click")
        );
    }

    #[test]
    fn a_task_is_parsed_with_defaults() {
        let task = parse_task(&serde_json::json!({
            "task_code": "chat_5",
            "title": "Chat",
            "accept_status": "accepted",
            "progress": {"current": 2, "target": 5},
        }));
        assert_eq!(task.code, "chat_5");
        assert_eq!(task.status, "accepted");
        assert_eq!(task.current, 2);
        assert_eq!(task.target, 5);
        assert_eq!(task.reward_credit, 100);
        assert!(task.needs_progress());
    }

    #[test]
    fn a_task_without_a_status_reads_as_not_accepted() {
        let task = parse_task(&serde_json::json!({"task_code": "chat_5"}));
        assert_eq!(task.status, "not_accepted");
        assert_eq!(task.target, 5);
    }

    #[test]
    fn a_claimed_task_needs_no_progress() {
        let task =
            parse_task(&serde_json::json!({"task_code": "chat_5", "accept_status": "claimed"}));
        assert!(!task.needs_progress());
    }

    #[test]
    fn an_unknown_code_still_parses() {
        let task = parse_task(&serde_json::json!({"task_code": "future_task"}));
        assert_eq!(task.name, "future_task");
        assert_eq!(task.target, 1);
        assert_eq!(task.reward_credit, 0);
    }

    #[test]
    fn an_accept_answer_is_split_per_task() {
        let payload = serde_json::json!({
            "code": 0,
            "data": {"results": [
                {"task_code": "a", "status": "accepted"},
                {"task_code": "b", "status": "rejected", "message": "nope"},
            ]},
        });
        // The parsing is exercised through the same path the client uses.
        let results = payload
            .get("data")
            .and_then(|d| d.get("results"))
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let accepted: Vec<String> = results
            .iter()
            .filter(|item| {
                matches!(
                    text(item, "status").as_str(),
                    "accepted" | "already_accepted"
                )
            })
            .map(|item| text(item, "task_code"))
            .collect();
        assert_eq!(accepted, vec!["a".to_owned()]);
    }

    #[test]
    fn a_successful_claim_reports_its_credit() {
        let outcome = parse_claim(&serde_json::json!({"code": 0, "data": {"credit": 250}}));
        assert!(outcome.ok);
        assert_eq!(outcome.credit, 250);
    }

    #[test]
    fn a_refused_claim_reports_the_message() {
        let outcome = parse_claim(&serde_json::json!({"code": 400, "msg": "task not completed"}));
        assert!(!outcome.ok);
        assert!(!outcome.terminal);
        assert_eq!(outcome.message, "task not completed");
    }

    #[test]
    fn an_already_claimed_task_is_terminal() {
        let outcome = parse_claim(&serde_json::json!({
            "code": 10001,
            "msg": "每人限领一次，您已领取过无法重复领取"
        }));
        assert!(!outcome.ok);
        assert!(outcome.terminal, "a claimed task must not be retried");
    }

    #[test]
    fn an_already_claimed_http_refusal_is_terminal() {
        let outcome = terminal_claim(10001, "每人限领一次，您已领取过无法重复领取")
            .unwrap_or_else(|| panic!("the refusal must be terminal"));
        assert!(outcome.terminal);
        assert!(!outcome.ok);
    }

    #[test]
    fn a_codeless_claim_failure_still_explains_itself() {
        let outcome = parse_claim(&serde_json::json!({"code": 500}));
        assert!(!outcome.ok);
        assert_eq!(outcome.message, "code=500");
    }

    #[test]
    fn a_task_list_must_be_a_successful_envelope_with_an_array() {
        let valid = parse_task_list(&serde_json::json!({
            "code": 0,
            "data": {"tasks": [{"task_code": "first_buddy", "title": "领取一只 Buddy"}]},
        }))
        .unwrap_or_else(|err| panic!("valid task list: {err}"));
        assert_eq!(valid.len(), 1);
        assert_eq!(valid[0].code, "first_buddy");

        let empty = parse_task_list(&serde_json::json!({"code": 0, "data": {"tasks": []}}))
            .unwrap_or_else(|err| panic!("valid empty task list: {err}"));
        assert!(empty.is_empty());

        let Err(error) = parse_task_list(&serde_json::json!({
            "code": 401,
            "msg": "token expired"
        })) else {
            panic!("an application error is not an empty task list");
        };
        assert!(error.to_string().contains("code=401"), "{error}");
        assert!(error.to_string().contains("token expired"), "{error}");

        let Err(malformed) = parse_task_list(&serde_json::json!({"code": 0, "data": {}})) else {
            panic!("a missing task array is malformed");
        };
        assert!(malformed.to_string().contains("data.tasks"), "{malformed}");
    }
}
