//! The catalogue as an operator sees it: the model list, where it came from, and
//! what each model costs.
//!
//! `GET /v1/models` answers from a five-minute cache, which is the right trade
//! for a client that asks once at startup. An operator looking at the rate
//! column is asking a different question — "did it just change" — so this route
//! fetches again and reports where the answer came from and when.
//!
//! The rates themselves are the upstream's own figure and nothing else. A model
//! the catalogue says nothing about is reported as unknown, not as free: an
//! unknown rate is not a zero one, and calling it free would understate what a
//! request on that model costs.

use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};

use super::AppState;
use super::admin;
use crate::realm::Realm;

/// `GET /admin/models`: the catalogue, freshly fetched, with its provenance.
pub async fn models(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !admin::authorized(&headers, &state) {
        return admin::deny();
    }
    let realm = Realm::default();
    // The shared catalogue, asked to ignore the age of what it holds: the
    // public route reads the cached answer, and this one wants the current one.
    let entries = match state.catalog.entries_fresh(&state.settings, realm).await {
        Ok(entries) => entries,
        Err(err) => return admin::server_error(err.to_string()),
    };
    let (source, fetched_at) = state.catalog.provenance(realm).unwrap_or(("none", 0));
    let is_stale = state.catalog.stale(realm).unwrap_or(false);
    let data: Vec<serde_json::Value> = entries
        .iter()
        .map(|entry| entry.to_json(fetched_at / 1000))
        .collect();
    let priced = data
        .iter()
        .filter(|entry| entry.get("creditMultiplier").is_some())
        .count();
    let free = data
        .iter()
        .filter(|entry| entry.get("isFree") == Some(&serde_json::Value::Bool(true)))
        .count();
    Json(serde_json::json!({
        "realm": realm.as_str(),
        "source": source,
        "stale": is_stale,
        "fetchedAt": fetched_at,
        "snapshotDate": crate::catalog::BUNDLED_SNAPSHOT_DATE,
        "models": data,
        "counts": {
            "models": data.len(),
            "priced": priced,
            "free": free,
        },
    }))
    .into_response()
}

#[cfg(test)]
mod tests {

    /// A catalogue entry with a rate, as the answer shapes it.
    fn entry_with(credits: Option<crate::catalog::CreditRate>) -> serde_json::Value {
        crate::catalog::ModelEntry {
            id: "m".to_owned(),
            name: "M".to_owned(),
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
            credits,
        }
        .to_json(0)
    }

    #[test]
    fn a_priced_model_carries_the_upstreams_own_string() {
        let Some(rate) = crate::catalog::CreditRate::parse("x0.34 credits") else {
            panic!("a published rate must parse");
        };
        let json = entry_with(Some(rate));
        assert_eq!(json["credits"], "x0.34 credits");
        assert_eq!(json["creditMultiplier"], 0.34);
        assert_eq!(json["isFree"], false);
    }

    #[test]
    fn a_zero_rate_is_free_and_says_so() {
        let Some(rate) = crate::catalog::CreditRate::parse("x0.00") else {
            panic!("a published rate must parse");
        };
        let json = entry_with(Some(rate));
        assert_eq!(json["creditMultiplier"], 0.0);
        assert_eq!(json["isFree"], true);
    }

    #[test]
    fn a_model_without_a_rate_says_nothing_about_its_price() {
        let json = entry_with(None);
        assert!(json.get("credits").is_none(), "{json}");
        assert!(json.get("creditMultiplier").is_none(), "{json}");
        assert!(json.get("isFree").is_none(), "{json}");
    }

    #[test]
    fn an_unreadable_rate_is_published_as_it_stands() {
        let Some(rate) = crate::catalog::CreditRate::parse("按量付费") else {
            panic!("a published string must be kept");
        };
        let json = entry_with(Some(rate));
        assert_eq!(json["credits"], "按量付费");
        assert!(json["creditMultiplier"].is_null(), "{json}");
        // Unreadable is not free: the flag only appears when a number was read.
        assert!(json.get("isFree").is_none(), "{json}");
    }
}
