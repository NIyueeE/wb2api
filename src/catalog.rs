//! The model catalogue behind `GET /v1/models`.
//!
//! The upstream publishes its catalogue on `/v3/config`, which the gateway
//! caches and reshapes into `OpenAI` entries. When the upstream cannot be reached —
//! a cold start with no network, a credential that has just expired — the gateway
//! falls back to a bundled snapshot rather than advertising an empty list, so a
//! client never concludes "this instance has no models" and gives up.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::config::Settings;
use crate::error::{Error, Result};
use crate::http::HttpClient;
use crate::realm::Realm;

/// The path the catalogue is published on.
const CONFIG_PATH: &str = "/v3/config";
/// How long a fetched catalogue stays fresh.
const TTL: Duration = Duration::from_secs(300);

/// One model entry, as `/v1/models` advertises it.
#[derive(Debug, Clone)]
pub struct ModelEntry {
    /// The model id a client sends.
    pub id: String,
    /// The display name.
    pub name: String,
    /// The English description.
    pub description: String,
    /// Whether the model accepts image input.
    pub vision: bool,
    /// Whether the model accepts tool definitions.
    pub tool_calls: bool,
    /// Whether the model produces a reasoning trace.
    pub reasoning: bool,
    /// The context window in tokens, when known.
    pub context_length: Option<i64>,
    /// The maximum output tokens, when known.
    pub max_output_tokens: Option<i64>,
}

impl ModelEntry {
    /// Builds the OpenAI-shaped entry.
    #[must_use]
    pub fn to_json(&self, created: i64) -> Value {
        let mut item = Map::new();
        item.insert("id".to_owned(), Value::String(self.id.clone()));
        item.insert("object".to_owned(), Value::String("model".to_owned()));
        item.insert("created".to_owned(), Value::from(created));
        item.insert("owned_by".to_owned(), Value::String("workbuddy".to_owned()));
        if !self.name.is_empty() {
            item.insert("name".to_owned(), Value::String(self.name.clone()));
        }
        if !self.description.is_empty() {
            item.insert(
                "description".to_owned(),
                Value::String(self.description.clone()),
            );
        }
        // `/v1/models` has no standard for capabilities, so the flags are emitted
        // under every spelling the common clients read.
        let inputs = if self.vision {
            Value::Array(vec![
                Value::String("text".to_owned()),
                Value::String("image".to_owned()),
            ])
        } else {
            Value::Array(vec![Value::String("text".to_owned())])
        };
        item.insert(
            "capabilities".to_owned(),
            serde_json::json!({
                "vision": self.vision,
                "tool_calls": self.tool_calls,
                "reasoning": self.reasoning,
            }),
        );
        item.insert("supports_vision".to_owned(), Value::Bool(self.vision));
        item.insert(
            "supports_tool_calls".to_owned(),
            Value::Bool(self.tool_calls),
        );
        item.insert("supports_reasoning".to_owned(), Value::Bool(self.reasoning));
        item.insert("vision".to_owned(), Value::Bool(self.vision));
        item.insert("multimodal".to_owned(), Value::Bool(self.vision));
        item.insert(
            "abilities".to_owned(),
            serde_json::json!({
                "vision": self.vision,
                "functionCall": self.tool_calls,
                "reasoning": self.reasoning,
            }),
        );
        item.insert("input_modalities".to_owned(), inputs.clone());
        item.insert(
            "output_modalities".to_owned(),
            Value::Array(vec![Value::String("text".to_owned())]),
        );
        item.insert(
            "modalities".to_owned(),
            serde_json::json!({"input": inputs, "output": ["text"]}),
        );
        if let Some(context) = self.context_length {
            item.insert("context_length".to_owned(), Value::from(context));
            item.insert("max_input_tokens".to_owned(), Value::from(context));
        }
        if let Some(output) = self.max_output_tokens {
            item.insert("max_output_tokens".to_owned(), Value::from(output));
            item.insert("max_completion_tokens".to_owned(), Value::from(output));
        }
        Value::Object(item)
    }
}

/// A cached catalogue for one region.
#[derive(Debug, Clone)]
struct CacheEntry {
    /// When the catalogue was fetched.
    at: Instant,
    /// The entries.
    entries: Vec<ModelEntry>,
    /// Where the entries came from.
    source: &'static str,
}

/// The catalogue, cached per region with a single in-flight fetch.
#[derive(Debug, Default)]
pub struct ModelCatalog {
    /// The per-region cache.
    cache: Mutex<HashMap<Realm, CacheEntry>>,
}

impl ModelCatalog {
    /// Loads the catalogue for the configured region.
    ///
    /// # Errors
    ///
    /// Returns an error only when the account store cannot be read; an
    /// unreachable upstream falls back to the bundled snapshot.
    pub async fn load(settings: &Settings) -> Result<Self> {
        let catalog = Self::default();
        let realm = Realm::default();
        catalog.refresh(settings, realm).await?;
        Ok(catalog)
    }

    /// Refreshes one region's cache.
    async fn refresh(&self, settings: &Settings, realm: Realm) -> Result<()> {
        let cached = self
            .cache
            .lock()
            .map_err(|_| Error::Store("the catalogue cache is poisoned".to_owned()))?
            .get(&realm)
            .filter(|entry| entry.at.elapsed() < TTL)
            .cloned();
        if cached.is_some() {
            return Ok(());
        }

        let (entries, source) = match fetch_remote(settings, realm).await {
            Some(entries) => (entries, "remote"),
            None => (bundled(realm), "bundled"),
        };
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(
                realm,
                CacheEntry {
                    at: Instant::now(),
                    entries,
                    source,
                },
            );
        }
        Ok(())
    }

    /// The entries of one region, refreshing when the cache is stale.
    ///
    /// # Errors
    ///
    /// Returns an error when the cache lock is poisoned.
    pub async fn entries(&self, settings: &Settings, realm: Realm) -> Result<Vec<ModelEntry>> {
        self.refresh(settings, realm).await?;
        self.cache
            .lock()
            .map_err(|_| Error::Store("the catalogue cache is poisoned".to_owned()))?
            .get(&realm)
            .map(|entry| entry.entries.clone())
            .ok_or_else(|| Error::Store("the catalogue cache is empty".to_owned()))
    }

    /// The entries as `/v1/models` data.
    ///
    /// # Errors
    ///
    /// Returns an error when the catalogue cannot be read.
    pub async fn entries_json(&self, settings: &Settings, realm: Realm) -> Result<Vec<Value>> {
        let created = now_secs();
        Ok(self
            .entries(settings, realm)
            .await?
            .iter()
            .map(|entry| entry.to_json(created))
            .collect())
    }

    /// Where the current entries came from.
    ///
    /// # Errors
    ///
    /// Returns an error when the cache lock is poisoned.
    pub fn source(&self, realm: Realm) -> Result<&'static str> {
        Ok(self
            .cache
            .lock()
            .map_err(|_| Error::Store("the catalogue cache is poisoned".to_owned()))?
            .get(&realm)
            .map_or("none", |entry| entry.source))
    }
}

/// Fetches the catalogue from the upstream.
///
/// Returns `None` when there is no usable account, when the upstream answers
/// with an empty list, or when the call fails — every case falls back to the
/// bundled snapshot.
async fn fetch_remote(settings: &Settings, realm: Realm) -> Option<Vec<ModelEntry>> {
    let client = match HttpClient::new() {
        Ok(client) => client,
        Err(err) => {
            tracing::debug!("catalogue: cannot build a client: {err}");
            return None;
        }
    };
    let store = match crate::store::AccountStore::open(&settings.accounts_dir) {
        Ok(store) => store,
        Err(err) => {
            tracing::debug!("catalogue: cannot read the account store: {err}");
            return None;
        }
    };
    let Some(account) = store.usable(realm).into_iter().next() else {
        tracing::debug!("catalogue: no usable {realm} account to ask with");
        return None;
    };
    let url = format!("{}{CONFIG_PATH}", account.chat_base_url());
    // The desktop user agent decides which catalogue comes back; an unknown one
    // is a hard 400, so the region's fixed desktop UA is used rather than the
    // account's current identity.
    let headers = vec![
        (
            "Accept".to_owned(),
            "application/json, text/plain, */*".to_owned(),
        ),
        ("User-Agent".to_owned(), crate::identity::desktop_ua(realm)),
        ("Origin".to_owned(), realm.origin().to_owned()),
        ("Referer".to_owned(), format!("{}/", realm.origin())),
        (
            "Authorization".to_owned(),
            format!("Bearer {}", account.access_token),
        ),
        ("X-User-Id".to_owned(), account.uid.clone()),
        ("X-Domain".to_owned(), account.domain.clone()),
    ];
    let payload = match client.get_json(&url, &headers).await {
        Ok(payload) => payload,
        Err(err) => {
            tracing::debug!("catalogue: {url} failed: {err}");
            return None;
        }
    };
    let entries = parse_remote_catalog(&payload);
    if entries.is_empty() {
        tracing::debug!("catalogue: {url} answered with an empty list");
        return None;
    }
    Some(entries)
}

/// Parses a `/v3/config` answer into model entries.
///
/// The picker's list rides in `agents[].models` as bare ids — under a `data` key
/// in the endpoint's answer, at the top level in the desktop cache file — while
/// the per-model metadata lives in a separate `models` array.
#[must_use]
pub fn parse_remote_catalog(payload: &Value) -> Vec<ModelEntry> {
    let mut roots = vec![payload];
    if let Some(data) = payload.get("data") {
        roots.push(data);
    }
    let mut cli_lists: Vec<&Vec<Value>> = Vec::new();
    let mut other_lists: Vec<&Vec<Value>> = Vec::new();
    for root in roots {
        let Some(agents) = root.get("agents") else {
            continue;
        };
        let entries: Vec<(Option<&str>, &Value)> = match agents {
            Value::Object(object) => object.iter().map(|(k, v)| (Some(k.as_str()), v)).collect(),
            Value::Array(items) => items
                .iter()
                .map(|item| (item.get("name").and_then(Value::as_str), item))
                .collect(),
            _ => Vec::new(),
        };
        for (name, entry) in entries {
            let Some(models) = entry.get("models").and_then(Value::as_array) else {
                continue;
            };
            if models.first().and_then(Value::as_str).is_none() {
                continue;
            }
            if name.unwrap_or("").eq_ignore_ascii_case("cli") {
                cli_lists.push(models);
            } else {
                other_lists.push(models);
            }
        }
    }
    let pool = if cli_lists.is_empty() {
        &other_lists
    } else {
        &cli_lists
    };
    let Some(best) = pool.iter().max_by_key(|list| list.len()) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for value in *best {
        if let Some(id) = value.as_str()
            && !id.is_empty()
            && seen.insert(id.to_owned())
        {
            ids.push(id.to_owned());
        }
    }
    if ids.is_empty() {
        return Vec::new();
    }
    let meta = collect_metadata(payload);
    ids.into_iter()
        .map(|id| {
            let fields = meta.get(&id).cloned().unwrap_or(Value::Null);
            entry_from(&id, &fields)
        })
        .collect()
}

/// Collects the per-model metadata from anywhere in the answer.
fn collect_metadata(payload: &Value) -> HashMap<String, Value> {
    let mut meta = HashMap::new();
    walk(payload, &mut meta);
    meta
}

/// Walks the answer looking for `models` arrays of objects.
fn walk(node: &Value, out: &mut HashMap<String, Value>) {
    match node {
        Value::Object(object) => {
            if let Some(models) = object.get("models").and_then(Value::as_array)
                && let Some(first) = models.first()
                && first.get("id").is_some()
            {
                for item in models {
                    if let Some(id) = item.get("id").and_then(Value::as_str)
                        && !id.is_empty()
                    {
                        out.entry(id.to_owned()).or_insert_with(|| item.clone());
                    }
                }
            }
            for value in object.values() {
                walk(value, out);
            }
        }
        Value::Array(items) => {
            for value in items {
                walk(value, out);
            }
        }
        _ => {}
    }
}

/// Builds one entry from an id and its metadata.
fn entry_from(id: &str, meta: &Value) -> ModelEntry {
    let name = text(meta, "name");
    let description = text(meta, "descriptionEn");
    let description = if description.is_empty() {
        text(meta, "descriptionZh")
    } else {
        description
    };
    // `disabledMultimodal` explicitly turns image input off; absent means allowed.
    let vision = meta
        .get("supportsImages")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        && !meta
            .get("disabledMultimodal")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    ModelEntry {
        id: id.to_owned(),
        name,
        description,
        vision,
        tool_calls: meta
            .get("supportsToolCall")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        reasoning: meta
            .get("supportsReasoning")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        context_length: meta.get("maxInputTokens").and_then(Value::as_i64),
        max_output_tokens: meta.get("maxOutputTokens").and_then(Value::as_i64),
    }
}

/// Reads a string field, mapping anything else to an empty string.
fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The bundled snapshot, used when the upstream cannot be reached.
///
/// This is the China region's desktop catalogue, trimmed to the ids a client can
/// actually call. It is a floor, not a ceiling: a live fetch always wins.
#[must_use]
pub fn bundled(realm: Realm) -> Vec<ModelEntry> {
    match realm {
        Realm::Intl => Vec::new(),
        Realm::Cn => BUNDLED_CN
            .iter()
            .map(|(id, name, reasoning, vision, tools)| ModelEntry {
                id: (*id).to_owned(),
                name: (*name).to_owned(),
                description: String::new(),
                vision: *vision,
                tool_calls: *tools,
                reasoning: *reasoning,
                context_length: None,
                max_output_tokens: None,
            })
            .collect(),
    }
}

/// The bundled China catalogue.
const BUNDLED_CN: &[(&str, &str, bool, bool, bool)] = &[
    ("hy3", "Hy3", false, false, false),
    ("hy4-preview", "Hy4 preview", false, false, false),
    ("hy4-preview-f", "Hy4 preview", false, false, false),
    ("minimax-m2.5", "MiniMax-M2.5", false, false, false),
    ("glm-5v-turbo", "GLM-5v-Turbo", false, true, false),
    ("glm-5.3", "GLM-5.3", true, true, true),
    ("glm-5.3-flash", "GLM-5.3-Flash", false, false, true),
    ("glm-5.2", "GLM-5.2", true, true, true),
    ("glm-5.1", "GLM-5.1", true, true, true),
    ("glm-5.0-turbo", "GLM-5.0-Turbo", true, true, true),
    ("glm-4.6v", "GLM-4.6V", true, true, true),
    ("glm-4.6", "GLM-4.6", true, true, true),
    ("kimi-k3-1", "Kimi-K3", false, false, false),
    (
        "kimi-k2.8-preview",
        "Kimi-K2.8-Preview",
        false,
        false,
        false,
    ),
    ("kimi-k2-thinking", "Kimi-K2-Thinking", true, false, false),
    ("minimax-m3", "MiniMax-M3", false, false, false),
    ("minimax-m2.7", "MiniMax-M2.7", false, false, false),
    ("deepseek-v4-flash", "Deepseek-V4-Flash", false, false, true),
    (
        "deepseek-v4.1-flash",
        "Deepseek-V4.1-Flash",
        false,
        false,
        true,
    ),
    ("deepseek-v4-pro", "Deepseek-V4-Pro", false, false, true),
    ("deepseek-v3-2-volc", "DeepSeek-V3.2", false, false, true),
    ("deepseek-v3-1", "DeepSeek-V3.1", false, false, true),
    ("deepseek-r1-0528", "deepseek-r1", true, false, false),
    ("deepseek-v3-0324", "deepseek-v3", false, false, false),
    ("default-1.2", "Claude-4.0-Sonnet", false, false, false),
    (
        "hunyuan-2.0-instruct",
        "Hunyuan-2.0-Instruct",
        false,
        false,
        false,
    ),
    ("hunyuan-chat", "Hunyuan-Turbos", false, false, false),
];

/// Current Unix time in seconds.
fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picker_list_under_data_is_parsed() {
        let payload = serde_json::json!({
            "data": {
                "agents": {
                    "cli": {"models": ["a", "b", "a"]},
                    "other": {"models": ["x"]},
                },
                "models": [
                    {"id": "a", "name": "A", "supportsReasoning": true},
                    {"id": "b", "name": "B"},
                ],
            }
        });
        let entries = parse_remote_catalog(&payload);
        assert_eq!(entries.len(), 2, "duplicate ids are collapsed");
        assert_eq!(entries[0].id, "a");
        assert_eq!(entries[0].name, "A");
        assert!(entries[0].reasoning);
        assert_eq!(entries[1].id, "b");
    }

    #[test]
    fn the_cli_agent_wins_over_the_others() {
        let payload = serde_json::json!({
            "agents": [
                {"name": "other", "models": ["x", "y", "z"]},
                {"name": "cli", "models": ["a"]},
            ],
        });
        let entries = parse_remote_catalog(&payload);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "a");
    }

    #[test]
    fn an_empty_catalogue_reads_as_absent() {
        assert!(parse_remote_catalog(&serde_json::json!({"data": {"agents": {}}})).is_empty());
        assert!(parse_remote_catalog(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn a_metadata_list_without_ids_is_ignored() {
        let payload = serde_json::json!({"agents": {"cli": {"models": ["a"]}}, "models": [{"name": "no id"}]});
        let entries = parse_remote_catalog(&payload);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "");
    }

    #[test]
    fn disabled_multimodal_turns_vision_off() {
        let entry = entry_from(
            "m",
            &serde_json::json!({"supportsImages": true, "disabledMultimodal": true}),
        );
        assert!(!entry.vision);
        let enabled = entry_from("m", &serde_json::json!({"supportsImages": true}));
        assert!(enabled.vision);
    }

    #[test]
    fn an_entry_carries_every_capability_spelling() {
        let entry = ModelEntry {
            id: "m".to_owned(),
            name: "M".to_owned(),
            description: "desc".to_owned(),
            vision: true,
            tool_calls: true,
            reasoning: false,
            context_length: Some(128_000),
            max_output_tokens: Some(4096),
        };
        let json = entry.to_json(1);
        assert_eq!(json["id"], "m");
        assert_eq!(json["object"], "model");
        assert_eq!(json["owned_by"], "workbuddy");
        assert_eq!(json["capabilities"]["vision"], true);
        assert_eq!(json["supports_vision"], true);
        assert_eq!(json["abilities"]["functionCall"], true);
        assert_eq!(json["context_length"], 128_000);
        assert_eq!(json["max_output_tokens"], 4096);
    }

    #[test]
    fn the_bundled_snapshot_covers_the_china_region() {
        let entries = bundled(Realm::Cn);
        assert!(!entries.is_empty());
        assert!(entries.iter().any(|entry| entry.id == "deepseek-v4-flash"));
        assert!(
            bundled(Realm::Intl).is_empty(),
            "the international snapshot is not bundled"
        );
    }

    #[test]
    fn metadata_is_collected_from_anywhere_in_the_answer() {
        let payload = serde_json::json!({
            "nested": {"models": [{"id": "a", "maxInputTokens": 99}]},
        });
        let meta = collect_metadata(&payload);
        assert_eq!(
            meta.get("a")
                .and_then(|m| m.get("maxInputTokens"))
                .and_then(Value::as_i64),
            Some(99)
        );
    }
}
