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

use crate::account::Account;
use crate::config::Settings;
use crate::error::{Error, Result};
use crate::http::HttpClient;
use crate::realm::Realm;

/// The path the catalogue is published on.
const CONFIG_PATH: &str = "/v3/config";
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
    /// The reasoning effort levels the catalogue says are selectable.
    ///
    /// Empty when the catalogue publishes no selectable list; the model is then
    /// either pinned to [`Self::reasoning_fixed_effort`] or unknown.
    pub reasoning_efforts: Vec<String>,
    /// A single effort the model is pinned to when no selectable list exists.
    pub reasoning_fixed_effort: Option<String>,
    /// The effort the catalogue names as the default.
    pub reasoning_default_effort: Option<String>,
    /// Whether the catalogue says thinking may be disabled.
    pub reasoning_can_disable: Option<bool>,
    /// The context window in tokens, when known.
    pub context_length: Option<i64>,
    /// The maximum output tokens, when known.
    pub max_output_tokens: Option<i64>,
    /// The credit multiplier the catalogue publishes, when it publishes one.
    pub credits: Option<CreditRate>,
}

/// One model's credit multiplier, as the catalogue publishes it.
///
/// The upstream spells it as a string — `x0.34 credits`, `x0.11`, `x0.00` — and
/// the spelling is the data: a value that does not carry a number is kept as
/// "published but unreadable" rather than being dropped, because an operator
/// looking at a rate column wants to see the upstream's own words.
#[derive(Debug, Clone)]
pub struct CreditRate {
    /// The upstream's string, verbatim.
    pub raw: String,
    /// The multiplier as a number, when the string carries one.
    pub multiplier: Option<f64>,
}

impl CreditRate {
    /// Reads one catalogue value.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(Self {
            raw: trimmed.to_owned(),
            multiplier: parse_multiplier(trimmed),
        })
    }

    /// Whether the catalogue prices this model as free.
    ///
    /// Only an explicit zero counts. An absent or unreadable value is unknown,
    /// not free — reporting an unknown model as free would understate what a
    /// request on it costs.
    #[must_use]
    pub fn is_free(&self) -> bool {
        self.multiplier == Some(0.0)
    }
}

/// Reads the number out of a catalogue rate string.
///
/// The catalogue spells it `x0.34 credits`; a leading `x`, `*` or `×` is a
/// decoration rather than part of the value, and everything from the first
/// character that cannot belong to a number is the unit.
fn parse_multiplier(raw: &str) -> Option<f64> {
    let text = raw.trim().to_ascii_lowercase();
    let digits = text.trim_start_matches(['x', '*', '×']);
    let end = digits
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(digits.len());
    let number = &digits[..end];
    if number.is_empty() || number == "." {
        return None;
    }
    number.parse().ok()
}

/// A model id and display name chosen for a synthetic growth event.
///
/// Growth reports carry model metadata but never call a model endpoint, so the
/// gateway can name a free model instead of a possibly billed one. The pair is
/// kept together because the upstream reports both fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    /// The model id the event names.
    pub id: String,
    /// The display name the event names.
    pub name: String,
}

/// The first catalogue entry the upstream explicitly prices at zero.
///
/// An absent or unreadable rate is not free, matching
/// [`CreditRate::is_free`]; catalogue order is the upstream's preference order.
#[must_use]
pub fn first_free(entries: &[ModelEntry]) -> Option<&ModelEntry> {
    entries
        .iter()
        .find(|entry| entry.credits.as_ref().is_some_and(CreditRate::is_free))
}

/// Fetches a free model for one account's welfare event reports.
///
/// Tries the live `/v3/config` first and falls back to the bundled snapshot
/// (which itself carries a free entry). The lookup is best-effort and bounded:
/// a failure or a slow config endpoint never blocks a welfare cycle, and the
/// caller still gets a free fallback when one exists. It is a catalogue read,
/// not a model call, so it consumes no credits.
pub async fn free_model_for(account: &Account, client: &HttpClient) -> Option<ModelChoice> {
    let live = fetch_for_account(account, client).await.unwrap_or_default();
    let entries = if live.is_empty() {
        bundled(account.realm_enum())
    } else {
        live
    };
    first_free(&entries).map(|entry| ModelChoice {
        id: entry.id.clone(),
        name: if entry.name.is_empty() {
            entry.id.clone()
        } else {
            entry.name.clone()
        },
    })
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
        item.insert("supports_images".to_owned(), Value::Bool(self.vision));
        item.insert(
            "supports_tool_calls".to_owned(),
            Value::Bool(self.tool_calls),
        );
        item.insert("supports_reasoning".to_owned(), Value::Bool(self.reasoning));
        item.insert("vision".to_owned(), Value::Bool(self.vision));
        item.insert("multimodal".to_owned(), Value::Bool(self.vision));
        insert_reasoning_controls(&mut item, self);
        item.insert(
            "abilities".to_owned(),
            serde_json::json!({
                "vision": self.vision,
                "functionCall": self.tool_calls,
                "function_call": self.tool_calls,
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
        // OpenRouter's shape, read by several multi-provider clients.
        let modality = if self.vision {
            "text+image->text"
        } else {
            "text->text"
        };
        item.insert(
            "architecture".to_owned(),
            serde_json::json!({
                "input_modalities": inputs,
                "output_modalities": ["text"],
                "modality": modality,
            }),
        );
        if let Some(context) = self.context_length {
            item.insert("context_length".to_owned(), Value::from(context));
            item.insert("max_input_tokens".to_owned(), Value::from(context));
        }
        if let Some(output) = self.max_output_tokens {
            item.insert("max_output_tokens".to_owned(), Value::from(output));
            item.insert("max_completion_tokens".to_owned(), Value::from(output));
        }
        // The rate is the catalogue's own figure, so it is published under the
        // upstream's spelling as well as as a number. A model the catalogue
        // prices at nothing is flagged; a model it says nothing about is not
        // reported as free, because an unknown rate is not a zero one.
        if let Some(rate) = &self.credits {
            item.insert("credits".to_owned(), Value::String(rate.raw.clone()));
            item.insert(
                "creditMultiplier".to_owned(),
                rate.multiplier.map_or(Value::Null, Value::from),
            );
            if rate.multiplier.is_some() {
                item.insert("isFree".to_owned(), Value::Bool(rate.is_free()));
            }
        }
        Value::Object(item)
    }
}

/// One consistent view of a region's catalogue: rows plus the provenance that
/// describes where they came from and whether the latest refresh succeeded.
#[derive(Debug, Clone)]
pub struct CatalogSnapshot {
    /// The model rows, in catalogue order.
    pub entries: Vec<ModelEntry>,
    /// Where the rows came from (`remote`, `bundled` or `none`).
    pub source: &'static str,
    /// When the rows were fetched, in epoch milliseconds.
    pub fetched_at: i64,
    /// Whether the latest refresh failed and these rows are a fallback.
    pub stale: bool,
}

/// A cached catalogue for one region.
#[derive(Debug, Clone)]
struct CacheEntry {
    /// When the catalogue was fetched, as a monotonic instant.
    at: Instant,
    /// When it was fetched, in epoch milliseconds, for a reader that has to
    /// show an age.
    fetched_at: i64,
    /// The entries.
    entries: Vec<ModelEntry>,
    /// Where the entries came from.
    source: &'static str,
    /// Whether the latest refresh failed and these entries are the last
    /// successful answer (or the bundled fallback), not a fresh fetch.
    stale: bool,
}

/// The catalogue, cached per region with a single in-flight fetch.
#[derive(Debug)]
pub struct ModelCatalog {
    /// The per-region cache.
    cache: Mutex<HashMap<Realm, CacheEntry>>,
    /// Serialises refreshes so a burst of requests spends one upstream call.
    refresh: tokio::sync::Mutex<()>,
}

impl Default for ModelCatalog {
    fn default() -> Self {
        Self {
            cache: Mutex::new(HashMap::new()),
            refresh: tokio::sync::Mutex::new(()),
        }
    }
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
        catalog.refresh(settings, realm, false).await?;
        Ok(catalog)
    }

    /// Refreshes one region's cache.
    ///
    /// `force` ignores the age of what is cached, which is what an operator
    /// asking for the rates *now* wants: a five-minute-old catalogue is a
    /// reasonable answer for a model list and a wrong one for "did the rate
    /// just change".
    async fn refresh(&self, settings: &Settings, realm: Realm, force: bool) -> Result<()> {
        if !force && self.fresh(settings, realm)? {
            return Ok(());
        }
        // One refresh per region at a time. A burst of cold /v1/models calls
        // otherwise turns into a burst of /v3/config calls, which is exactly the
        // traffic the upstream's WAF dislikes.
        let _guard = self.refresh.lock().await;
        if !force && self.fresh(settings, realm)? {
            return Ok(());
        }
        let previous = self
            .cache
            .lock()
            .map_err(|_| Error::Store("the catalogue cache is poisoned".to_owned()))?
            .get(&realm)
            .cloned();
        let (entries, source, fetched_at, stale) = match fetch_remote(settings, realm).await {
            Some(entries) => (entries, "remote", now_millis(), false),
            None => match previous {
                Some(entry) if entry.source == "remote" => {
                    tracing::warn!(
                        "catalogue refresh failed; keeping the last remote list fetched at {}",
                        entry.fetched_at
                    );
                    (entry.entries, "remote", entry.fetched_at, true)
                }
                _ => {
                    tracing::warn!(
                        "catalogue refresh failed; serving the bundled snapshot taken on {}",
                        BUNDLED_SNAPSHOT_DATE
                    );
                    (bundled(realm), "bundled", BUNDLED_TAKEN_AT_MS, true)
                }
            },
        };
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(
                realm,
                CacheEntry {
                    at: Instant::now(),
                    fetched_at,
                    entries,
                    source,
                    stale,
                },
            );
        }
        Ok(())
    }

    /// Whether the cached list is still inside the configured freshness window.
    fn fresh(&self, settings: &Settings, realm: Realm) -> Result<bool> {
        Ok(self
            .cache
            .lock()
            .map_err(|_| Error::Store("the catalogue cache is poisoned".to_owned()))?
            .get(&realm)
            .is_some_and(|entry| entry.at.elapsed() < settings.models_cache_ttl))
    }

    /// The entries of one region, refreshing when the cache is stale.
    ///
    /// # Errors
    ///
    /// Returns an error when the cache lock is poisoned.
    pub async fn entries(&self, settings: &Settings, realm: Realm) -> Result<Vec<ModelEntry>> {
        self.refresh(settings, realm, false).await?;
        self.cache
            .lock()
            .map_err(|_| Error::Store("the catalogue cache is poisoned".to_owned()))?
            .get(&realm)
            .map(|entry| entry.entries.clone())
            .ok_or_else(|| Error::Store("the catalogue cache is empty".to_owned()))
    }

    /// The entries of one region, fetched again even when the cache is fresh.
    ///
    /// This is the "what is the rate *now*" read: the cached answer may be five
    /// minutes old, which is fine for a model list and wrong for a number an
    /// operator is about to act on.
    ///
    /// # Errors
    ///
    /// Returns an error when the cache lock is poisoned.
    pub async fn entries_fresh(
        &self,
        settings: &Settings,
        realm: Realm,
    ) -> Result<Vec<ModelEntry>> {
        self.refresh(settings, realm, true).await?;
        self.entries(settings, realm).await
    }

    /// Rows and provenance read under one cache lock.
    ///
    /// The operator route needs all four together: reading them separately let
    /// a concurrent refresh pair rows from one fetch with another fetch's
    /// source time and staleness flag. Force-refreshing first and then taking
    /// one snapshot keeps the answer internally consistent.
    ///
    /// # Errors
    ///
    /// Returns an error when the cache lock is poisoned or the cache is empty.
    pub async fn snapshot_fresh(
        &self,
        settings: &Settings,
        realm: Realm,
    ) -> Result<CatalogSnapshot> {
        self.refresh(settings, realm, true).await?;
        let cache = self
            .cache
            .lock()
            .map_err(|_| Error::Store("the catalogue cache is poisoned".to_owned()))?;
        let entry = cache
            .get(&realm)
            .ok_or_else(|| Error::Store("the catalogue cache is empty".to_owned()))?;
        Ok(CatalogSnapshot {
            entries: entry.entries.clone(),
            source: entry.source,
            fetched_at: entry.fetched_at,
            stale: entry.stale,
        })
    }

    /// Where the current entries came from, and when they were fetched.
    ///
    /// # Errors
    ///
    /// Returns an error when the cache lock is poisoned.
    pub fn provenance(&self, realm: Realm) -> Result<(&'static str, i64)> {
        Ok(self
            .cache
            .lock()
            .map_err(|_| Error::Store("the catalogue cache is poisoned".to_owned()))?
            .get(&realm)
            .map_or(("none", 0), |entry| (entry.source, entry.fetched_at)))
    }

    /// Whether the latest refresh failed and the current entries are a fallback.
    ///
    /// A `remote` answer with `stale` set is the last successful live list; a
    /// `bundled` answer is the cold-start snapshot. Either way the rows are not
    /// the result of a fetch made for the current read, and a reader that shows
    /// them as current would be overstating what is known.
    ///
    /// # Errors
    ///
    /// Returns an error when the cache lock is poisoned.
    pub fn stale(&self, realm: Realm) -> Result<bool> {
        Ok(self
            .cache
            .lock()
            .map_err(|_| Error::Store("the catalogue cache is poisoned".to_owned()))?
            .get(&realm)
            .is_some_and(|entry| entry.stale))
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
    let client = HttpClient::shared();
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
    fetch_for_account(account, &client).await
}

/// Fetches one account's model catalogue, bounded so a welfare cycle cannot
/// wait on a slow config endpoint.
async fn fetch_for_account(account: &Account, client: &HttpClient) -> Option<Vec<ModelEntry>> {
    let realm = account.realm_enum();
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
    let payload =
        match tokio::time::timeout(Duration::from_secs(5), client.get_json(&url, &headers)).await {
            Ok(Ok(payload)) => payload,
            Ok(Err(err)) => {
                tracing::debug!("catalogue: {url} failed: {err}");
                return None;
            }
            Err(_) => {
                tracing::debug!("catalogue: {url} timed out");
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
    let mut entries: Vec<ModelEntry> = ids
        .into_iter()
        .map(|id| {
            let fields = meta.get(&id).cloned().unwrap_or(Value::Null);
            entry_from(&id, &fields)
        })
        .collect();
    protect_known_rates(&mut entries);
    entries
}

/// Refuses to let a live placeholder rate mark a known-paid model free.
///
/// The upstream has been observed to publish `x0.00` for a model the bundled
/// snapshot knows is billed. Treating that placeholder as free would show a
/// paid model in the free tier and understate what a request costs, so the known
/// paid rate wins and the discrepancy is logged.
fn protect_known_rates(entries: &mut [ModelEntry]) {
    for entry in entries {
        if !entry.credits.as_ref().is_some_and(CreditRate::is_free) {
            continue;
        }
        let Some(row) = BUNDLED_CN.iter().find(|row| row.id == entry.id) else {
            continue;
        };
        let Some(known) = CreditRate::parse(row.credits) else {
            continue;
        };
        if known.is_free() {
            continue;
        }
        tracing::warn!(
            "catalogue prices {} at x0.00 but the bundled snapshot says {}; keeping the known rate",
            entry.id,
            known.raw
        );
        entry.credits = Some(known);
    }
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

/// Reasoning controls merged from a live entry and the bundled row.
struct ReasoningControls {
    /// The selectable efforts, when the catalogue publishes a list.
    efforts: Vec<String>,
    /// A pinned effort when no selectable list is published.
    fixed: Option<String>,
    /// The default effort, when named.
    default: Option<String>,
    /// Whether thinking may be disabled, when named.
    can_disable: Option<bool>,
}

/// Inserts the reasoning-control fields into a model entry.
///
/// The names mirror the reference implementation, so the catalogue, the public
/// API and the console all speak one spelling for the same upstream facts.
fn insert_reasoning_controls(item: &mut Map<String, Value>, entry: &ModelEntry) {
    if !entry.reasoning_efforts.is_empty() {
        item.insert(
            "reasoning_efforts".to_owned(),
            serde_json::json!(&entry.reasoning_efforts),
        );
    }
    if let Some(effort) = &entry.reasoning_fixed_effort {
        item.insert(
            "reasoning_fixed_effort".to_owned(),
            Value::String(effort.clone()),
        );
    }
    if let Some(effort) = &entry.reasoning_default_effort {
        item.insert(
            "reasoning_default_effort".to_owned(),
            Value::String(effort.clone()),
        );
    }
    if let Some(flag) = entry.reasoning_can_disable {
        item.insert("reasoning_can_disable".to_owned(), Value::Bool(flag));
    }
}

/// Reads the reasoning controls from one live entry, falling back to the
/// bundled row and merging a bare live `effort` the way the reference does.
fn reasoning_controls(meta: &Value, known: Option<&SnapshotRow>) -> ReasoningControls {
    // `supportedEfforts` lists selectable levels, while a bare `effort` pins
    // the model to one level unless the bundled row knows the model is
    // selectable (the live endpoint sometimes restates only the default). A
    // model with neither is left unknown rather than guessed.
    let reasoning_meta = meta.get("reasoning").cloned().unwrap_or(Value::Null);
    let live_efforts: Vec<String> = reasoning_meta
        .get("supportedEfforts")
        .and_then(Value::as_array)
        .map_or_default(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|effort| !effort.is_empty())
                .map(str::to_owned)
                .collect()
        });
    let live_fixed = text(&reasoning_meta, "effort");
    let live_default = text(&reasoning_meta, "defaultEffort");
    let live_can_disable = reasoning_meta
        .get("canDisableThinking")
        .and_then(Value::as_bool);
    let known_efforts: Vec<String> = known.map_or_default(|row| {
        row.reasoning_efforts
            .iter()
            .map(|effort| (*effort).to_owned())
            .collect()
    });
    let known_fixed = known
        .map(|row| row.reasoning_fixed_effort)
        .and_then(optional_str);
    let known_default = known
        .map(|row| row.reasoning_default_effort)
        .and_then(optional_str);
    let known_can_disable = known.and_then(|row| row.reasoning_can_disable);
    let (efforts, fixed, default) = if !live_efforts.is_empty() {
        let default = if !live_default.is_empty() {
            Some(live_default)
        } else if !live_fixed.is_empty() {
            Some(live_fixed)
        } else {
            known_default
        };
        (live_efforts, None, default)
    } else if !live_fixed.is_empty() {
        if known_efforts.is_empty() {
            (Vec::new(), Some(live_fixed), known_default)
        } else {
            (known_efforts, None, Some(live_fixed))
        }
    } else {
        (known_efforts, known_fixed, known_default)
    };
    ReasoningControls {
        efforts,
        fixed,
        default,
        can_disable: live_can_disable.or(known_can_disable),
    }
}

/// Builds one entry from an id and its metadata.
fn entry_from(id: &str, meta: &Value) -> ModelEntry {
    let known = BUNDLED_CN.iter().find(|row| row.id == id);
    let name = {
        let live = text(meta, "name");
        if live.is_empty() {
            known.map_or_else(String::new, |row| row.name.to_owned())
        } else {
            live
        }
    };
    let description = text(meta, "descriptionEn");
    let description = if description.is_empty() {
        text(meta, "descriptionZh")
    } else {
        description
    };
    // `disabledMultimodal` explicitly turns image input off; absent means the
    // live flag wins, and a missing live flag falls back to the bundled row.
    let vision = meta
        .get("supportsImages")
        .and_then(Value::as_bool)
        .or_else(|| known.map(|row| row.vision))
        .unwrap_or(false)
        && !meta
            .get("disabledMultimodal")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let tool_calls = meta
        .get("supportsToolCall")
        .and_then(Value::as_bool)
        .or_else(|| known.map(|row| row.tool_calls))
        .unwrap_or(false);
    let reasoning = meta
        .get("supportsReasoning")
        .and_then(Value::as_bool)
        .or_else(|| known.map(|row| row.reasoning))
        .unwrap_or(false);
    let ReasoningControls {
        efforts: reasoning_efforts,
        fixed: reasoning_fixed_effort,
        default: reasoning_default_effort,
        can_disable: reasoning_can_disable,
    } = reasoning_controls(meta, known);
    let context_length = meta
        .get("maxInputTokens")
        .and_then(Value::as_i64)
        .filter(|value| *value > 0)
        .or_else(|| known.map(|row| row.context_length));
    let max_output_tokens = meta
        .get("maxOutputTokens")
        .and_then(Value::as_i64)
        .filter(|value| *value > 0)
        .or_else(|| known.map(|row| row.max_output_tokens));
    let live_rate = text(meta, "credits");
    let credits = if live_rate.is_empty() {
        known.and_then(|row| CreditRate::parse(row.credits))
    } else {
        CreditRate::parse(&live_rate)
    };
    ModelEntry {
        id: id.to_owned(),
        name,
        description,
        vision,
        tool_calls,
        reasoning,
        reasoning_efforts,
        reasoning_fixed_effort,
        reasoning_default_effort,
        reasoning_can_disable,
        context_length,
        max_output_tokens,
        // The rate is a string on the catalogue, not a number: `x0.34 credits`.
        // It is kept verbatim and parsed alongside, so a value the parser cannot
        // read is still shown to the operator in the upstream's own words.
        credits,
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

/// A non-empty static string as an owned option.
fn optional_str(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

/// The live model list, changeable while the gateway runs.
///
/// The settings are resolved once at startup and shared as an `Arc`, so a value
/// an operator changes at runtime has to live somewhere the handler can write
/// and the route can read. This is that somewhere, and it is seeded from the
/// settings so a restart is not needed for a preference to take effect the first
/// time. It is `Clone` so it can sit in the cloned [`crate::api::AppState`].
#[derive(Debug, Clone, Default)]
pub struct ModelList {
    /// The configured entries; empty means "advertise everything".
    entries: std::sync::Arc<Mutex<Vec<String>>>,
}

impl ModelList {
    /// Builds a list from the configured entries.
    #[must_use]
    pub fn new(entries: Vec<String>) -> Self {
        Self {
            entries: std::sync::Arc::new(Mutex::new(entries)),
        }
    }

    /// The entries as they stand.
    #[must_use]
    pub fn current(&self) -> Vec<String> {
        self.lock().clone()
    }

    /// Replaces the entries.
    pub fn replace(&self, entries: Vec<String>) {
        *self.lock() = entries;
    }

    /// Locks the entries, recovering from a poisoned lock.
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Narrows a catalogue to the models the public route advertises.
///
/// An empty list advertises everything, which is the default and what a gateway
/// with no preference wants. An entry is an exact model id or a prefix ending in
/// `*`, so `glm-5*` covers the family without naming every member. Matching is
/// case-sensitive: model ids are the upstream's own, and a client that sends
/// `GLM-5.3` is sending a different string.
///
/// This is a *display* filter. It decides what `/v1/models` lists, never what a
/// request may call: a model that is not advertised still works, so hiding one
/// from a picker cannot break a client that already knows its id.
#[must_use]
pub fn advertised(entries: Vec<ModelEntry>, allow: &[String]) -> Vec<ModelEntry> {
    if allow.is_empty() {
        return entries;
    }
    entries
        .into_iter()
        .filter(|entry| admits(allow, &entry.id))
        .collect()
}

/// The JSON form of the same filter, for a route that already holds entries.
#[must_use]
pub fn advertised_json(
    entries: Vec<serde_json::Value>,
    allow: &[String],
) -> Vec<serde_json::Value> {
    if allow.is_empty() {
        return entries;
    }
    entries
        .into_iter()
        .filter(|entry| {
            entry
                .get("id")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|id| admits(allow, id))
        })
        .collect()
}

/// Whether one entry is covered by the configured list.
fn admits(allow: &[String], id: &str) -> bool {
    allow.iter().any(|entry| {
        entry
            .strip_suffix('*')
            .map_or_else(|| entry == id, |prefix| id.starts_with(prefix))
    })
}

/// The bundled snapshot, used when the upstream cannot be reached.
///
/// This is the China region's catalogue as a live fetch returned it, kept so a
/// cold start still has something to advertise. It is a floor, not a ceiling: a
/// live fetch always wins, and the upstream adds and retires models without
/// notice, so the date it was taken is the date it should be refreshed from.
#[must_use]
pub fn bundled(_realm: Realm) -> Vec<ModelEntry> {
    BUNDLED_CN
        .iter()
        .map(|row| ModelEntry {
            id: row.id.to_owned(),
            name: row.name.to_owned(),
            description: String::new(),
            vision: row.vision,
            tool_calls: row.tool_calls,
            reasoning: row.reasoning,
            reasoning_efforts: row
                .reasoning_efforts
                .iter()
                .map(|effort| (*effort).to_owned())
                .collect(),
            reasoning_fixed_effort: optional_str(row.reasoning_fixed_effort),
            reasoning_default_effort: optional_str(row.reasoning_default_effort),
            reasoning_can_disable: row.reasoning_can_disable,
            context_length: Some(row.context_length),
            max_output_tokens: Some(row.max_output_tokens),
            // The rate travels with the snapshot: a cold start that can name
            // its models but not price them is a poor substitute for one that
            // can do both. A row whose catalogue entry published no rate
            // reports none, which is not the same as free.
            credits: CreditRate::parse(row.credits),
        })
        .collect()
}

/// One row of the bundled snapshot.
///
/// A row carries what a live `/v3/config` fetch published for that model on the
/// day the snapshot was taken, rates and token limits included.
#[derive(Debug, Clone, Copy)]
struct SnapshotRow {
    /// The model id a client sends.
    id: &'static str,
    /// The display name.
    name: &'static str,
    /// The credit multiplier the catalogue published; empty when it published none.
    credits: &'static str,
    /// The context window in tokens.
    context_length: i64,
    /// The maximum output tokens.
    max_output_tokens: i64,
    /// Whether the model produces a reasoning trace.
    reasoning: bool,
    /// Whether the model accepts image input.
    vision: bool,
    /// Whether the model accepts tool definitions.
    tool_calls: bool,
    /// The selectable reasoning efforts published for the model.
    reasoning_efforts: &'static [&'static str],
    /// A pinned reasoning effort when no selectable list was published.
    reasoning_fixed_effort: &'static str,
    /// The default reasoning effort, when published.
    reasoning_default_effort: &'static str,
    /// Whether thinking may be disabled, when published.
    reasoning_can_disable: Option<bool>,
}

/// The date the bundled snapshot was taken from a live fetch.
///
/// It is the one honest label for a cold-start answer: the rows carry that
/// day’s rates, limits and reasoning controls, not today’s.
pub const BUNDLED_SNAPSHOT_DATE: &str = "2027-01-02";

/// The bundled snapshot’s date as epoch milliseconds, for the provenance
/// field a reader shows as an age.
const BUNDLED_TAKEN_AT_MS: i64 = 1_798_848_000_000;

/// The bundled China catalogue, taken from a live fetch on 2027-01-02.
///
/// It lists the 25 models the `cli` agent advertised on that day, with the
/// rates, token limits and reasoning controls that fetch published. The live
/// catalogue always wins; this is only the cold-start fallback, so the date
/// above is the date it should be refreshed from.
const BUNDLED_CN: &[SnapshotRow] = &[
    SnapshotRow {
        id: "fast-model",
        name: "快速",
        credits: "x0.15",
        context_length: 300_000,
        max_output_tokens: 48_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &[],
        reasoning_fixed_effort: "medium",
        reasoning_default_effort: "",
        reasoning_can_disable: None,
    },
    SnapshotRow {
        id: "balanced-model",
        name: "均衡",
        credits: "x0.50",
        context_length: 300_000,
        max_output_tokens: 48_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &[],
        reasoning_fixed_effort: "medium",
        reasoning_default_effort: "",
        reasoning_can_disable: None,
    },
    SnapshotRow {
        id: "deep-model",
        name: "极致",
        credits: "x1.00",
        context_length: 300_000,
        max_output_tokens: 48_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &[],
        reasoning_fixed_effort: "medium",
        reasoning_default_effort: "",
        reasoning_can_disable: None,
    },
    SnapshotRow {
        id: "hy4std",
        name: "Hy4",
        credits: "x0.29",
        context_length: 960_000,
        max_output_tokens: 64_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["high"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(false),
    },
    SnapshotRow {
        id: "hy4.1-flash",
        name: "Hy4.1 flash",
        credits: "x0.00",
        context_length: 960_000,
        max_output_tokens: 64_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["high"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(false),
    },
    SnapshotRow {
        id: "hy4.1-flash-paid",
        name: "Hy4.1 flash",
        credits: "x0.03",
        context_length: 960_000,
        max_output_tokens: 64_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["high"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(false),
    },
    SnapshotRow {
        id: "deepseek-v4.1-flash",
        name: "DeepSeek-V4.1-Flash",
        credits: "x0.11",
        context_length: 1_000_000,
        max_output_tokens: 128_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "high", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(true),
    },
    SnapshotRow {
        id: "deepseek-v4.1-flash-paid",
        name: "Deepseek-V4.1-Flash",
        credits: "x0.11",
        context_length: 1_000_000,
        max_output_tokens: 393_216,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "high", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(true),
    },
    SnapshotRow {
        id: "glm-5.3-flash",
        name: "GLM-5.3-Flash",
        credits: "x0.08",
        context_length: 1_000_000,
        max_output_tokens: 131_072,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "high", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(false),
    },
    SnapshotRow {
        id: "glm-5.3-flash-paid",
        name: "GLM-5.3-Flash",
        credits: "x0.08",
        context_length: 1_000_000,
        max_output_tokens: 131_072,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "high", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(false),
    },
    SnapshotRow {
        id: "kimi-k3.2-flash",
        name: "Kimi-K3.2-Flash",
        credits: "x0.10",
        context_length: 1_000_000,
        max_output_tokens: 128_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "medium", "high", "xhigh", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(false),
    },
    SnapshotRow {
        id: "minimax-m4",
        name: "MiniMax-M4",
        credits: "x0.35",
        context_length: 1_000_000,
        max_output_tokens: 128_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "medium", "high", "xhigh", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(false),
    },
    SnapshotRow {
        id: "qwen4-max",
        name: "Qwen4-Max",
        credits: "x0.53",
        context_length: 1_000_000,
        max_output_tokens: 128_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "high", "xhigh"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(false),
    },
    SnapshotRow {
        id: "glm-5.4",
        name: "GLM-5.4",
        credits: "x0.69",
        context_length: 1_000_000,
        max_output_tokens: 32_768,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "high", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(true),
    },
    SnapshotRow {
        id: "glm-5.3",
        name: "GLM-5.3",
        credits: "x0.69",
        context_length: 1_000_000,
        max_output_tokens: 64_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "high", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(false),
    },
    SnapshotRow {
        id: "glm-5.3-flashx",
        name: "GLM-5.3-FlashX",
        credits: "x0.19",
        context_length: 1_000_000,
        max_output_tokens: 131_072,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "high", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(false),
    },
    SnapshotRow {
        id: "minimax-m4-highspeed",
        name: "MiniMax-M4-Highspeed",
        credits: "x0.70",
        context_length: 1_000_000,
        max_output_tokens: 128_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "medium", "high", "xhigh", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(false),
    },
    SnapshotRow {
        id: "minimax-m3.1-flash",
        name: "MiniMax-M3.1-Flash",
        credits: "x0.08",
        context_length: 1_000_000,
        max_output_tokens: 128_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "medium", "high", "xhigh", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "max",
        reasoning_can_disable: Some(false),
    },
    SnapshotRow {
        id: "kimi-k3.1-pro-highspeed",
        name: "Kimi-K3.1-Pro-Highspeed",
        credits: "x1.56",
        context_length: 1_000_000,
        max_output_tokens: 32_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "high", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(false),
    },
    SnapshotRow {
        id: "kimi-k3.1-pro",
        name: "Kimi-K3.1-Pro",
        credits: "x0.97",
        context_length: 1_000_000,
        max_output_tokens: 32_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "high", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(false),
    },
    SnapshotRow {
        id: "kimi-k3-2",
        name: "Kimi-K3",
        credits: "x1.62",
        context_length: 1_000_000,
        max_output_tokens: 32_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "high", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(true),
    },
    SnapshotRow {
        id: "kimi-k2.8-preview",
        name: "Kimi-K2.8-Preview",
        credits: "x0.77",
        context_length: 1_000_000,
        max_output_tokens: 64_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "high", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(true),
    },
    SnapshotRow {
        id: "deepseek-v4-pro",
        name: "DeepSeek-V4-Pro",
        credits: "x0.51",
        context_length: 1_000_000,
        max_output_tokens: 128_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["high", "xhigh"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(true),
    },
    SnapshotRow {
        id: "step-5",
        name: "Step-5",
        credits: "x0.33",
        context_length: 1_000_000,
        max_output_tokens: 64_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &["low", "medium", "high", "xhigh", "max"],
        reasoning_fixed_effort: "",
        reasoning_default_effort: "high",
        reasoning_can_disable: Some(false),
    },
    SnapshotRow {
        id: "mimo-v2.6-pro",
        name: "Xiaomi MiMo-V2.6-Pro",
        credits: "x0.13",
        context_length: 1_000_000,
        max_output_tokens: 128_000,
        reasoning: true,
        vision: true,
        tool_calls: true,
        reasoning_efforts: &[],
        reasoning_fixed_effort: "high",
        reasoning_default_effort: "",
        reasoning_can_disable: None,
    },
];

/// Current Unix time in seconds.
fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Current Unix time in milliseconds.
fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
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
    fn reasoning_controls_are_read_from_the_catalogue_metadata() {
        let payload = serde_json::json!({
            "data": {
                "agents": {"cli": {"models": ["m"]}},
                "models": [{
                    "id": "m",
                    "supportsReasoning": true,
                    "reasoning": {
                        "supportedEfforts": ["low", "high", "max"],
                        "defaultEffort": "high",
                        "canDisableThinking": true,
                    },
                }],
            }
        });
        let entries = parse_remote_catalog(&payload);
        let entry = &entries[0];
        assert!(entry.reasoning);
        assert_eq!(entry.reasoning_efforts, ["low", "high", "max"]);
        assert!(entry.reasoning_fixed_effort.is_none());
        assert_eq!(entry.reasoning_default_effort.as_deref(), Some("high"));
        assert_eq!(entry.reasoning_can_disable, Some(true));
        let json = entry.to_json(0);
        assert_eq!(
            json["reasoning_efforts"],
            serde_json::json!(["low", "high", "max"])
        );
        assert_eq!(json["reasoning_default_effort"], "high");
        assert_eq!(json["reasoning_can_disable"], true);
        assert!(json.get("reasoning_fixed_effort").is_none(), "{json}");
    }

    #[test]
    fn a_bare_effort_is_a_pinned_level() {
        let entry = entry_from(
            "m",
            &serde_json::json!({
                "supportsReasoning": true,
                "reasoning": {"effort": "medium"},
            }),
        );
        assert_eq!(entry.reasoning_efforts.len(), 0);
        assert_eq!(entry.reasoning_fixed_effort.as_deref(), Some("medium"));
        assert!(entry.reasoning_default_effort.is_none());
        let json = entry.to_json(0);
        assert_eq!(json["reasoning_fixed_effort"], "medium");
        assert!(json.get("reasoning_efforts").is_none(), "{json}");
    }

    #[test]
    fn a_live_bare_effort_keeps_bundled_selectable_levels() {
        // The desktop endpoint sometimes restates only the default effort for
        // a model the bundled snapshot knows is selectable; the live effort is
        // then the default, not a pin.
        let payload = serde_json::json!({
            "data": {
                "agents": {"cli": {"models": ["glm-5.3"]}},
                "models": [{
                    "id": "glm-5.3",
                    "supportsReasoning": true,
                    "reasoning": {"effort": "low"},
                }],
            }
        });
        let entries = parse_remote_catalog(&payload);
        let entry = &entries[0];
        assert_eq!(entry.reasoning_efforts, ["low", "high", "max"]);
        assert!(entry.reasoning_fixed_effort.is_none());
        assert_eq!(entry.reasoning_default_effort.as_deref(), Some("low"));
    }

    #[test]
    fn bundled_rows_carry_reasoning_controls() {
        let entries = bundled(Realm::Cn);
        let deepseek = entries
            .iter()
            .find(|entry| entry.id == "deepseek-v4.1-flash")
            .unwrap_or_else(|| panic!("bundled deepseek row"));
        assert_eq!(deepseek.reasoning_efforts, ["low", "high", "max"]);
        assert_eq!(deepseek.reasoning_default_effort.as_deref(), Some("high"));
        assert_eq!(deepseek.reasoning_can_disable, Some(true));
        let mimo = entries
            .iter()
            .find(|entry| entry.id == "mimo-v2.6-pro")
            .unwrap_or_else(|| panic!("bundled mimo row"));
        assert_eq!(mimo.reasoning_efforts.len(), 0);
        assert_eq!(mimo.reasoning_fixed_effort.as_deref(), Some("high"));
    }

    /// A catalogue with one seeded entry, as a fetch would have left it.
    fn seeded() -> ModelCatalog {
        let catalog = ModelCatalog::default();
        let realm = Realm::Cn;
        let mut cache = catalog
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cache.insert(
            realm,
            CacheEntry {
                at: Instant::now(),
                fetched_at: now_millis(),
                entries: vec![ModelEntry {
                    id: "marker".to_owned(),
                    name: "Marker".to_owned(),
                    description: String::new(),
                    vision: false,
                    tool_calls: false,
                    reasoning: false,
                    reasoning_efforts: Vec::new(),
                    reasoning_fixed_effort: None,
                    reasoning_default_effort: None,
                    reasoning_can_disable: None,
                    context_length: None,
                    max_output_tokens: None,
                    credits: None,
                }],
                source: "seeded",
                stale: false,
            },
        );
        drop(cache);
        catalog
    }

    /// Settings whose accounts directory does not exist, so no upstream call can
    /// be made from a test.
    fn offline() -> Settings {
        Settings {
            accounts_dir: std::path::PathBuf::from("/nonexistent-wb2api-catalog-test"),
            ..Settings::default()
        }
    }

    #[tokio::test]
    async fn a_fresh_entry_is_not_refetched() {
        // The cache only means something if a second read inside the TTL does
        // not spend an upstream call. The seeded entry survives, which it would
        // not if the age were ignored.
        let catalog = seeded();
        let realm = Realm::Cn;
        let entries = catalog.entries(&offline(), realm).await.unwrap_or_default();
        assert_eq!(entries.len(), 1, "the seeded entry was replaced");
        assert_eq!(entries[0].id, "marker");
        let (source, _) = catalog.provenance(realm).unwrap_or(("none", 0));
        assert_eq!(source, "seeded");
    }

    #[tokio::test]
    async fn a_forced_read_replaces_a_fresh_entry() {
        // The upstream is unreachable here, so the bundled snapshot is what
        // answers — which is still proof the cached entry was discarded.
        let catalog = seeded();
        let realm = Realm::Cn;
        let entries = catalog
            .entries_fresh(&offline(), realm)
            .await
            .unwrap_or_default();
        assert!(
            entries.iter().all(|entry| entry.id != "marker"),
            "the forced read kept the cached entry"
        );
        let (source, _) = catalog.provenance(realm).unwrap_or(("none", 0));
        assert_eq!(source, "bundled");
        assert!(
            catalog.stale(realm).unwrap_or(false),
            "a bundled fallback is not a fresh fetch"
        );
    }

    #[tokio::test]
    async fn a_failed_refresh_keeps_the_last_live_list_and_marks_it_stale() {
        let catalog = ModelCatalog::default();
        let realm = Realm::Cn;
        {
            let mut cache = catalog
                .cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            cache.insert(
                realm,
                CacheEntry {
                    at: Instant::now(),
                    fetched_at: 1_700_000_000_000,
                    entries: vec![entry("last-live")],
                    source: "remote",
                    stale: false,
                },
            );
        }
        let entries = catalog
            .entries_fresh(&offline(), realm)
            .await
            .unwrap_or_default();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "last-live", "the last live list is kept");
        let (source, fetched_at) = catalog.provenance(realm).unwrap_or(("none", 0));
        assert_eq!(source, "remote");
        assert_eq!(
            fetched_at, 1_700_000_000_000,
            "the original fetch time stays visible"
        );
        assert!(
            catalog.stale(realm).unwrap_or(false),
            "a retained list is stale"
        );
    }

    fn entry(id: &str) -> ModelEntry {
        ModelEntry {
            id: id.to_owned(),
            name: id.to_owned(),
            description: String::new(),
            vision: false,
            tool_calls: false,
            reasoning: false,
            reasoning_efforts: Vec::new(),
            reasoning_fixed_effort: None,
            reasoning_default_effort: None,
            reasoning_can_disable: None,
            context_length: None,
            max_output_tokens: None,
            credits: None,
        }
    }

    #[test]
    fn an_empty_list_advertises_everything() {
        let entries = vec![entry("hy3"), entry("glm-5.3")];
        assert_eq!(advertised(entries.clone(), &[]).len(), 2);
    }

    #[test]
    fn a_named_model_is_kept_and_the_rest_are_not() {
        let entries = vec![entry("hy3"), entry("glm-5.3"), entry("kimi-k3-1")];
        let kept = advertised(entries, &["glm-5.3".to_owned()]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].id, "glm-5.3");
    }

    #[test]
    fn a_prefix_covers_a_family() {
        let entries = vec![
            entry("glm-5.3"),
            entry("glm-5.3-flash"),
            entry("glm-4.6"),
            entry("hy3"),
        ];
        let kept = advertised(entries, &["glm-5*".to_owned()]);
        assert_eq!(kept.len(), 2);
        assert!(kept.iter().all(|item| item.id.starts_with("glm-5")));
    }

    #[test]
    fn a_star_on_its_own_covers_everything() {
        let entries = vec![entry("hy3"), entry("glm-5.3")];
        assert_eq!(advertised(entries, &["*".to_owned()]).len(), 2);
    }

    #[test]
    fn matching_is_case_sensitive_like_the_upstream_ids() {
        let entries = vec![entry("glm-5.3")];
        assert!(advertised(entries, &["GLM-5.3".to_owned()]).is_empty());
    }

    #[test]
    fn an_unknown_entry_advertises_nothing_rather_than_everything() {
        // The failure mode has to be "nothing shown", never "everything shown":
        // a typo that silently advertised the whole catalogue would be worse
        // than one that shows an empty picker.
        let entries = vec![entry("hy3"), entry("glm-5.3")];
        assert!(advertised(entries, &["glm-5.3x".to_owned()]).is_empty());
    }

    #[test]
    fn the_json_form_filters_the_same_way() {
        let entries = vec![
            serde_json::json!({"id": "hy3"}),
            serde_json::json!({"id": "glm-5.3"}),
        ];
        let kept = advertised_json(entries, &["hy3".to_owned()]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0]["id"], "hy3");
    }

    #[test]
    fn a_live_list_round_trips() {
        let list = ModelList::new(vec!["hy3".to_owned()]);
        assert_eq!(list.current(), vec!["hy3".to_owned()]);
        list.replace(vec!["glm-5.3".to_owned(), "glm-5.3".to_owned()]);
        assert_eq!(list.current().len(), 2, "the list stores what it is given");
        list.replace(Vec::new());
        assert_eq!(list.current().len(), 0);
    }

    #[test]
    fn a_catalogue_rate_is_kept_verbatim_and_parsed() {
        let rate = CreditRate::parse("x0.34 credits").unwrap_or_else(|| panic!("a rate"));
        assert_eq!(rate.raw, "x0.34 credits");
        assert_eq!(rate.multiplier, Some(0.34));
        assert!(!rate.is_free());
    }

    #[test]
    fn the_spellings_the_catalogue_uses_all_read_as_numbers() {
        for (text, expected) in [
            ("x0.11", Some(0.11)),
            ("x0.00", Some(0.0)),
            (" x0.59 credits ", Some(0.59)),
            ("0.34 credits", Some(0.34)),
            ("×1.5", Some(1.5)),
        ] {
            let rate = CreditRate::parse(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(rate.multiplier, expected, "{text}");
        }
    }

    #[test]
    fn an_empty_rate_is_absent_rather_than_zero() {
        assert!(CreditRate::parse("").is_none());
        assert!(CreditRate::parse("   ").is_none());
    }

    #[test]
    fn a_rate_without_a_number_is_published_as_it_stands() {
        let rate = CreditRate::parse("按量付费").unwrap_or_else(|| panic!("kept"));
        assert_eq!(rate.raw, "按量付费");
        assert_eq!(rate.multiplier, None);
        // Unreadable is not free: only an explicit zero is.
        assert!(!rate.is_free());
    }

    #[test]
    fn a_zero_rate_is_the_only_free_one() {
        let free = CreditRate::parse("x0.00").unwrap_or_else(|| panic!("a rate"));
        assert!(free.is_free());
        let dear = CreditRate::parse("x0.01").unwrap_or_else(|| panic!("a rate"));
        assert!(!dear.is_free());
    }

    #[test]
    fn the_first_explicitly_free_entry_wins() {
        let mut paid = entry("paid");
        paid.credits = CreditRate::parse("x0.11");
        let mut free = entry("free");
        free.credits = CreditRate::parse("x0.00");
        let mut free2 = entry("free2");
        free2.credits = CreditRate::parse("x0.00");
        let entries = [paid, free, free2];
        let chosen = first_free(&entries).map_or("", |entry| entry.id.as_str());
        assert_eq!(chosen, "free");
    }

    #[test]
    fn unknown_or_paid_rates_are_not_selected_as_free() {
        let mut unknown = entry("unknown");
        unknown.credits = None;
        let mut unreadable = entry("unreadable");
        unreadable.credits = CreditRate::parse("按量付费");
        let mut paid = entry("paid");
        paid.credits = CreditRate::parse("x0.01");
        assert!(first_free(&[unknown, unreadable, paid]).is_none());
    }

    #[test]
    fn the_bundled_snapshot_has_a_free_fallback() {
        assert!(first_free(&bundled(Realm::Cn)).is_some());
    }

    #[test]
    fn a_remote_entry_keeps_its_rate() {
        let entry = entry_from("m", &serde_json::json!({"credits": "x0.34 credits"}));
        let rate = entry.credits.unwrap_or_else(|| panic!("a rate"));
        assert_eq!(rate.raw, "x0.34 credits");
        assert_eq!(rate.multiplier, Some(0.34));
    }

    #[test]
    fn the_bundled_snapshot_publishes_its_rates() {
        // The snapshot carries the rates the live fetch returned, so a cold
        // start can price as well as name. It is the current catalogue's list,
        // not the older rows the upstream has since retired.
        let entries = bundled(Realm::Cn);
        assert_eq!(entries.len(), 25, "the snapshot is the current live list");
        assert_eq!(BUNDLED_SNAPSHOT_DATE, "2027-01-02");
        let priced = entries
            .iter()
            .filter(|entry| entry.credits.is_some())
            .count();
        assert_eq!(priced, 25, "every bundled model is priced");
        assert!(
            entries.iter().all(|entry| entry.id != "auto"),
            "retired ids are not kept"
        );
        let free = entries
            .iter()
            .find(|entry| entry.id == "hy4.1-flash")
            .unwrap_or_else(|| panic!("hy4.1-flash"));
        assert!(
            free.credits.as_ref().is_some_and(CreditRate::is_free),
            "hy4.1-flash is the free tier"
        );
    }

    #[test]
    fn the_bundled_snapshot_carries_its_token_limits() {
        // A cold start that names its models but not their windows is a poor
        // substitute for one that does both.
        for entry in bundled(Realm::Cn) {
            assert!(
                entry.context_length.is_some_and(|len| len > 0),
                "{} has no context window",
                entry.id
            );
            assert!(
                entry.max_output_tokens.is_some_and(|len| len > 0),
                "{} has no output limit",
                entry.id
            );
        }
    }

    #[test]
    fn the_answer_publishes_the_rate_under_both_spellings() {
        let mut entry = entry_from("m", &serde_json::json!({"credits": "x0.34 credits"}));
        entry.id = "m".to_owned();
        let json = entry.to_json(0);
        assert_eq!(json["credits"], "x0.34 credits");
        assert_eq!(json["creditMultiplier"], 0.34);
        assert_eq!(json["isFree"], false);
    }

    #[test]
    fn an_entry_without_a_rate_says_nothing_about_its_price() {
        let json = entry_from("m", &serde_json::json!({})).to_json(0);
        assert!(json.get("credits").is_none(), "{json}");
        assert!(json.get("creditMultiplier").is_none(), "{json}");
        assert!(json.get("isFree").is_none(), "{json}");
    }

    #[test]
    fn an_entry_carries_every_capability_spelling() {
        let entry = ModelEntry {
            id: "m".to_owned(),
            name: "M".to_owned(),
            description: "desc".to_owned(),
            vision: true,
            tool_calls: true,
            reasoning: true,
            reasoning_efforts: vec!["low".to_owned(), "high".to_owned()],
            reasoning_fixed_effort: None,
            reasoning_default_effort: Some("high".to_owned()),
            reasoning_can_disable: Some(true),
            context_length: Some(128_000),
            max_output_tokens: Some(4096),
            credits: None,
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
        assert_eq!(
            json["input_modalities"],
            serde_json::json!(["text", "image"])
        );
        assert_eq!(
            json["reasoning_efforts"],
            serde_json::json!(["low", "high"])
        );
        assert_eq!(json["reasoning_default_effort"], "high");
        assert_eq!(json["reasoning_can_disable"], true);
    }

    #[test]
    fn the_bundled_snapshot_covers_the_china_region() {
        let entries = bundled(Realm::Cn);
        assert!(!entries.is_empty());
        assert!(
            entries
                .iter()
                .any(|entry| entry.id == "deepseek-v4.1-flash"),
            "the ids are the ones the live catalogue returns"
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

    #[test]
    fn a_live_zero_rate_does_not_downgrade_a_known_paid_model() {
        let payload = serde_json::json!({
            "data": {
                "agents": {"cli": {"models": ["kimi-k3-2"]}},
                "models": [{
                    "id": "kimi-k3-2",
                    "name": "Kimi-K3",
                    "credits": "x0.00",
                    "supportsReasoning": true,
                }],
            }
        });
        let entries = parse_remote_catalog(&payload);
        assert_eq!(entries.len(), 1);
        let rate = entries[0].credits.as_ref();
        assert!(
            rate.is_some_and(|rate| !rate.is_free()),
            "{:?}",
            entries[0].credits
        );
        assert_eq!(rate.map(|rate| rate.raw.as_str()), Some("x1.62"));
    }

    #[test]
    fn missing_live_metadata_falls_back_to_the_bundled_row() {
        let payload = serde_json::json!({
            "data": {
                "agents": {"cli": {"models": ["glm-5.3"]}},
                "models": [{"id": "glm-5.3"}],
            }
        });
        let entries = parse_remote_catalog(&payload);
        let entry = &entries[0];
        assert!(entry.vision, "the bundled row knows vision");
        assert!(entry.tool_calls);
        assert!(entry.reasoning);
        assert_eq!(entry.reasoning_efforts, ["low", "high", "max"]);
        assert_eq!(entry.reasoning_default_effort.as_deref(), Some("high"));
        assert_eq!(entry.reasoning_can_disable, Some(false));
        assert_eq!(entry.context_length, Some(1_000_000));
        assert!(entry.credits.as_ref().is_some_and(|rate| !rate.is_free()));
    }
}
