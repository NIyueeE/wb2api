//! The `OpenAI` Responses routes: `POST /v1/responses`.
//!
//! The upstream speaks Chat Completions only, so this family is a translation
//! rather than a pass-through: [`responses_to_chat`] reshapes the request,
//! [`chat_to_responses`] folds the answer, and
//! [`ResponsesStreamConverter`] produces the event sequence a client stitches
//! its items from. Keeping the three halves separate is what lets each be tested
//! without a network.
//!
//! The gateway is stateless by design: it keeps no store of previous responses,
//! so a turn carrying `previous_response_id` is refused rather than answered
//! with the context quietly missing.

use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::sse::Event;
use axum::response::{IntoResponse, Response, Sse};
use futures_util::StreamExt;
use tokio_stream::wrappers::ReceiverStream;

use super::session;
use super::stream::{Frame, ResponsesStreamConverter};
use super::translate::{ResponsesRefusal, chat_to_responses, responses_to_chat};
use crate::api::{ApiError, AppState, authorized};
use crate::error::Error;
use crate::upstream::{ChatRequest, ChatStream};

/// The channel buffer of a converted stream.
const FRAME_BUFFER: usize = 32;

/// `POST /v1/responses` (and `/responses`).
pub async fn responses(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    inner(state, headers, payload, false).await
}

/// `POST /v1/responses/compact` (and `/responses/compact`).
///
/// Codex sends this when its context window fills. The route itself says this
/// is a compaction turn, which is what lets a `previous_response_id` ride
/// along: the turn asks for a handoff summary rather than a continuation, so
/// there is no state to replay.
pub async fn responses_compact(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    inner(state, headers, payload, true).await
}

/// The shared body of both routes.
async fn inner(
    state: AppState,
    headers: HeaderMap,
    payload: serde_json::Value,
    compact_path: bool,
) -> Response {
    if !authorized(&headers, &state.settings) {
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

    let translation = match responses_to_chat(&payload, compact_path) {
        Ok(translation) => translation,
        Err(ResponsesRefusal::Stateful) => {
            return ApiError::openai_bad_request(ResponsesRefusal::Stateful.to_string())
                .into_response();
        }
    };
    let session_key = session::extract_session_key(&headers, &payload);
    let session_key = if session_key.is_empty() {
        session::derive_from_messages(
            translation
                .chat
                .get("messages")
                .and_then(serde_json::Value::as_array)
                .map_or(&[], |list| list),
        )
    } else {
        session_key
    };
    let request = ChatRequest {
        payload: translation.chat,
        session_key,
        realm: None,
    };

    let stream = match state.channel.chat(&request).await {
        Ok(stream) => stream,
        Err(err) => return ApiError::openai(err).into_response(),
    };
    let uid = stream.account_uid.clone();
    state.stats.note_account(&uid, false);

    if want_stream {
        return Sse::new(responses_frames(
            stream,
            model,
            translation.meta,
            std::sync::Arc::clone(&state.stats),
            std::sync::Arc::clone(&state.quotas),
        ))
        .into_response();
    }
    match stream.aggregate().await {
        Ok(folded) => {
            if let Some((prompt, completion)) = crate::stats::usage_in(&folded) {
                state.stats.note_usage(&model, &uid, prompt, completion);
            }
            super::stats::note_quota_value(&state.quotas, &uid, &folded);
            Json(chat_to_responses(&folded, &model, &translation.meta)).into_response()
        }
        Err(err) => ApiError::openai(err).into_response(),
    }
}

/// Converts an upstream stream into client-facing Responses SSE frames.
fn responses_frames(
    stream: ChatStream,
    model: String,
    meta: super::translate::ResponsesMeta,
    stats: std::sync::Arc<crate::stats::Stats>,
    quotas: std::sync::Arc<crate::throttle::Quotas>,
) -> ReceiverStream<Result<Event, std::convert::Infallible>> {
    let (tx, rx) = tokio::sync::mpsc::channel(FRAME_BUFFER);
    tokio::spawn(async move {
        let uid = stream.account_uid.clone();
        let mut converter = ResponsesStreamConverter::new(&model, meta);
        // The opening envelope goes out before the first delta, so a client can
        // render its item structure while the text is still arriving.
        for frame in converter.start() {
            if tx.send(Ok(sse_event(frame))).await.is_err() {
                return;
            }
        }
        let mut lines = stream.lines;
        let mut failure = None;
        let mut saw_done = false;
        let mut saw_finish = false;
        let mut reasoning = crate::upstream::sse::ReasoningNormalizer::default();
        while let Some(line) = lines.next().await {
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
            reasoning.normalize(&mut chunk);
            for frame in converter.feed(&chunk) {
                super::stats::note_frame(&stats, &model, &uid, &frame.data);
                super::stats::note_quota(&quotas, &uid, &frame.data);
                if tx.send(Ok(sse_event(frame))).await.is_err() {
                    return;
                }
            }
        }
        if failure.is_none() && !saw_done && !saw_finish {
            failure = Some("upstream stream ended without [DONE]".to_owned());
        }
        let frames = match failure {
            Some(message) => converter.fail(&message),
            None => converter.finish(),
        };
        for frame in frames {
            super::stats::note_frame(&stats, &model, &uid, &frame.data);
            super::stats::note_quota(&quotas, &uid, &frame.data);
            if tx.send(Ok(sse_event(frame))).await.is_err() {
                return;
            }
        }
    });
    ReceiverStream::new(rx)
}

/// Wraps one converter frame in an axum event.
fn sse_event(frame: Frame) -> Event {
    match frame.event {
        Some(name) => Event::default().event(name).data(frame.data),
        None => Event::default().data(frame.data),
    }
}
