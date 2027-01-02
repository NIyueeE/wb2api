//! The Anthropic Messages routes: `POST /v1/messages` and
//! `POST /v1/messages/count_tokens`.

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
use crate::upstream::{ChatRequest, ChatStream};

/// The channel buffer of a converted stream.
const FRAME_BUFFER: usize = 32;

/// `POST /v1/messages`.
pub async fn messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(payload): ApiJson<serde_json::Value>,
) -> Response {
    if !state.api_authorized(&headers) {
        return ApiError::anthropic(Error::TokenExpired("missing or invalid API key".to_owned()))
            .into_response();
    }
    let chat = match super::translate::messages_to_chat(&payload) {
        Ok(chat) => chat,
        Err(reason) => return ApiError::anthropic(Error::BadRequest(reason)).into_response(),
    };
    let model = chat
        .get("model")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let want_stream = chat
        .get("stream")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let request = chat_request(&headers, &payload, chat);
    let started = std::time::Instant::now();
    let permit = match state.chat_permit() {
        Ok(permit) => permit,
        Err(err) => return ApiError::anthropic(err).into_response(),
    };

    let stream = match state.channel.chat(&request).await {
        Ok(stream) => stream,
        Err(err) => return ApiError::anthropic(err).into_response(),
    };
    let uid = stream.account_uid.clone();
    state.stats.note_account(&uid, false);
    tracing::info!(
        target: "wb2api::chat",
        family = "messages",
        model = %model,
        account = %crate::account::short_uid(&uid),
        stream = want_stream,
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "chat request accepted"
    );

    if want_stream {
        return Sse::new(anthropic_frames(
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
            let message = super::translate::chat_to_messages(&folded);
            Json(message).into_response()
        }
        Err(err) => {
            state.stats.note_account_failure(&uid);
            ApiError::anthropic(err).into_response()
        }
    }
}

/// `POST /v1/messages/count_tokens`.
///
/// The upstream has no Anthropic tokenizer, so the number is a character estimate
/// and is not presented as an official model-token count.
pub async fn count_tokens(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(payload): ApiJson<serde_json::Value>,
) -> Response {
    if !state.api_authorized(&headers) {
        return ApiError::anthropic(Error::TokenExpired("missing or invalid API key".to_owned()))
            .into_response();
    }
    let chat = match super::translate::messages_to_chat(&payload) {
        Ok(chat) => chat,
        Err(reason) => return ApiError::anthropic(Error::BadRequest(reason)).into_response(),
    };
    let tokens = super::translate::estimate_input_tokens(&chat);
    Json(serde_json::json!({"input_tokens": tokens})).into_response()
}

/// Builds the channel request, deriving a session key when the client sent none.
///
/// The session key is read from the original Anthropic payload before the
/// translation drops fields that the Anthropic shape carries (`metadata`,
/// `session_id`, ...). The translated messages are only the fallback source.
///
/// Takes the translated chat body by value so dispatch owns it instead of
/// deep-copying the whole conversation a second time.
fn chat_request(
    headers: &HeaderMap,
    original: &serde_json::Value,
    chat: serde_json::Value,
) -> ChatRequest {
    let session_key = session::extract_session_key(headers, original);
    let session_key = if session_key.is_empty() {
        session::derive_from_messages(
            chat.get("messages")
                .and_then(serde_json::Value::as_array)
                .map_or(&[], Vec::as_slice),
        )
    } else {
        session_key
    };
    ChatRequest {
        payload: chat,
        session_key,
        realm: None,
    }
}

/// Converts an upstream stream into client-facing Anthropic SSE frames.
fn anthropic_frames(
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
        let mut converter = super::stream::AnthropicStreamConverter::new(&model);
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
            let frames = anthropic_frames(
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
