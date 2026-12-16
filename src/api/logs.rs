//! The log routes: the gateway's own record, over HTTP.
//!
//! Two shapes, because a panel and a shell want different things. `GET
//! /admin/logs` answers with the lines a reader has not seen yet, as JSON with
//! a `seq` to resume from — that is what a panel polls. `GET
//! /admin/logs/stream` keeps the connection open and pushes each line as it is
//! written — that is what a shell tails, and what a panel uses when it wants a
//! live activity feed without asking for it fifty times a minute.
//!
//! Both are behind the admin gate: the log names accounts, endpoints and
//! failures, which is operator information rather than public information.

use axum::Json;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use tokio_stream::StreamExt as _;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;

use super::AppState;
use super::admin;
use crate::observe::LogLine;

/// How many lines one answer may carry.
///
/// The ring holds [`crate::observe`]'s worth, so the ceiling only stops a
/// caller from asking for more than exists.
const MAX_LINES: usize = 500;

/// The query of `GET /admin/logs`.
#[derive(Debug, Default, Deserialize)]
pub struct LogQuery {
    /// Return only the lines after this sequence number.
    #[serde(default)]
    pub since: Option<u64>,
    /// How many lines to return; defaults to the whole ring.
    #[serde(default)]
    pub limit: Option<usize>,
}

impl LogQuery {
    /// The sequence number to resume after.
    fn after(&self) -> u64 {
        self.since.unwrap_or_default()
    }

    /// How many lines were asked for, bounded by the ring's own size.
    fn limit(&self) -> usize {
        self.limit.unwrap_or(MAX_LINES).clamp(1, MAX_LINES)
    }
}

/// `GET /admin/logs`: the lines the caller has not seen.
pub async fn recent(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<LogQuery>, QueryRejection>,
) -> Response {
    if !admin::authorized(&headers, &state) {
        return admin::deny();
    }
    let Ok(Query(query)) = query else {
        return admin::bad_request(
            "invalid log query: since and limit must be non-negative integers",
        );
    };
    let lines = state.logs.since(query.after(), query.limit());
    Json(serde_json::json!({
        "seq": state.logs.latest(),
        "lines": lines.iter().map(LogLine::to_json).collect::<Vec<_>>(),
    }))
    .into_response()
}

/// `GET /admin/logs/stream`: a live tail of the log.
pub async fn stream(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !admin::authorized(&headers, &state) {
        return admin::deny();
    }
    let tail = BroadcastStream::new(state.logs.subscribe()).filter_map(|item| match item {
        Ok(line) => Some(Ok::<Event, std::convert::Infallible>(
            Event::default().event("log").data(line.render()),
        )),
        // A reader that fell behind loses what it missed; the next line is
        // still worth pushing, so a lag is a skip rather than an end.
        Err(BroadcastStreamRecvError::Lagged(_)) => None,
    });
    Sse::new(tail)
        .keep_alive(KeepAlive::default())
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reader_that_sends_nothing_gets_everything() {
        let query = LogQuery::default();
        assert_eq!(query.after(), 0);
        assert_eq!(query.limit(), MAX_LINES);
    }

    #[test]
    fn a_limit_is_bounded_by_the_ring() {
        let query = LogQuery {
            since: Some(12),
            limit: Some(10_000),
        };
        assert_eq!(query.after(), 12);
        assert_eq!(query.limit(), MAX_LINES);
    }

    #[test]
    fn a_zero_limit_still_returns_one_line() {
        let query = LogQuery {
            since: None,
            limit: Some(0),
        };
        assert_eq!(query.limit(), 1);
    }
}
