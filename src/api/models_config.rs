//! The model-list route: what the public route advertises, and nothing else.
//!
//! An operator's first question about a model list is usually "where did that
//! come from, and how do I change it" — the catalogue answers the first half and
//! this route answers the second. `GET` reads the list in force; `POST` replaces
//! it; `DELETE` clears it back to "advertise everything".
//!
//! The list is a display filter and is documented as one everywhere it appears:
//! it decides what `/v1/models` lists, never what a request may call. Hiding a
//! model from a picker must not break a client that already knows its id, and a
//! filter that quietly refused requests would be an access control nobody
//! configured.

use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use super::ApiJson;
use super::AppState;
use super::admin;

/// How many entries one list may hold.
///
/// A list is read by a human and matched against a catalogue of a few dozen
/// models; past this it is a configuration file wearing a route's clothes.
pub(super) const MAX_ENTRIES: usize = 200;

/// The body of `POST /admin/models-config`.
#[derive(Debug, Default, Deserialize)]
pub struct ModelsRequest {
    /// The models to advertise; empty clears the list.
    #[serde(default)]
    pub models: Vec<String>,
}

impl ModelsRequest {
    /// The entries this body asks for, cleaned.
    fn entries(&self) -> Vec<String> {
        normalize_models(&self.models)
    }
}

/// Cleans a list of advertised-model entries.
///
/// Whitespace is trimmed, empties dropped and duplicates removed — order
/// preserving, because a list pasted from a picker arrives with both and a
/// duplicate would only make the answer harder to read.
pub(super) fn normalize_models(models: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    models
        .iter()
        .map(|model| model.trim().to_owned())
        .filter(|model| !model.is_empty())
        .filter(|model| seen.insert(model.clone()))
        .collect()
}

/// `GET /admin/models-config`: the list the public route is advertising.
pub async fn read(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !admin::authorized(&headers, &state) {
        return admin::deny();
    }
    answer(&state, state.model_list.current()).await
}

/// `POST /admin/models-config`: replace the list.
pub async fn write(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<ModelsRequest>,
) -> Response {
    if !admin::authorized(&headers, &state) {
        return admin::deny();
    }
    let entries = body.entries();
    if entries.len() > MAX_ENTRIES {
        return admin::bad_request(format!("at most {MAX_ENTRIES} models may be listed"));
    }
    {
        let _settings_write = state.settings_writes.lock().await;
        if let Err(err) = state.panel.set_models(entries.clone()) {
            return admin::server_error(format!("cannot save the advertised models: {err}"));
        }
        state.model_list.replace(entries.clone());
    }
    tracing::info!("an operator set the advertised models to {entries:?}");
    answer(&state, entries).await
}

/// `DELETE /admin/models-config`: advertise everything again.
pub async fn clear(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !admin::authorized(&headers, &state) {
        return admin::deny();
    }
    {
        let _settings_write = state.settings_writes.lock().await;
        if let Err(err) = state.panel.set_models(Vec::new()) {
            return admin::server_error(format!("cannot save the advertised models: {err}"));
        }
        state.model_list.replace(Vec::new());
    }
    tracing::info!("an operator cleared the advertised-model list");
    answer(&state, Vec::new()).await
}

/// The answer both reads share: the list, and what it currently covers.
async fn answer(state: &AppState, entries: Vec<String>) -> Response {
    let realm = crate::realm::Realm::default();
    // The cached catalogue, not a fresh fetch: this answer is about the list in
    // force, and a rate-limited upstream should not make it slow or empty.
    let catalogue = state
        .catalog
        .entries(&state.settings, realm)
        .await
        .unwrap_or_default();
    let total = catalogue.len();
    let shown = crate::catalog::advertised(catalogue, &entries).len();
    Json(serde_json::json!({
        "models": entries,
        "advertising": if entries.is_empty() { "all".to_owned() } else { "listed".to_owned() },
        "shown": shown,
        "total": total,
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(models: &[&str]) -> ModelsRequest {
        serde_json::from_value::<ModelsRequest>(serde_json::json!({"models": models}))
            .unwrap_or_else(|_| panic!("a body"))
    }

    #[test]
    fn an_empty_list_advertises_everything() {
        let entries = body(&[]).entries();
        assert_eq!(entries.len(), 0);
    }

    #[test]
    fn whitespace_and_empties_are_dropped() {
        let entries = body(&[" glm-5.3 ", "", "   ", "hy3"]).entries();
        assert_eq!(entries, vec!["glm-5.3".to_owned(), "hy3".to_owned()]);
    }

    #[test]
    fn duplicates_are_collapsed() {
        let entries = body(&["hy3", "hy3", "glm-5.3", "hy3"]).entries();
        assert_eq!(entries, vec!["hy3".to_owned(), "glm-5.3".to_owned()]);
    }

    #[test]
    fn a_list_over_the_bound_is_left_for_the_handler_to_reject() {
        let many: Vec<String> = (0..300).map(|index| format!("model-{index}")).collect();
        let request = ModelsRequest { models: many };
        // `entries` no longer truncates: the handler compares the real length
        // and answers an error instead of silently keeping the first 200.
        assert!(request.entries().len() > MAX_ENTRIES);
    }
}
