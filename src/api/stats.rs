//! The stats route and the middleware that feeds it.
//!
//! Counting happens in one middleware rather than in each handler: a handler
//! knows its own work but not the shape of the whole surface, and a panel that
//! has to be told about a new route by a new `record` call is a panel that goes
//! stale. The middleware classifies the path, times the handler and counts the
//! status, which covers every route that exists and every route added later.
//!
//! Tokens are the exception. The upstream reports them on a trailing frame, so
//! only the pump that reads the stream can see them — [`note_frame`] is the one
//! line each pump calls, and it looks for a usage object rather than knowing
//! where each family puts it. Credits arrive in the same usage block, but the
//! streaming pumps collect them from the raw chunk before conversion, because
//! the Messages and Responses converters drop fields outside their client shape.

use std::time::Instant;

use axum::Router;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::AppState;
use super::admin;
use crate::stats::{Route, Stats};

/// Wraps every route in the counter middleware.
pub fn layer(router: Router<AppState>, state: &AppState) -> Router<AppState> {
    router.layer(axum::middleware::from_fn_with_state(
        state.clone(),
        middleware,
    ))
}

/// Times one request and counts it.
async fn middleware(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let route = Route::classify(request.uri().path());
    // The guard is taken before the handler runs and dropped after it answers,
    // so `inFlight` is a gauge of what is happening right now rather than a
    // total that only ever grows.
    let guard = state.stats.enter();
    let started = Instant::now();
    let response = next.run(request).await;
    drop(guard);
    state
        .stats
        .record(route, response.status().as_u16(), started.elapsed());
    response
}

/// `GET /admin/stats`: the counters since this process started.
///
/// Nothing here is persisted and nothing is sent upstream: a restart zeroes the
/// counters, which is the honest shape of a since-start counter.
pub async fn snapshot(State(state): State<AppState>, headers: axum::http::HeaderMap) -> Response {
    if !admin::authorized(&headers, &state) {
        return admin::deny();
    }
    axum::Json(state.stats.snapshot()).into_response()
}

/// Records the usage one frame carries, if it carries any.
///
/// The `contains` guard is what keeps a stream of content deltas cheap: a frame
/// without the substring cannot hold a usage object, and parsing every delta
/// would put JSON work on the hot path for a number that arrives once. Credits
/// are not read here: the Anthropic and Responses conversions reshape usage, so
/// their streaming pumps collect the raw upstream `credit` with
/// [`crate::stats::CreditTracker`].
pub fn note_frame(stats: &Stats, model: &str, uid: &str, data: &str) {
    if !data.contains("usage") {
        return;
    }
    let Ok(payload) = serde_json::from_str::<serde_json::Value>(data) else {
        return;
    };
    if let Some((prompt, completion)) = crate::stats::usage_in(&payload) {
        stats.note_usage(model, uid, prompt, completion);
    }
}

/// Records the quota window one answer or upstream chunk carries.
///
/// The usage block reports `quota: {model, percent, reset_at}` on every answer —
/// the share of the window's allowance already spent and the instant it comes
/// back. The window is recorded under the client's requested model because that
/// is what dispatch keys on, even when the upstream names a family in its own
/// echo. Streaming pumps call this with the raw upstream chunk: the converted
/// client frames no longer carry the upstream's quota block.
pub fn note_quota_value(
    quotas: &crate::throttle::Quotas,
    uid: &str,
    model: &str,
    payload: &serde_json::Value,
) {
    let usage = payload.get("usage").or_else(|| {
        payload
            .get("response")
            .and_then(|response| response.get("usage"))
    });
    let Some(usage) = usage.filter(|usage| usage.is_object()) else {
        return;
    };
    let Some(quota) = usage.get("quota").filter(|quota| quota.is_object()) else {
        return;
    };
    // The upstream normally sends the reset as a numeric string; accept a JSON
    // number as well, and let percent be a numeric string, so a schema tweak
    // does not silently drop the window. The quota block is recorded even when
    // the frame carried no token counts.
    let percent = quota.get("percent").and_then(|value| {
        value.as_f64().or_else(|| {
            value
                .as_str()
                .and_then(|text| text.trim().parse::<f64>().ok())
        })
    });
    let reset_at = quota.get("reset_at").and_then(|value| {
        value.as_i64().or_else(|| {
            value
                .as_str()
                .and_then(|text| text.trim().parse::<i64>().ok())
        })
    });
    if let (Some(percent), Some(reset_at)) = (percent, reset_at) {
        // The upstream names the *family* the quota belongs to, which is not
        // always the model the client asked for; the window is recorded under
        // the model the request carried, because that is what dispatch keys on.
        quotas.note(uid, model, percent, reset_at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_without_the_word_usage_is_not_parsed() {
        let stats = Stats::new();
        note_frame(
            &stats,
            "m",
            "u",
            "{\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}",
        );
        let snapshot = stats.snapshot();
        assert!(
            snapshot["models"]
                .as_object()
                .is_none_or(serde_json::Map::is_empty),
            "{snapshot}"
        );
    }

    #[test]
    fn a_usage_frame_is_counted() {
        let stats = Stats::new();
        note_frame(
            &stats,
            "glm-5.3",
            "demo-1",
            "{\"choices\":[],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":3}}",
        );
        let snapshot = stats.snapshot();
        assert_eq!(snapshot["models"]["glm-5.3"]["promptTokens"], 9);
        assert_eq!(snapshot["accounts"]["demo-1"]["completionTokens"], 3);
    }

    #[test]
    fn a_frame_that_is_not_json_is_ignored() {
        let stats = Stats::new();
        note_frame(&stats, "m", "u", "usage: not json at all");
        let snapshot = stats.snapshot();
        assert!(
            snapshot["models"]
                .as_object()
                .is_none_or(serde_json::Map::is_empty),
            "{snapshot}"
        );
    }

    #[test]
    fn the_anthropic_delta_shape_is_counted() {
        let stats = Stats::new();
        note_frame(
            &stats,
            "glm-5.3",
            "demo-1",
            "{\"type\":\"message_delta\",\"usage\":{\"input_tokens\":11,\"output_tokens\":5}}",
        );
        let snapshot = stats.snapshot();
        assert_eq!(snapshot["accounts"]["demo-1"]["promptTokens"], 11);
        assert_eq!(snapshot["accounts"]["demo-1"]["completionTokens"], 5);
    }

    #[test]
    fn a_quota_block_is_recorded_under_the_requested_model() {
        let quotas = crate::throttle::Quotas::default();
        let reset_at = crate::throttle::now_secs() + 60;
        let payload = serde_json::json!({
            "usage": {
                "prompt_tokens": 1,
                "completion_tokens": 1,
                "quota": {"model": "upstream-family", "percent": 100, "reset_at": reset_at.to_string()}
            }
        });
        note_quota_value(&quotas, "u1", "requested-model", &payload);
        let rows = quotas.snapshot();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["model"], "requested-model");
        assert_eq!(rows[0]["full"], true);
    }

    #[test]
    fn a_nested_response_quota_block_is_recorded_too() {
        let quotas = crate::throttle::Quotas::default();
        let reset_at = crate::throttle::now_secs() + 60;
        let payload = serde_json::json!({
            "response": {
                "usage": {
                    "input_tokens": 1,
                    "output_tokens": 1,
                    "quota": {"percent": 100, "reset_at": reset_at.to_string()}
                }
            }
        });
        note_quota_value(&quotas, "u1", "requested-model", &payload);
        assert_eq!(quotas.snapshot().len(), 1);
    }

    #[test]
    fn a_numeric_quota_reset_is_recorded_without_token_counts() {
        let quotas = crate::throttle::Quotas::default();
        let reset_at = crate::throttle::now_secs() + 60;
        let payload = serde_json::json!({
            "usage": {
                "quota": {"percent": "80.5", "reset_at": reset_at}
            }
        });
        note_quota_value(&quotas, "u1", "requested-model", &payload);
        let rows = quotas.snapshot();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["resetAt"], reset_at);
        assert_eq!(rows[0]["percent"], 80.5);
    }
}
