//! The gateway's own counters, for a panel that has to answer "is it working?".
//!
//! Nothing here is persisted and nothing here leaves the process: these are
//! since-start counters, which is what an operator looking at a dashboard wants
//! and what a log reader can reconstruct anyway. The point of keeping them in
//! memory is that a request's cost is known at exactly one moment — when the
//! upstream reports its usage on the trailing frame — and a counter is the
//! cheapest place to put it.
//!
//! Every table is bounded. A client chooses the model id it sends, so an
//! unbounded per-model map would be a memory leak with a friendly name: past
//! [`MAX_KEYS`] distinct keys a table stops admitting new ones and the request is
//! still counted in the totals. The gateway is a personal-use tool; the counters
//! exist to be read, not to be a database.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How many distinct keys one table holds.
const MAX_KEYS: usize = 256;

/// One route family's counters.
#[derive(Debug, Default, Clone)]
pub struct RouteTally {
    /// Requests that reached this family.
    pub requests: u64,
    /// Requests that answered `5xx`.
    pub failures: u64,
    /// The time spent inside the handler, in milliseconds.
    pub ms_total: u128,
}

/// One model's counters.
#[derive(Debug, Default, Clone)]
pub struct ModelTally {
    /// Requests that named this model **and** reported a usage figure. A turn
    /// that produced nothing reports `0/0` and is not counted here, so this is
    /// "turns that cost something", not "turns that were asked for".
    pub requests: u64,
    /// Input tokens the upstream reported.
    pub prompt_tokens: u64,
    /// Output tokens the upstream reported.
    pub completion_tokens: u64,
    /// Credits the upstream reported for turns of this model, if any.
    pub credits_used: Option<f64>,
}

/// One account's counters.
#[derive(Debug, Default, Clone)]
pub struct AccountTally {
    /// Requests this account served.
    pub requests: u64,
    /// Requests that answered `5xx`.
    pub failures: u64,
    /// Input tokens the upstream reported.
    pub prompt_tokens: u64,
    /// Output tokens the upstream reported.
    pub completion_tokens: u64,
    /// Credits the upstream reported for turns served by this account, if any.
    pub credits_used: Option<f64>,
}

/// Which family of the surface a request belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// `POST /v1/chat/completions`.
    Chat,
    /// `POST /v1/messages`.
    Messages,
    /// `POST /v1/responses`.
    Responses,
    /// `GET /v1/models`.
    Models,
    /// Anything under `/admin/`.
    Admin,
    /// `GET /health`.
    Health,
    /// Everything else, including a path that does not exist.
    Other,
}

impl Route {
    /// The name the snapshot uses.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Route::Chat => "chat",
            Route::Messages => "messages",
            Route::Responses => "responses",
            Route::Models => "models",
            Route::Admin => "admin",
            Route::Health => "health",
            Route::Other => "other",
        }
    }

    /// Classifies a request path.
    ///
    /// The method is not consulted: every route of a family counts the same way,
    /// and a `GET` on a `POST` path is a client error the status already reports.
    #[must_use]
    pub fn classify(path: &str) -> Self {
        let path = path.split('?').next().unwrap_or(path);
        match path {
            "/v1/chat/completions" | "/chat/completions" => Route::Chat,
            "/v1/messages"
            | "/messages"
            | "/v1/messages/count_tokens"
            | "/messages/count_tokens" => Route::Messages,
            "/v1/responses" | "/responses" | "/v1/responses/compact" | "/responses/compact" => {
                Route::Responses
            }
            "/v1/models" | "/models" => Route::Models,
            "/health" => Route::Health,
            other if other.starts_with("/admin") => Route::Admin,
            _ => Route::Other,
        }
    }
}

/// The counters, behind one lock.
#[derive(Debug)]
pub struct Stats {
    /// When the process started counting.
    started: Option<Instant>,
    /// The guarded counters.
    inner: Mutex<Snapshot>,
}

/// The guarded half of [`Stats`].
#[derive(Debug, Default)]
struct Snapshot {
    /// Requests in flight right now.
    in_flight: u64,
    /// Every request, whatever its family.
    requests: u64,
    /// Requests that answered `5xx`.
    failures: u64,
    /// One entry per family.
    routes: HashMap<&'static str, RouteTally>,
    /// One entry per model a client named.
    models: HashMap<String, ModelTally>,
    /// One entry per account that served a request.
    accounts: HashMap<String, AccountTally>,
}

impl Stats {
    /// Builds an empty set of counters, stamped with this moment.
    #[must_use]
    pub fn new() -> Self {
        Self {
            started: Some(Instant::now()),
            inner: Mutex::new(Snapshot::default()),
        }
    }

    /// Counts one finished request.
    pub fn record(&self, route: Route, status: u16, elapsed: Duration) {
        let mut inner = self.lock();
        inner.requests += 1;
        let failed = status >= 500;
        if failed {
            inner.failures += 1;
        }
        let tally = inner.routes.entry(route.name()).or_default();
        tally.requests += 1;
        tally.ms_total += elapsed.as_millis();
        if failed {
            tally.failures += 1;
        }
    }

    /// Marks a request as in flight, and unmarks it when the guard drops.
    pub fn enter(&self) -> InFlight<'_> {
        self.lock().in_flight += 1;
        InFlight { stats: self }
    }

    /// Records the tokens one request cost, against its model and its account.
    ///
    /// The model row is the only one that knows the model, so its `requests`
    /// counts the turns that reported usage; the account row's `requests` is
    /// owned by [`Stats::note_account`], which sees the turns that reported
    /// nothing at all. Adding to both here would count every successful request
    /// twice.
    ///
    /// A zero-token request is not recorded: the upstream reports `0/0` for a
    /// turn that produced nothing, and a row of zeros reads as a failure rather
    /// than as an empty answer. Credit sums live beside the token sums and are
    /// written only by [`Stats::note_credit`].
    pub fn note_usage(&self, model: &str, uid: &str, prompt: u64, completion: u64) {
        if prompt == 0 && completion == 0 {
            return;
        }
        let mut inner = self.lock();
        if inner.models.len() < MAX_KEYS || inner.models.contains_key(model) {
            let tally = inner.models.entry(model.to_owned()).or_default();
            tally.requests += 1;
            tally.prompt_tokens += prompt;
            tally.completion_tokens += completion;
        }
        if inner.accounts.len() < MAX_KEYS || inner.accounts.contains_key(uid) {
            let tally = inner.accounts.entry(uid.to_owned()).or_default();
            tally.prompt_tokens += prompt;
            tally.completion_tokens += completion;
        }
    }

    /// Records the credits one upstream usage report said the turn cost.
    ///
    /// Only an explicit `usage.credit` reaches this method: a missing field is
    /// not treated as a zero-cost turn. The value may be zero when the upstream
    /// reported a free turn. No request count changes here; that belongs to
    /// [`Stats::note_account`] and [`Stats::note_usage`].
    pub fn note_credit(&self, model: &str, uid: &str, credit: f64) {
        if !credit.is_finite() || credit < 0.0 {
            return;
        }
        let mut inner = self.lock();
        if inner.models.len() < MAX_KEYS || inner.models.contains_key(model) {
            let tally = inner.models.entry(model.to_owned()).or_default();
            tally.credits_used = Some(tally.credits_used.unwrap_or(0.0) + credit);
        }
        if !uid.is_empty() && (inner.accounts.len() < MAX_KEYS || inner.accounts.contains_key(uid))
        {
            let tally = inner.accounts.entry(uid.to_owned()).or_default();
            tally.credits_used = Some(tally.credits_used.unwrap_or(0.0) + credit);
        }
    }

    /// Records that one account served a request, with or without a usage report.
    ///
    /// A failed turn reports no tokens, but the account still spent a slot on it
    /// — which is the number an operator compares against the pool's capacity.
    pub fn note_account(&self, uid: &str, failed: bool) {
        if uid.is_empty() {
            return;
        }
        let mut inner = self.lock();
        if inner.accounts.len() < MAX_KEYS || inner.accounts.contains_key(uid) {
            let tally = inner.accounts.entry(uid.to_owned()).or_default();
            tally.requests += 1;
            if failed {
                tally.failures += 1;
            }
        }
    }

    /// Records one failed answer for an account that already has a row.
    ///
    /// The account's request count was taken when the request was accepted;
    /// this adds only the failure so a later stream error cannot double-count
    /// the request.
    pub fn note_account_failure(&self, uid: &str) {
        if uid.is_empty() {
            return;
        }
        let mut inner = self.lock();
        if let Some(tally) = inner.accounts.get_mut(uid) {
            tally.failures += 1;
        }
    }

    /// The counters as JSON.
    #[must_use]
    pub fn snapshot(&self) -> serde_json::Value {
        let inner = self.lock();
        let uptime = self.started.map_or(0, |at| at.elapsed().as_secs());
        let routes: serde_json::Map<String, serde_json::Value> = inner
            .routes
            .iter()
            .map(|(name, tally)| {
                // Whole milliseconds: the average of a handful of requests is
                // not worth a decimal point, and integer arithmetic keeps the
                // counter free of the float casts the rest of the crate avoids.
                let avg =
                    u64::try_from(tally.ms_total / u128::from(tally.requests)).unwrap_or(u64::MAX);
                (
                    (*name).to_owned(),
                    serde_json::json!({
                        "requests": tally.requests,
                        "failures": tally.failures,
                        "avgMs": avg,
                    }),
                )
            })
            .collect();
        let models: serde_json::Map<String, serde_json::Value> = inner
            .models
            .iter()
            .map(|(name, tally)| {
                (
                    name.clone(),
                    serde_json::json!({
                        "requests": tally.requests,
                        "promptTokens": tally.prompt_tokens,
                        "completionTokens": tally.completion_tokens,
                        "creditsUsed": tally.credits_used,
                    }),
                )
            })
            .collect();
        let accounts: serde_json::Map<String, serde_json::Value> = inner
            .accounts
            .iter()
            .map(|(uid, tally)| {
                (
                    uid.clone(),
                    serde_json::json!({
                        "requests": tally.requests,
                        "failures": tally.failures,
                        "promptTokens": tally.prompt_tokens,
                        "completionTokens": tally.completion_tokens,
                        "creditsUsed": tally.credits_used,
                    }),
                )
            })
            .collect();
        serde_json::json!({
            "uptimeSecs": uptime,
            "requests": inner.requests,
            "failures": inner.failures,
            "inFlight": inner.in_flight,
            "routes": serde_json::Value::Object(routes),
            "models": serde_json::Value::Object(models),
            "accounts": serde_json::Value::Object(accounts),
        })
    }

    /// Locks the counters, recovering from a poisoned lock.
    ///
    /// A panic while a counter is being updated must not take the panel down
    /// with it: the numbers are already wrong by then, and the next update
    /// simply continues from whatever was written.
    fn lock(&self) -> std::sync::MutexGuard<'_, Snapshot> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Default for Stats {
    fn default() -> Self {
        Self::new()
    }
}

/// The in-flight marker, dropped when the request is answered.
#[derive(Debug)]
pub struct InFlight<'a> {
    /// The counters it was taken from.
    stats: &'a Stats,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        let mut inner = self.stats.lock();
        inner.in_flight = inner.in_flight.saturating_sub(1);
    }
}

/// Reads a token count out of one usage object, whichever spelling it uses.
///
/// The `OpenAI` family says `prompt_tokens` / `completion_tokens`, the Anthropic
/// family says `input_tokens` / `output_tokens`, and the Responses family uses
/// both across its versions. A counter that only knew one spelling would silently
/// drop most of the traffic.
#[must_use]
pub fn token_counts(usage: &serde_json::Value) -> Option<(u64, u64)> {
    let number = |key: &str| usage.get(key).and_then(serde_json::Value::as_u64);
    let prompt = number("prompt_tokens")
        .or_else(|| number("input_tokens"))
        .or_else(|| number("input_tokens_total"))?;
    let completion = number("completion_tokens")
        .or_else(|| number("output_tokens"))
        .or_else(|| number("output_tokens_total"))?;
    Some((prompt, completion))
}

/// Finds a usage object anywhere in one frame or answer.
///
/// The usage rides in different places per family: a trailing choices-less chat
/// frame, an Anthropic `message_delta`, a Responses `response.completed`. Rather
/// than teach every pump where to look, the frame is searched for a `usage`
/// object with a recognisable token count — one cheap `contains` first, so a
/// stream of content deltas costs nothing.
#[must_use]
pub fn usage_in(payload: &serde_json::Value) -> Option<(u64, u64)> {
    let direct = payload.get("usage");
    if let Some(usage) = direct
        && let Some(counts) = token_counts(usage)
    {
        return Some(counts);
    }
    // The Responses family nests it under `response`.
    let response = payload.get("response")?;
    token_counts(response.get("usage")?)
}

/// Reads the credits one usage object says a turn cost, when it reports them.
#[must_use]
pub fn credit_amount(usage: &serde_json::Value) -> Option<f64> {
    let value = usage.get("credit")?;
    let parsed = value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse::<f64>().ok())?;
    (parsed.is_finite() && parsed >= 0.0).then_some(parsed)
}

/// Finds the credit amount in a folded answer or response frame.
///
/// The direct usage object is tried first, then the Responses nesting under
/// `response.usage`, mirroring [`usage_in`].
#[must_use]
pub fn credit_in(payload: &serde_json::Value) -> Option<f64> {
    if let Some(credit) = payload.get("usage").and_then(credit_amount) {
        return Some(credit);
    }
    payload
        .get("response")
        .and_then(|response| response.get("usage"))
        .and_then(credit_amount)
}

/// Records token and credit usage from one folded upstream answer.
///
/// Streaming pumps call [`CreditTracker`] instead for the credit half, because
/// the Anthropic and Responses frame conversions reshape usage and do not carry
/// every upstream field through to the client frame.
pub fn note_response_usage(stats: &Stats, model: &str, uid: &str, payload: &serde_json::Value) {
    if let Some((prompt, completion)) = usage_in(payload) {
        stats.note_usage(model, uid, prompt, completion);
    }
    if let Some(credit) = credit_in(payload) {
        stats.note_credit(model, uid, credit);
    }
}

/// Tracks the final upstream-reported credit amount during one stream.
///
/// Some streams repeat cumulative usage objects. Keeping the object with the
/// largest `total_tokens` means a repeated prefix cannot be charged twice.
#[derive(Debug, Default)]
pub struct CreditTracker {
    total_tokens: u64,
    credit: Option<f64>,
}

impl CreditTracker {
    /// Considers one raw upstream usage object.
    pub fn observe(&mut self, usage: &serde_json::Value) {
        let Some(credit) = credit_amount(usage) else {
            return;
        };
        let total = u64::try_from(crate::upstream::sse::usage_total(usage)).unwrap_or(0);
        if self.credit.is_none() || total >= self.total_tokens {
            self.total_tokens = total;
            self.credit = Some(credit);
        }
    }

    /// The final reported credit amount, if the stream supplied one.
    #[must_use]
    pub fn credit(&self) -> Option<f64> {
        self.credit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats() -> Stats {
        Stats::new()
    }

    #[test]
    fn a_request_is_counted_by_family_and_status() {
        let stats = stats();
        stats.record(Route::Chat, 200, Duration::from_millis(40));
        stats.record(Route::Chat, 503, Duration::from_millis(20));
        let snapshot = stats.snapshot();
        assert_eq!(snapshot["requests"], 2);
        assert_eq!(snapshot["failures"], 1);
        assert_eq!(snapshot["routes"]["chat"]["requests"], 2);
        assert_eq!(snapshot["routes"]["chat"]["failures"], 1);
        assert_eq!(snapshot["routes"]["chat"]["avgMs"], 30);
    }

    #[test]
    fn the_in_flight_gauge_follows_the_guard() {
        let stats = stats();
        assert_eq!(stats.snapshot()["inFlight"], 0);
        let guard = stats.enter();
        assert_eq!(stats.snapshot()["inFlight"], 1);
        drop(guard);
        assert_eq!(stats.snapshot()["inFlight"], 0);
    }

    #[test]
    fn the_uptime_is_an_elapsed_time_not_a_timestamp() {
        // A wall-clock reading in epoch seconds is in the billions; an elapsed
        // one on a counter that has just been built is not.
        let stats = stats();
        let uptime = stats.snapshot()["uptimeSecs"].as_u64().unwrap_or(u64::MAX);
        assert!(uptime < 60, "{uptime} looks like a timestamp");
    }

    #[test]
    fn tokens_are_counted_against_the_model_and_the_account() {
        let stats = stats();
        stats.note_usage("glm-5.3", "demo-1", 9, 3);
        stats.note_usage("glm-5.3", "demo-1", 10, 4);
        let snapshot = stats.snapshot();
        assert_eq!(snapshot["models"]["glm-5.3"]["requests"], 2);
        assert_eq!(snapshot["models"]["glm-5.3"]["promptTokens"], 19);
        assert_eq!(snapshot["models"]["glm-5.3"]["completionTokens"], 7);
        // The account's own request count belongs to `note_account`: counting it
        // here as well would report every successful turn twice.
        assert_eq!(snapshot["accounts"]["demo-1"]["promptTokens"], 19);
        assert_eq!(snapshot["accounts"]["demo-1"]["requests"], 0);
    }

    #[test]
    fn an_empty_usage_report_is_not_a_row_of_zeros() {
        let stats = stats();
        stats.note_usage("glm-5.3", "demo-1", 0, 0);
        let snapshot = stats.snapshot();
        assert!(
            snapshot["models"]
                .as_object()
                .is_none_or(serde_json::Map::is_empty),
            "{snapshot}"
        );
    }

    #[test]
    fn an_account_is_counted_even_when_the_turn_reports_nothing() {
        let stats = stats();
        stats.note_account("demo-1", false);
        stats.note_account("demo-1", true);
        let snapshot = stats.snapshot();
        assert_eq!(snapshot["accounts"]["demo-1"]["requests"], 2);
        assert_eq!(snapshot["accounts"]["demo-1"]["failures"], 1);
        assert_eq!(snapshot["accounts"]["demo-1"]["promptTokens"], 0);
    }

    #[test]
    fn an_account_failure_is_added_without_double_counting_the_request() {
        let stats = stats();
        stats.note_account("demo-1", false);
        stats.note_account_failure("demo-1");
        let snapshot = stats.snapshot();
        assert_eq!(snapshot["accounts"]["demo-1"]["requests"], 1);
        assert_eq!(snapshot["accounts"]["demo-1"]["failures"], 1);
        stats.note_account_failure("missing");
        assert!(stats.snapshot()["accounts"].get("missing").is_none());
    }

    #[test]
    fn a_table_stops_admitting_new_keys_past_the_bound() {
        let stats = stats();
        for index in 0..(MAX_KEYS + 5) {
            stats.note_usage(&format!("model-{index}"), "demo-1", 1, 1);
        }
        let snapshot = stats.snapshot();
        let models = snapshot["models"]
            .as_object()
            .map_or(0, serde_json::Map::len);
        assert_eq!(models, MAX_KEYS);
        // The first key is still there: the bound evicts nothing, it only refuses.
        assert_eq!(snapshot["models"]["model-0"]["requests"], 1);
    }

    #[test]
    fn reported_credits_are_counted_against_model_and_account() {
        let stats = stats();
        stats.note_account("demo-1", false);
        stats.note_credit("glm-5.3", "demo-1", 1.25);
        stats.note_credit("glm-5.3", "demo-1", 0.75);
        let snapshot = stats.snapshot();
        assert_eq!(snapshot["models"]["glm-5.3"]["creditsUsed"], 2.0);
        assert_eq!(snapshot["accounts"]["demo-1"]["creditsUsed"], 2.0);
        // Credits do not invent request counts of their own.
        assert_eq!(snapshot["models"]["glm-5.3"]["requests"], 0);
        assert_eq!(snapshot["accounts"]["demo-1"]["requests"], 1);
    }

    #[test]
    fn a_missing_credit_report_stays_null_rather_than_zero() {
        let stats = stats();
        stats.note_account("demo-1", false);
        stats.note_usage("glm-5.3", "demo-1", 9, 3);
        let snapshot = stats.snapshot();
        assert!(snapshot["models"]["glm-5.3"]["creditsUsed"].is_null());
        assert!(snapshot["accounts"]["demo-1"]["creditsUsed"].is_null());
    }

    #[test]
    fn zero_reported_credits_are_distinct_from_no_report() {
        let stats = stats();
        stats.note_credit("free", "demo-1", 0.0);
        let snapshot = stats.snapshot();
        assert_eq!(snapshot["models"]["free"]["creditsUsed"], 0.0);
        assert_eq!(snapshot["accounts"]["demo-1"]["creditsUsed"], 0.0);
    }

    #[test]
    fn the_upstream_credit_is_read_from_numbers_and_strings() {
        assert_eq!(
            credit_in(&serde_json::json!({"usage": {"credit": 1.25}})),
            Some(1.25)
        );
        assert_eq!(
            credit_in(&serde_json::json!({"usage": {"credit": "0.5"}})),
            Some(0.5)
        );
        assert_eq!(
            credit_in(&serde_json::json!({"usage": {"credit": 0}})),
            Some(0.0)
        );
        assert_eq!(
            credit_in(&serde_json::json!({"response": {"usage": {"credit": 2}}})),
            Some(2.0)
        );
        assert_eq!(
            credit_in(&serde_json::json!({"usage": {"credit": -1}})),
            None
        );
        assert_eq!(credit_in(&serde_json::json!({"usage": {}})), None);
    }

    #[test]
    fn a_repeated_usage_frame_is_charged_once_from_the_largest_total() {
        let mut tracker = CreditTracker::default();
        tracker.observe(&serde_json::json!({"total_tokens": 10, "credit": 0.25}));
        tracker.observe(&serde_json::json!({"total_tokens": 20, "credit": 0.5}));
        assert_eq!(tracker.credit(), Some(0.5));
        tracker.observe(&serde_json::json!({"total_tokens": 15, "credit": 0.4}));
        assert_eq!(tracker.credit(), Some(0.5));
    }

    #[test]
    fn a_folded_answer_records_tokens_and_credits_together() {
        let stats = stats();
        note_response_usage(
            &stats,
            "logical-model",
            "demo-1",
            &serde_json::json!({
                "usage": {
                    "prompt_tokens": 9,
                    "completion_tokens": 3,
                    "credit": 0.42,
                }
            }),
        );
        let snapshot = stats.snapshot();
        assert_eq!(snapshot["models"]["logical-model"]["promptTokens"], 9);
        assert_eq!(snapshot["models"]["logical-model"]["creditsUsed"], 0.42);
        assert_eq!(snapshot["accounts"]["demo-1"]["creditsUsed"], 0.42);
    }

    #[test]
    fn the_openai_spelling_of_a_usage_object_is_read() {
        let usage = serde_json::json!({"prompt_tokens": 9, "completion_tokens": 3});
        assert_eq!(token_counts(&usage), Some((9, 3)));
    }

    #[test]
    fn the_anthropic_spelling_of_a_usage_object_is_read() {
        let usage = serde_json::json!({"input_tokens": 11, "output_tokens": 5});
        assert_eq!(token_counts(&usage), Some((11, 5)));
    }

    #[test]
    fn a_usage_object_without_a_completion_count_is_not_usage() {
        let usage = serde_json::json!({"prompt_tokens": 9});
        assert_eq!(token_counts(&usage), None);
    }

    #[test]
    fn a_frame_with_no_usage_is_not_usage() {
        let frame = serde_json::json!({"choices": [{"delta": {"content": "hi"}}]});
        assert_eq!(usage_in(&frame), None);
    }

    #[test]
    fn the_responses_nesting_is_followed() {
        let frame = serde_json::json!({
            "type": "response.completed",
            "response": {"usage": {"input_tokens": 12, "output_tokens": 6}},
        });
        assert_eq!(usage_in(&frame), Some((12, 6)));
    }

    #[test]
    fn a_path_is_classified_by_its_family() {
        assert_eq!(Route::classify("/v1/chat/completions"), Route::Chat);
        assert_eq!(Route::classify("/chat/completions"), Route::Chat);
        assert_eq!(
            Route::classify("/v1/messages/count_tokens"),
            Route::Messages
        );
        assert_eq!(Route::classify("/v1/responses/compact"), Route::Responses);
        assert_eq!(Route::classify("/models"), Route::Models);
        assert_eq!(Route::classify("/admin/credits"), Route::Admin);
        assert_eq!(Route::classify("/health"), Route::Health);
        assert_eq!(Route::classify("/v1/embeddings"), Route::Other);
        // The query string is not part of the path.
        assert_eq!(Route::classify("/v1/models?refresh=1"), Route::Models);
    }

    #[test]
    fn a_family_name_is_stable() {
        assert_eq!(Route::Chat.name(), "chat");
        assert_eq!(Route::Admin.name(), "admin");
    }
}
