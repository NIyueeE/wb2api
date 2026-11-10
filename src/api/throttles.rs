//! The throttle routes: what the upstream has rate-limited, and until when.
//!
//! A model cooldown is invisible from the outside — the only symptom is that a
//! model stops being served while the account it ran on looks perfectly healthy.
//! These two routes make the state readable and, when a window is wrong, clearable
//! without a restart.
//!
//! They read the same registry the dispatcher consults, so what a panel shows is
//! what dispatch is acting on. There is no second copy to drift.

use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};

use super::AppState;
use super::admin;

/// `GET /admin/throttles`: every live model cooldown.
pub async fn list(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !admin::authorized(&headers, &state) {
        return admin::deny();
    }
    let rows = state.throttles.snapshot();
    Json(serde_json::json!({
        "data": rows,
        "count": rows.len(),
    }))
    .into_response()
}

/// `DELETE /admin/throttles`: lift every model cooldown.
///
/// The escape hatch for a window that was installed from a header the upstream
/// has since changed its mind about. It costs one wasted request per model the
/// next time each is called, which is cheaper than a restart and far cheaper
/// than a model that stays parked for six hours.
pub async fn clear(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !admin::authorized(&headers, &state) {
        return admin::deny();
    }
    let lifted = state.throttles.snapshot().len();
    state.throttles.clear_all();
    tracing::info!("an operator lifted {lifted} model cooldown(s)");
    Json(serde_json::json!({"lifted": lifted})).into_response()
}
