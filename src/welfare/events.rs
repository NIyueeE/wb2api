//! The event payloads that light a growth task.
//!
//! The upstream de-duplicates on `(eventCode, id)`, so expert and team events
//! must carry a different id every time. The builders below rotate through a
//! pool for those, and mint a fresh conversation id for everything else.

use serde_json::{Map, Value};

use crate::account::Account;
use crate::catalog::ModelChoice;
use crate::welfare::tasks::{TaskKind, metadata_value};

/// The library document the `Library_read` task falls back to.
const LIBRARY_DOC_URL: &str = "https://www.workbuddy.cn/space/d/o0KWYeynteVv06UnAZqIFm";

/// The live task metadata an event builder may use.
///
/// Campaigns change resource ids far more often than they change the event
/// schema, so ids are read from the task's deep link or instruction first and
/// the constants below are only fallbacks.
#[derive(Debug, Clone, Copy)]
pub struct TaskContext<'a> {
    /// The task's live deep link.
    pub jump_url: &'a str,
    /// The task's live instruction text.
    pub description: &'a str,
}

/// The events one task needs, in the order the desktop client would send them.
///
/// `index` is the repetition number inside one task, and drives the rotating
/// expert and team ids. These convenience wrappers use the bundled free model;
/// production callers pass the live free model with [`build_events_with`].
#[must_use]
pub fn build_events(account: &Account, kind: TaskKind, index: u32) -> Vec<Value> {
    build_events_with(account, kind, index, None, None, None)
}

/// Builds the events with an optional fixed expert for an activity task.
///
/// A task whose upstream only accepts one real expert id passes that pair in;
/// the generic pool supplies every other expert and team event.
#[must_use]
pub fn build_events_for(
    account: &Account,
    kind: TaskKind,
    index: u32,
    expert: Option<(&str, &str)>,
) -> Vec<Value> {
    build_events_with(account, kind, index, expert, None, None)
}

/// Builds events with a live free model and optional task-supplied metadata.
///
/// `model` is the zero-credit model the event names for generic chat, expert,
/// automation and desktop-chain events. Model-specific tasks (`ModelChat` and
/// `NightChat`) keep the model their campaign requires. `source_url` is the
/// live task's jump URL, used where an event names a document. No branch makes
/// a model request: these are growth reports only, so no credit is spent.
#[must_use]
pub fn build_events_with(
    account: &Account,
    kind: TaskKind,
    index: u32,
    expert: Option<(&str, &str)>,
    model: Option<&ModelChoice>,
    context: Option<TaskContext<'_>>,
) -> Vec<Value> {
    let free = model
        .cloned()
        .unwrap_or_else(|| default_free_model(account));
    let required = required_model();
    let expert = match kind {
        TaskKind::Lighthouse => expert.or(Some(("ex_2cvvUZQhDyeJ", "腾讯轻量云专家"))),
        _ => expert,
    };
    match kind {
        TaskKind::Canvas => vec![canvas_event(account)],
        TaskKind::Template => vec![template_event(account, index, context)],
        TaskKind::Expert | TaskKind::Lighthouse => {
            vec![expert_event(account, index, "agent", expert, &free)]
        }
        TaskKind::Team => vec![expert_event(account, index, "team", expert, &free)],
        TaskKind::Skill => vec![skill_event(account, context)],
        TaskKind::Automation => vec![automation_event(account, &free)],
        TaskKind::Playbook => playbook_events(account, context),
        TaskKind::Chat => vec![chat_event(account, &free, "craft")],
        TaskKind::ModelChat => vec![chat_event(account, &required, "craft")],
        TaskKind::NightChat => vec![chat_event(account, &required, "night")],
        TaskKind::DesktopChat => desktop_chat_events(account, &free),
        TaskKind::Library => vec![library_event(account, context)],
        TaskKind::Skin => vec![skin_event(account, context)],
        TaskKind::BuddyApp => vec![buddy_app_event(account)],
    }
}

/// The model a task-specific campaign requires; these events still only
/// report metadata and never call the model.
fn required_model() -> ModelChoice {
    ModelChoice {
        id: "glm-5.2".to_owned(),
        name: "GLM-5.2".to_owned(),
    }
}

/// The bundled catalogue's free model, used when no live choice is supplied.
fn default_free_model(account: &Account) -> ModelChoice {
    let entries = crate::catalog::bundled(account.realm_enum());
    crate::catalog::first_free(&entries).map_or_else(
        || ModelChoice {
            id: "hy4free".to_owned(),
            name: "Hy4".to_owned(),
        },
        |entry| ModelChoice {
            id: entry.id.clone(),
            name: if entry.name.is_empty() {
                entry.id.clone()
            } else {
                entry.name.clone()
            },
        },
    )
}

/// Picks the expert id for one repetition.
fn expert_for(kind: TaskKind, index: u32) -> (&'static str, &'static str) {
    let pool = if kind == TaskKind::Team {
        crate::welfare::tasks::TEAM_ID_POOL
    } else {
        crate::welfare::tasks::EXPERT_ID_POOL
    };
    let slot = (index as usize) % pool.len();
    pool[slot]
}

/// A design canvas was created.
fn canvas_event(account: &Account) -> Value {
    let (conversation, request) = ids();
    event(
        "wbx_design_canvas_task_create",
        &[
            ("conversationId", conversation.clone()),
            ("requestId", request.clone()),
            ("source", "summon_keyword".to_owned()),
            ("isCustomModel", "false".to_owned()),
            ("name", String::new()),
            ("inputLength", "12".to_owned()),
            ("id", format!("wbx-canvas-{conversation}")),
            ("cost", "0".to_owned()),
            ("isSuccessful", "true".to_owned()),
            ("userId", account.uid.clone()),
        ],
    )
}

/// A template was used.
fn template_event(account: &Account, index: u32, context: Option<TaskContext<'_>>) -> Value {
    let (conversation, request) = ids();
    let name = context_value(context, &["templateName", "template_name"])
        .unwrap_or_else(|| "幻灯片".to_owned());
    event(
        "agent_task_created_with_template",
        &[
            ("isCustomModel", "true".to_owned()),
            ("id", index.to_string()),
            ("name", name),
            ("requestId", request),
            ("conversationId", conversation),
            ("userId", account.uid.clone()),
        ],
    )
}

/// An expert or a team was used.
fn expert_event(
    account: &Account,
    index: u32,
    expert_type: &str,
    expert: Option<(&str, &str)>,
    model: &ModelChoice,
) -> Value {
    let (conversation, request) = ids();
    let (id, name) = expert.unwrap_or_else(|| {
        expert_for(
            if expert_type == "team" {
                TaskKind::Team
            } else {
                TaskKind::Expert
            },
            index,
        )
    });
    event(
        "expert_actual_use",
        &[
            ("mode", "CLOUD".to_owned()),
            ("id", id.to_owned()),
            ("name", name.to_owned()),
            ("expertTitle", name.to_owned()),
            ("type", "02-Engineering".to_owned()),
            ("expertType", expert_type.to_owned()),
            ("source", "builtin".to_owned()),
            ("version", "1.0.2".to_owned()),
            ("cost", "0".to_owned()),
            ("characterCount", "12".to_owned()),
            ("conversationId", conversation),
            ("requestId", request.clone()),
            ("messageId", request),
            ("requestModelId", model.id.clone()),
            ("requestModelName", model.name.clone()),
            ("userId", account.uid.clone()),
        ],
    )
}

/// A skill was tried.
fn skill_event(account: &Account, context: Option<TaskContext<'_>>) -> Value {
    let skill_id = context_value(context, &["skillId", "skill_id"])
        .unwrap_or_else(|| "skill_2096525080079265792".to_owned());
    let name =
        context_value(context, &["skillName", "skill_name"]).unwrap_or_else(|| "pptx".to_owned());
    event(
        "skill_info",
        &[
            ("skillId", skill_id),
            ("name", name),
            ("userId", account.uid.clone()),
        ],
    )
}

/// An automation was created.
fn automation_event(account: &Account, model: &ModelChoice) -> Value {
    let (conversation, request) = ids();
    event(
        "automated_task_create_suc",
        &[
            ("name", "每周工作整理".to_owned()),
            ("type", "cron".to_owned()),
            ("source", "manually".to_owned()),
            ("modelId", model.id.clone()),
            ("modelIsThinking", "false".to_owned()),
            ("conversationId", conversation),
            ("requestId", request),
            (
                "schedule",
                r#"{"type":"recurring","rrule":"FREQ=WEEKLY;BYDAY=FR;BYHOUR=9;BYMINUTE=0"}"#
                    .to_owned(),
            ),
            ("prompt", "每周五自动整理本周工作".to_owned()),
            ("userId", account.uid.clone()),
        ],
    )
}

/// An inspiration case was opened and its prompt sent.
fn playbook_events(account: &Account, context: Option<TaskContext<'_>>) -> Vec<Value> {
    let (conversation, request) = ids();
    let now = now_millis();
    let playbook_id = context_value(context, &["playbookId", "caseId", "playbook_id", "case_id"])
        .unwrap_or_else(|| "worker-ledger-freedom-dashboard".to_owned());
    let playbook_name = context_value(
        context,
        &["playbookName", "caseName", "playbook_name", "case_name"],
    )
    .unwrap_or_else(|| "打工人小账本".to_owned());
    vec![
        event(
            "playbook_cta_click",
            &[
                ("id", playbook_id.clone()),
                ("name", playbook_name.clone()),
                ("type", "document".to_owned()),
                ("categoryId", String::new()),
                ("categoryName", String::new()),
                ("source", "discover".to_owned()),
                ("position", "0".to_owned()),
                ("conversationId", conversation.clone()),
                ("requestId", request.clone()),
                ("messageId", request.clone()),
                ("userId", account.uid.clone()),
            ],
        ),
        event_at(
            "playbook_prompt_send",
            now + 50,
            &[
                ("id", playbook_id),
                ("name", playbook_name),
                ("type", "document".to_owned()),
                ("categoryId", String::new()),
                ("categoryName", String::new()),
                ("promptLength", "30".to_owned()),
                ("isOfficial", "1".to_owned()),
                ("source", "discover".to_owned()),
                ("conversationId", conversation),
                ("requestId", request.clone()),
                ("messageId", request),
                ("skills", String::new()),
                ("skillNames", String::new()),
                ("userId", account.uid.clone()),
            ],
        ),
    ]
}

/// A chat was started, optionally in night mode.
fn chat_event(account: &Account, model: &ModelChoice, mode: &str) -> Value {
    let (conversation, request) = ids();
    event(
        "chat_request_send",
        &[
            ("mode", mode.to_owned()),
            ("conversationId", conversation),
            ("requestId", request),
            ("inputLength", "12".to_owned()),
            ("requestModelId", model.id.clone()),
            ("requestModelName", model.name.clone()),
            ("isPlan", "false".to_owned()),
            ("agentName", "default".to_owned()),
            ("agentType", "conversation".to_owned()),
            ("userId", account.uid.clone()),
        ],
    )
}

/// The six-event chain a successful desktop chat produces.
///
/// Split into three helpers so each step stays readable: the chain is long
/// because the upstream reads every field, not because the logic is deep.
fn desktop_chat_events(account: &Account, model: &ModelChoice) -> Vec<Value> {
    let now = now_millis();
    let conversation = format!("wb-richmeow-{now}-{}", uuid::Uuid::new_v4().simple());
    let request = format!("{conversation}-req");
    let message = format!("msg-{now}-{}", uuid::Uuid::new_v4().simple());
    let mut events = desktop_opening(account, &conversation, &request, &message, now, model);
    events.push(desktop_request(
        account,
        &conversation,
        &request,
        &message,
        now,
    ));
    events.extend(desktop_closing(
        account,
        &conversation,
        &request,
        &message,
        now,
        model,
    ));
    events
}

/// The opening half of the desktop chain: the task is created and the message
/// is sent.
fn desktop_opening(
    account: &Account,
    conversation: &str,
    request: &str,
    message: &str,
    now: u64,
    model: &ModelChoice,
) -> Vec<Value> {
    let nickname = account.nickname.clone();
    vec![
        desktop_event_at(
            "agent_task_created",
            now,
            &[
                ("userId", account.uid.clone()),
                ("userNickname", nickname.clone()),
                ("source", "LOCAL".to_owned()),
                ("name", "working".to_owned()),
                ("task_target", "local".to_owned()),
                ("mode", "craft".to_owned()),
                ("requestModelId", model.id.clone()),
                ("requestModelName", model.name.clone()),
                ("has_repo", "false".to_owned()),
                ("repo_type", "none".to_owned()),
                ("workspace_type", "empty".to_owned()),
                ("has_connector", "false".to_owned()),
                ("connector_types", "[]".to_owned()),
                ("has_mention", "false".to_owned()),
                ("mention_types", "[]".to_owned()),
                ("has_template", "false".to_owned()),
                ("action", String::new()),
                ("template_name", String::new()),
                ("has_expert", "false".to_owned()),
                ("expert_id", String::new()),
                ("expert_name", String::new()),
                ("expert_industry_id", String::new()),
                ("has_skill", "false".to_owned()),
                ("skill_names", "[]".to_owned()),
                ("conversationId", conversation.to_owned()),
                ("messageId", message.to_owned()),
                ("buddyId", String::new()),
                ("buddyName", String::new()),
            ],
        ),
        desktop_event_at(
            "chat_message_send",
            now + 20,
            &[
                ("userId", account.uid.clone()),
                ("userNickname", nickname.clone()),
                ("messageId", format!("{message}-ast")),
                ("historyCount", "0".to_owned()),
                ("isContextTruncated", "false".to_owned()),
                ("currentStepCount", "1".to_owned()),
                ("traceId", request.to_owned()),
                ("rootRequestId", request.to_owned()),
                ("parentConversationId", conversation.to_owned()),
                ("agentName", "cli".to_owned()),
                ("agentType", "main".to_owned()),
            ],
        ),
    ]
}

/// The request half of the desktop chain.
fn desktop_request(
    account: &Account,
    conversation: &str,
    request: &str,
    message: &str,
    now: u64,
) -> Value {
    desktop_event_at(
        "chat_request_send",
        now + 40,
        &[
            ("userId", account.uid.clone()),
            ("userNickname", account.nickname.clone()),
            ("inputLength", "24".to_owned()),
            ("isPlan", "false".to_owned()),
            ("isAutoExecuteTerminal", "false".to_owned()),
            ("isAutoModify", "false".to_owned()),
            ("codebaseEnable", "false".to_owned()),
            ("maxToken", "0".to_owned()),
            ("maxSteps", "500".to_owned()),
            ("temperature", "0".to_owned()),
            ("maxRetries", "0".to_owned()),
            ("mentionContexts", "[]".to_owned()),
            ("knowledgeId", "[]".to_owned()),
            ("knowledgeName", "[]".to_owned()),
            ("codebaseId", String::new()),
            ("mentionContextCount", "0".to_owned()),
            ("command", String::new()),
            ("recommendId", String::new()),
            ("skillId", String::new()),
            ("skillCount", "0".to_owned()),
            ("totalCount", "0".to_owned()),
            ("traceId", request.to_owned()),
            ("rootRequestId", request.to_owned()),
            ("parentConversationId", conversation.to_owned()),
            ("conversationId", conversation.to_owned()),
            ("messageId", message.to_owned()),
            ("agentName", "cli".to_owned()),
            ("agentType", "main".to_owned()),
        ],
    )
}

/// The closing half of the desktop chain.
fn desktop_closing(
    account: &Account,
    conversation: &str,
    request: &str,
    message: &str,
    now: u64,
    model: &ModelChoice,
) -> Vec<Value> {
    let nickname = account.nickname.clone();
    vec![
        desktop_event_at(
            "chat_message_response",
            now + 60,
            &[
                ("userId", account.uid.clone()),
                ("userNickname", nickname.clone()),
                ("messageId", format!("{message}-resp")),
                ("conversationId", conversation.to_owned()),
                ("requestId", request.to_owned()),
                ("agentName", "cli".to_owned()),
            ],
        ),
        desktop_event_at(
            "chat_request_response",
            now + 80,
            &[
                ("userId", account.uid.clone()),
                ("userNickname", nickname.clone()),
                ("conversationId", conversation.to_owned()),
                ("requestId", request.to_owned()),
                ("requestModelId", model.id.clone()),
                ("requestModelName", model.name.clone()),
                ("toolCallCount", "0".to_owned()),
                ("inputToken", "6".to_owned()),
                ("outputToken", "12".to_owned()),
                ("duration", "50".to_owned()),
                ("agentName", "cli".to_owned()),
            ],
        ),
        desktop_event_at(
            "agent_task_completed",
            now + 100,
            &[
                ("userId", account.uid.clone()),
                ("userNickname", nickname),
                ("conversationId", conversation.to_owned()),
                ("messageId", message.to_owned()),
                ("status", "success".to_owned()),
            ],
        ),
    ]
}

/// A library document was read.
fn library_event(account: &Account, context: Option<TaskContext<'_>>) -> Value {
    let page_url = context
        .map(|context| context.jump_url)
        .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
        .unwrap_or(LIBRARY_DOC_URL);
    event(
        "web_element_click",
        &[
            ("pageURL", page_url.to_owned()),
            ("elementId", "library_doc_intro_click".to_owned()),
            ("elementName", "WorkBuddy资料库介绍".to_owned()),
            ("os", "Win32".to_owned()),
            ("arch", String::new()),
            ("osVersion", "10.0".to_owned()),
            ("userAgent", "Mozilla/5.0".to_owned()),
            ("userId", account.uid.clone()),
        ],
    )
}

/// A theme was applied.
fn skin_event(account: &Account, context: Option<TaskContext<'_>>) -> Value {
    let theme_id = context_value(context, &["themeId", "skinId", "theme_id", "skin_id"])
        .unwrap_or_else(|| "theme-tkmw7j".to_owned());
    let theme_name = context_value(
        context,
        &["themeName", "skinName", "theme_name", "skin_name"],
    )
    .unwrap_or_else(|| "和平精英激战金秋".to_owned());
    event(
        "appearance_skin_apply",
        &[
            ("action", "apply".to_owned()),
            ("source", "settings_close".to_owned()),
            ("id", theme_id),
            ("vipLevel", "free".to_owned()),
            ("series", "craft".to_owned()),
            ("type", "unknown".to_owned()),
            ("name", theme_name),
            ("userId", account.uid.clone()),
        ],
    )
}

/// A Buddy application was opened.
fn buddy_app_event(account: &Account) -> Value {
    let (conversation, request) = ids();
    event(
        "buddy_app_open",
        &[
            ("conversationId", conversation),
            ("requestId", request),
            ("source", "discover".to_owned()),
            ("userId", account.uid.clone()),
        ],
    )
}

/// Reads a resource value from the live deep link, then the instruction.
fn context_value(context: Option<TaskContext<'_>>, keys: &[&str]) -> Option<String> {
    let context = context?;
    metadata_value(context.jump_url, keys).or_else(|| metadata_value(context.description, keys))
}

/// Builds one event at the current time.
fn event(code: &str, fields: &[(&str, String)]) -> Value {
    event_with_delay(code, now_millis(), fields, true)
}

/// Builds one event at a given time.
fn event_at(code: &str, timestamp: u64, fields: &[(&str, String)]) -> Value {
    event_with_delay(code, timestamp, fields, true)
}

/// Builds a desktop-chain event, which does not carry `reportDelay`.
fn desktop_event_at(code: &str, timestamp: u64, fields: &[(&str, String)]) -> Value {
    event_with_delay(code, timestamp, fields, false)
}

/// Builds an event and gives known schema fields their JSON types.
///
/// The builders keep their values as text, but the upstream rejects a
/// stringified count or flag. These key lists mirror the desktop client's
/// event schema.
fn event_with_delay(
    code: &str,
    timestamp: u64,
    fields: &[(&str, String)],
    report_delay: bool,
) -> Value {
    let mut object = Map::new();
    object.insert("eventCode".to_owned(), Value::String(code.to_owned()));
    object.insert("timestamp".to_owned(), Value::from(timestamp));
    if report_delay {
        object.insert("reportDelay".to_owned(), Value::from(0));
    }
    for (key, value) in fields {
        object.insert((*key).to_owned(), typed_field(key, value));
    }
    Value::Object(object)
}

/// Gives one builder field the type the upstream schema expects.
fn typed_field(key: &str, value: &str) -> Value {
    const BOOLS: [&str; 14] = [
        "isCustomModel",
        "isSuccessful",
        "isPlan",
        "modelIsThinking",
        "isContextTruncated",
        "has_repo",
        "has_connector",
        "has_mention",
        "has_template",
        "has_expert",
        "has_skill",
        "isAutoExecuteTerminal",
        "isAutoModify",
        "codebaseEnable",
    ];
    const NUMBERS: [&str; 19] = [
        "inputLength",
        "cost",
        "characterCount",
        "position",
        "promptLength",
        "isOfficial",
        "historyCount",
        "currentStepCount",
        "maxToken",
        "maxSteps",
        "temperature",
        "maxRetries",
        "mentionContextCount",
        "skillCount",
        "totalCount",
        "toolCallCount",
        "inputToken",
        "outputToken",
        "duration",
    ];
    const ARRAYS: [&str; 6] = [
        "connector_types",
        "mention_types",
        "skill_names",
        "mentionContexts",
        "knowledgeId",
        "knowledgeName",
    ];
    if BOOLS.contains(&key) {
        return Value::Bool(value == "true");
    }
    if NUMBERS.contains(&key) {
        return value
            .parse::<i64>()
            .map_or_else(|_| Value::from(0), Value::from);
    }
    if ARRAYS.contains(&key) || key == "schedule" {
        return serde_json::from_str(value).unwrap_or(Value::Null);
    }
    Value::String(value.to_owned())
}

/// A fresh conversation and request id pair.
///
/// The timestamp alone is not enough: two events reported inside the same
/// millisecond would collide, and the upstream de-duplicates on the id.
fn ids() -> (String, String) {
    let conversation = format!("wb-task-{}-{}", now_millis(), uuid::Uuid::new_v4().simple());
    let request = format!("{conversation}-req");
    (conversation, request)
}

/// Current time in milliseconds.
fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account() -> Account {
        Account::from_json(&serde_json::json!({
            "uid": "u1", "nickname": "tester", "realm": "cn", "accessToken": "t",
        }))
    }

    fn code_of(event: &Value) -> String {
        event
            .get("eventCode")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }

    #[test]
    fn every_event_carries_the_user_and_a_code() {
        for kind in [
            TaskKind::Canvas,
            TaskKind::Template,
            TaskKind::Expert,
            TaskKind::Team,
            TaskKind::Skill,
            TaskKind::Automation,
            TaskKind::Playbook,
            TaskKind::Chat,
            TaskKind::ModelChat,
            TaskKind::NightChat,
            TaskKind::DesktopChat,
            TaskKind::Library,
            TaskKind::Skin,
            TaskKind::BuddyApp,
            TaskKind::Lighthouse,
        ] {
            let events = build_events(&account(), kind, 0);
            assert!(!events.is_empty(), "{kind:?} produced no events");
            for event in &events {
                assert!(
                    !code_of(event).is_empty(),
                    "{kind:?} produced a codeless event"
                );
                assert_eq!(
                    event.get("userId").and_then(Value::as_str),
                    Some("u1"),
                    "{kind:?} is missing the userId"
                );
            }
        }
    }

    #[test]
    fn an_activity_task_names_its_fixed_expert() {
        let fixed = crate::welfare::tasks::fixed_expert("WorkBuddy_Valorant").unwrap_or(("", ""));
        let events = build_events_for(&account(), TaskKind::Expert, 0, Some(fixed));
        assert_eq!(events[0]["id"], "ex_xQHHD1u5Jkua");
        assert_eq!(events[0]["expertTitle"], "无畏契约拼豆专家");
        let light = build_events(&account(), TaskKind::Lighthouse, 0);
        assert_eq!(light[0]["id"], "ex_2cvvUZQhDyeJ");
    }

    #[test]
    fn the_new_activity_tasks_are_catalogued() {
        for code in [
            "WorkBuddy_Valorant",
            "workstation_expert",
            "expert_use_maidehao",
            "expert_use_douyinyin",
            "expert_use_shangjia_xuanchuan",
            "expert_use_bowangwang",
            "Sequential_Tasks_7",
        ] {
            assert!(
                crate::welfare::tasks::spec_for(code).is_some(),
                "{code} is missing"
            );
        }
        assert_eq!(
            crate::welfare::tasks::spec_for("Sequential_Tasks_7").map(|spec| spec.kind),
            Some(TaskKind::Playbook)
        );
    }

    #[test]
    fn the_night_chat_uses_the_night_mode() {
        let events = build_events(&account(), TaskKind::NightChat, 0);
        assert_eq!(events[0]["mode"], "night");
    }

    #[test]
    fn generic_events_use_the_supplied_model() {
        let model = ModelChoice {
            id: "free-test".to_owned(),
            name: "Free Test".to_owned(),
        };
        let chat = build_events_with(&account(), TaskKind::Chat, 0, None, Some(&model), None);
        assert_eq!(chat[0]["requestModelId"], "free-test");
        assert_eq!(chat[0]["requestModelName"], "Free Test");
        let expert = build_events_with(&account(), TaskKind::Expert, 0, None, Some(&model), None);
        assert_eq!(expert[0]["requestModelId"], "free-test");
        let automation = build_events_with(
            &account(),
            TaskKind::Automation,
            0,
            None,
            Some(&model),
            None,
        );
        assert_eq!(automation[0]["modelId"], "free-test");
        let desktop = build_events_with(
            &account(),
            TaskKind::DesktopChat,
            0,
            None,
            Some(&model),
            None,
        );
        assert_eq!(desktop[0]["requestModelId"], "free-test");
        assert_eq!(desktop[4]["requestModelId"], "free-test");
    }

    #[test]
    fn generic_events_default_to_a_free_bundled_model() {
        let entries = crate::catalog::bundled(crate::realm::Realm::Cn);
        let free = crate::catalog::first_free(&entries)
            .map_or_else(|| panic!("bundled free model"), |entry| entry.id.clone());
        let chat = build_events(&account(), TaskKind::Chat, 0);
        assert_eq!(chat[0]["requestModelId"], free);
        let desktop = build_events(&account(), TaskKind::DesktopChat, 0);
        assert_eq!(desktop[0]["requestModelId"], free);
        let model_chat = build_events(&account(), TaskKind::ModelChat, 0);
        assert_eq!(model_chat[0]["requestModelId"], "glm-5.2");
    }

    #[test]
    fn cost_fields_stay_zero() {
        let canvas = build_events(&account(), TaskKind::Canvas, 0);
        assert_eq!(canvas[0]["cost"], 0);
        let expert = build_events(&account(), TaskKind::Expert, 0);
        assert_eq!(expert[0]["cost"], 0);
    }

    #[test]
    fn a_library_task_keeps_its_live_document_url() {
        let source_url = "https://example.com/live-doc";
        let events = build_events_with(
            &account(),
            TaskKind::Library,
            0,
            None,
            None,
            Some(TaskContext {
                jump_url: source_url,
                description: "",
            }),
        );
        assert_eq!(events[0]["pageURL"], source_url);
    }

    #[test]
    fn live_metadata_replaces_stale_resource_ids() {
        let context = TaskContext {
            jump_url: "https://www.workbuddy.cn/task?skillId=skill_live&skillName=live_skill&caseId=case_live&caseName=Live%20Case&themeId=theme_live&themeName=Live%20Theme",
            description: "",
        };
        let skill = build_events_with(&account(), TaskKind::Skill, 0, None, None, Some(context));
        assert_eq!(skill[0]["skillId"], "skill_live");
        assert_eq!(skill[0]["name"], "live_skill");
        let playbook =
            build_events_with(&account(), TaskKind::Playbook, 0, None, None, Some(context));
        assert_eq!(playbook[0]["id"], "case_live");
        assert_eq!(playbook[0]["name"], "Live Case");
        let skin = build_events_with(&account(), TaskKind::Skin, 0, None, None, Some(context));
        assert_eq!(skin[0]["id"], "theme_live");
        assert_eq!(skin[0]["name"], "Live Theme");
    }

    #[test]
    fn the_model_chat_names_its_model() {
        let events = build_events(&account(), TaskKind::ModelChat, 0);
        assert_eq!(events[0]["requestModelId"], "glm-5.2");
    }

    #[test]
    fn the_playbook_sends_two_events() {
        let events = build_events(&account(), TaskKind::Playbook, 0);
        assert_eq!(events.len(), 2);
        assert_eq!(code_of(&events[0]), "playbook_cta_click");
        assert_eq!(code_of(&events[1]), "playbook_prompt_send");
        assert!(
            events[1]["timestamp"].as_u64() > events[0]["timestamp"].as_u64(),
            "the prompt must follow the click"
        );
    }

    #[test]
    fn the_desktop_chain_sends_six_ordered_events() {
        let events = build_events(&account(), TaskKind::DesktopChat, 0);
        assert_eq!(events.len(), 6);
        let codes: Vec<String> = events.iter().map(code_of).collect();
        assert_eq!(
            codes,
            vec![
                "agent_task_created",
                "chat_message_send",
                "chat_request_send",
                "chat_message_response",
                "chat_request_response",
                "agent_task_completed",
            ]
        );
        for pair in events.windows(2) {
            assert!(
                pair[1]["timestamp"].as_u64() >= pair[0]["timestamp"].as_u64(),
                "the chain must be ordered"
            );
        }
    }

    #[test]
    fn expert_ids_rotate_so_progress_advances() {
        let first = build_events(&account(), TaskKind::Expert, 0);
        let second = build_events(&account(), TaskKind::Expert, 1);
        assert_ne!(first[0]["id"], second[0]["id"]);
    }

    #[test]
    fn team_ids_differ_from_expert_ids() {
        let expert = build_events(&account(), TaskKind::Expert, 0);
        let team = build_events(&account(), TaskKind::Team, 0);
        assert_ne!(expert[0]["id"], team[0]["id"]);
        assert_eq!(team[0]["expertType"], "team");
    }

    #[test]
    fn the_automation_carries_a_schedule() {
        let events = build_events(&account(), TaskKind::Automation, 0);
        assert_eq!(
            events[0]["schedule"]["rrule"],
            "FREQ=WEEKLY;BYDAY=FR;BYHOUR=9;BYMINUTE=0"
        );
    }

    #[test]
    fn typed_fields_keep_their_json_types() {
        let chat = build_events(&account(), TaskKind::Chat, 0);
        assert!(chat[0]["inputLength"].is_u64());
        assert!(chat[0]["isPlan"].is_boolean());

        let desktop = build_events(&account(), TaskKind::DesktopChat, 0);
        assert!(desktop[0]["has_repo"].is_boolean());
        assert!(desktop[0]["connector_types"].is_array());
        assert!(desktop[1]["historyCount"].is_u64());
        assert!(desktop[4]["toolCallCount"].is_u64());
        assert!(desktop[0].get("reportDelay").is_none());

        let canvas = build_events(&account(), TaskKind::Canvas, 0);
        assert!(canvas[0]["isSuccessful"].is_boolean());
        assert!(canvas[0]["inputLength"].is_u64());
    }

    #[test]
    fn conversation_ids_are_fresh_each_call() {
        let first = build_events(&account(), TaskKind::Chat, 0);
        let second = build_events(&account(), TaskKind::Chat, 0);
        assert_ne!(first[0]["conversationId"], second[0]["conversationId"]);
    }
}
