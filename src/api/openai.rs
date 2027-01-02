//! The `OpenAI`-compatible routes: `GET /v1/models` and
//! `POST /v1/chat/completions`.

use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive};
use axum::response::{IntoResponse, Response, Sse};
use futures_util::StreamExt;
use tokio_stream::wrappers::ReceiverStream;

use super::session;
use crate::api::{ApiError, ApiJson, AppState};
use crate::error::Error;
use crate::realm::Realm;
use crate::upstream::{ChatRequest, ChatStream};

/// The channel buffer of a converted stream.
const FRAME_BUFFER: usize = 32;

/// `GET /v1/models`.
pub async fn models(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !state.api_authorized(&headers) {
        return ApiError::openai(Error::TokenExpired("missing or invalid API key".to_owned()))
            .into_response();
    }
    let realm = Realm::default();
    // The shared catalogue is what makes the cache real: a catalogue built for
    // this answer would have an empty cache, and the TTL would never apply.
    let data = match state.catalog.entries_json(&state.settings, realm).await {
        Ok(data) => data,
        Err(err) => return ApiError::openai(err).into_response(),
    };
    // The operator's list decides what is advertised, never what may be called:
    // a hidden model still works, so this is the one place the filter applies.
    let allow = state.model_list.current();
    let data = crate::catalog::advertised_json(data, &allow);
    Json(serde_json::json!({"object": "list", "data": data})).into_response()
}

/// `POST /v1/chat/completions`.
pub async fn chat_completions(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(payload): ApiJson<serde_json::Value>,
) -> Response {
    if !state.api_authorized(&headers) {
        return ApiError::openai(Error::TokenExpired("missing or invalid API key".to_owned()))
            .into_response();
    }
    let Some(object) = payload.as_object() else {
        return ApiError::openai_bad_request("request body must be a JSON object").into_response();
    };
    let model = object
        .get("model")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    if model.is_empty() {
        return ApiError::openai_bad_request("model is required").into_response();
    }
    let want_stream = object
        .get("stream")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let request = chat_request(&headers, payload);
    let started = std::time::Instant::now();
    let permit = match state.chat_permit() {
        Ok(permit) => permit,
        Err(err) => return ApiError::openai(err).into_response(),
    };

    let stream = match state.channel.chat(&request).await {
        Ok(stream) => stream,
        Err(err) => return ApiError::openai(err).into_response(),
    };
    let uid = stream.account_uid.clone();
    // A request that reached an account spent a slot on it, whether or not the
    // turn produced anything worth counting.
    state.stats.note_account(&uid, false);
    tracing::info!(
        target: "wb2api::chat",
        family = "chat",
        model = %model,
        account = %crate::account::short_uid(&uid),
        stream = want_stream,
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "chat request accepted"
    );

    if want_stream {
        return Sse::new(chat_frames(
            stream,
            model,
            std::sync::Arc::clone(&state.stats),
            std::sync::Arc::clone(&state.quotas),
            permit,
        ))
        .keep_alive(KeepAlive::default())
        .into_response();
    }
    let _permit = permit;
    match stream.aggregate().await {
        Ok(folded) => {
            crate::stats::note_response_usage(&state.stats, &model, &uid, &folded);
            super::stats::note_quota_value(&state.quotas, &uid, &model, &folded);
            Json(folded).into_response()
        }
        Err(err) => {
            state.stats.note_account_failure(&uid);
            ApiError::openai(err).into_response()
        }
    }
}

/// Builds the channel request, deriving a session key when the client sent none.
///
/// Takes the parsed body by value: the handler has already read what it needs
/// from it, so the dispatch request owns the payload instead of deep-copying it.
fn chat_request(headers: &HeaderMap, payload: serde_json::Value) -> ChatRequest {
    let session_key = session::extract_session_key(headers, &payload);
    let session_key = if session_key.is_empty() {
        session::derive_from_messages(
            payload
                .get("messages")
                .and_then(serde_json::Value::as_array)
                .map_or(&[], Vec::as_slice),
        )
    } else {
        session_key
    };
    ChatRequest {
        payload,
        session_key,
        realm: None,
    }
}

/// Converts an upstream stream into client-facing `OpenAI` SSE frames.
fn chat_frames(
    stream: ChatStream,
    model: String,
    stats: std::sync::Arc<crate::stats::Stats>,
    quotas: std::sync::Arc<crate::throttle::Quotas>,
    permit: Option<tokio::sync::OwnedSemaphorePermit>,
) -> ReceiverStream<Result<Event, std::convert::Infallible>> {
    let (tx, rx) =
        tokio::sync::mpsc::channel::<Result<Event, std::convert::Infallible>>(FRAME_BUFFER);
    tokio::spawn(async move {
        let _permit = permit;
        let uid = stream.account_uid.clone();
        let mut converter = super::stream::ChatStreamConverter::new(&model);
        let mut lines = stream.lines;
        let mut failure = None;
        let mut saw_done = false;
        let mut saw_finish = false;
        let mut reasoning = crate::upstream::sse::ReasoningNormalizer::default();
        let mut credits = crate::stats::CreditTracker::default();
        loop {
            // The client went away: stop reading the upstream now so the
            // permit, the account lease and the response are released instead
            // of waiting for the idle read timeout.
            let line = tokio::select! {
                biased;
                () = tx.closed() => return,
                line = lines.next() => line,
            };
            let Some(line) = line else {
                break;
            };
            let chunk = match line {
                Ok(line) => {
                    if crate::upstream::sse::is_done_line(&line) {
                        saw_done = true;
                        break;
                    }
                    crate::upstream::sse::UpstreamChunk::parse(&line)
                }
                Err(err) => {
                    failure = Some(err.to_string());
                    None
                }
            };
            let Some(mut chunk) = chunk else {
                if failure.is_some() {
                    break;
                }
                continue;
            };
            if let Some(message) = chunk.error_message() {
                failure = Some(message);
                break;
            }
            if chunk.finish_reason().is_some() {
                saw_finish = true;
            }
            super::stats::note_quota_value(&quotas, &uid, &model, &chunk.value);
            if let Some(usage) = chunk.usage() {
                credits.observe(usage);
            }
            reasoning.normalize(&mut chunk);
            for frame in converter.feed(&chunk) {
                super::stats::note_frame(&stats, &model, &uid, &frame.data);
                if tx.send(Ok(sse_event(frame))).await.is_err() {
                    return;
                }
            }
        }
        if let Some(credit) = credits.credit() {
            stats.note_credit(&model, &uid, credit);
        }
        if failure.is_none() && !saw_done && !saw_finish {
            failure = Some("upstream stream ended without [DONE]".to_owned());
        }
        let failed = failure.is_some();
        let frames = match failure {
            Some(message) => converter.fail(&message),
            None => converter.finish(),
        };
        for frame in frames {
            super::stats::note_frame(&stats, &model, &uid, &frame.data);
            if tx.send(Ok(sse_event(frame))).await.is_err() {
                return;
            }
        }
        if !failed {
            let _ = tx.send(Ok(Event::default().data("[DONE]"))).await;
        }
    });
    ReceiverStream::new(rx)
}

/// Wraps one converter frame in an axum event.
///
/// The converter emits a payload and an optional event name; the transport owns
/// the wire format, so nothing is pre-wrapped.
fn sse_event(frame: super::stream::Frame) -> Event {
    let mut event = Event::default();
    if let Some(name) = frame.event {
        event = event.event(name);
    }
    event.data(frame.data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_dropped_client_releases_the_permit_without_waiting_for_the_upstream() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap_or_else(|err| panic!("runtime: {err}"));
        runtime.block_on(async {
            let slots = Arc::new(tokio::sync::Semaphore::new(1));
            let permit = slots
                .clone()
                .acquire_owned()
                .await
                .unwrap_or_else(|err| panic!("permit: {err}"));
            let lines = crate::upstream::sse::SseLineStream::new(futures_util::stream::pending::<
                reqwest::Result<bytes::Bytes>,
            >());
            let stream = ChatStream::new(lines, "u1", crate::realm::Realm::Cn, "m");
            let frames = chat_frames(
                stream,
                "m".to_owned(),
                Arc::new(crate::stats::Stats::new()),
                Arc::new(crate::throttle::Quotas::default()),
                Some(permit),
            );
            drop(frames);
            let reacquired =
                tokio::time::timeout(std::time::Duration::from_secs(1), slots.acquire()).await;
            assert!(
                matches!(reacquired, Ok(Ok(_))),
                "the pump must release its permit when the client drops the stream"
            );
        });
    }
}
