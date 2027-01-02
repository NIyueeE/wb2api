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
use axum::response::sse::{Event, KeepAlive};
use axum::response::{IntoResponse, Response, Sse};
use futures_util::StreamExt;
use tokio_stream::wrappers::ReceiverStream;

use super::session;
use super::stream::{Frame, ResponsesStreamConverter};
use super::translate::{
    ResponsesMeta, ResponsesRefusal, ResponsesTranslation, chat_to_responses,
    encode_compaction_summary, responses_to_chat, responses_usage_public,
};
use crate::api::{ApiError, ApiJson, AppState};
use crate::error::Error;
use crate::upstream::{ChatRequest, ChatStream};

/// The channel buffer of a converted stream.
const FRAME_BUFFER: usize = 32;

/// `POST /v1/responses` (and `/responses`).
pub async fn responses(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(payload): ApiJson<serde_json::Value>,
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
    ApiJson(payload): ApiJson<serde_json::Value>,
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

    let (translation, session_key) = match prepare_request(&headers, &payload, compact_path) {
        Ok(prepared) => prepared,
        Err(ResponsesRefusal::Stateful) => {
            return ApiError::openai_bad_request(ResponsesRefusal::Stateful.to_string())
                .into_response();
        }
    };
    let request = ChatRequest {
        payload: translation.chat,
        session_key,
        realm: None,
    };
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
    state.stats.note_account(&uid, false);
    tracing::info!(
        target: "wb2api::chat",
        family = "responses",
        model = %model,
        account = %crate::account::short_uid(&uid),
        stream = want_stream,
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "chat request accepted"
    );

    if translation.compaction {
        let _permit = permit;
        return answer_compaction(&state, stream, &model, &uid, want_stream).await;
    }
    if want_stream {
        return Sse::new(responses_frames(
            stream,
            model,
            translation.meta,
            std::sync::Arc::clone(&state.stats),
            std::sync::Arc::clone(&state.quotas),
            permit,
        ))
        .keep_alive(KeepAlive::default())
        .into_response();
    }
    let _permit = permit;
    answer_nonstream(&state, stream, &model, &uid, translation.meta).await
}

/// Validates and translates a request, or builds the error answer.
fn prepare_request(
    headers: &HeaderMap,
    payload: &serde_json::Value,
    compact_path: bool,
) -> Result<(ResponsesTranslation, String), ResponsesRefusal> {
    let translation = responses_to_chat(payload, compact_path)?;
    let session_key = session::extract_session_key(headers, payload);
    let session_key = if session_key.is_empty() {
        session::derive_from_messages(
            translation
                .chat
                .get("messages")
                .and_then(serde_json::Value::as_array)
                .map_or(&[], Vec::as_slice),
        )
    } else {
        session_key
    };
    Ok((translation, session_key))
}

/// Answers a compaction turn with one opaque compaction item.
async fn answer_compaction(
    state: &AppState,
    stream: ChatStream,
    model: &str,
    uid: &str,
    want_stream: bool,
) -> Response {
    let folded = match stream.aggregate().await {
        Ok(folded) => folded,
        Err(err) => {
            state.stats.note_account_failure(uid);
            return ApiError::openai(err).into_response();
        }
    };
    crate::stats::note_response_usage(&state.stats, model, uid, &folded);
    super::stats::note_quota_value(&state.quotas, uid, model, &folded);
    let summary = folded
        .get("choices")
        .and_then(serde_json::Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    if summary.is_empty() {
        state.stats.note_account_failure(uid);
        return ApiError::openai(Error::UpstreamStream(
            "compaction produced no summary (the model returned no text); retry".to_owned(),
        ))
        .into_response();
    }
    compaction_reply(&summary, model, &folded, want_stream)
}

/// Folds a normal (non-streaming) upstream answer into a response object.
async fn answer_nonstream(
    state: &AppState,
    stream: ChatStream,
    model: &str,
    uid: &str,
    meta: ResponsesMeta,
) -> Response {
    match stream.aggregate().await {
        Ok(folded) => {
            crate::stats::note_response_usage(&state.stats, model, uid, &folded);
            super::stats::note_quota_value(&state.quotas, uid, model, &folded);
            if super::translate::is_reasoning_only(&folded) {
                state.stats.note_account_failure(uid);
                return ApiError::openai(Error::UpstreamStream(
                    "upstream returned reasoning without output text; retry".to_owned(),
                ))
                .into_response();
            }
            Json(chat_to_responses(&folded, model, &meta)).into_response()
        }
        Err(err) => {
            state.stats.note_account_failure(uid);
            ApiError::openai(err).into_response()
        }
    }
}

/// Builds the compaction response object and its item.
fn compaction_item(summary: &str) -> serde_json::Value {
    serde_json::json!({
        "id": format!("cmp_{}", uuid::Uuid::new_v4().simple()),
        "type": "compaction",
        "encrypted_content": encode_compaction_summary(summary),
    })
}

/// Answers a compaction turn with one `compaction` item.
///
/// Codex stores the opaque `encrypted_content` and replays it as a compaction
/// item on later turns. Returning ordinary text instead makes the client report
/// zero compaction items and keep the uncompacted history, so the requested
/// format is the whole point of the route.
fn compaction_reply(
    summary: &str,
    model: &str,
    folded: &serde_json::Value,
    stream: bool,
) -> Response {
    let item = compaction_item(summary);
    let id = format!("resp_{}", uuid::Uuid::new_v4().simple());
    let created_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |span| i64::try_from(span.as_secs()).unwrap_or(i64::MAX));
    let usage = folded
        .get("usage")
        .and_then(responses_usage_public)
        .unwrap_or_else(|| serde_json::json!({"input_tokens": 0, "output_tokens": 0}));
    let completed = serde_json::json!({
        "id": id,
        "object": "response",
        "created_at": created_at,
        "status": "completed",
        "model": model,
        "output": [item.clone()],
        "output_text": "",
        "metadata": {},
        "usage": usage,
    });
    if !stream {
        return Json(completed).into_response();
    }
    let mut in_progress = completed.clone();
    in_progress["status"] = serde_json::Value::String("in_progress".to_owned());
    in_progress["output"] = serde_json::Value::Array(Vec::new());
    if let Some(object) = in_progress.as_object_mut() {
        object.remove("usage");
    }
    let mut sequence = 0u64;
    let mut frames: Vec<Frame> = Vec::new();
    for (event, response) in [
        ("response.created", in_progress.clone()),
        ("response.in_progress", in_progress),
    ] {
        sequence += 1;
        let payload = serde_json::json!({
            "type": event,
            "sequence_number": sequence,
            "response": response,
        });
        frames.push(Frame {
            event: Some(event.to_owned()),
            data: payload.to_string(),
        });
    }
    sequence += 1;
    frames.push(Frame {
        event: Some("response.output_item.added".to_owned()),
        data: serde_json::json!({
            "type": "response.output_item.added",
            "sequence_number": sequence,
            "output_index": 0,
            "item": item.clone(),
        })
        .to_string(),
    });
    sequence += 1;
    frames.push(Frame {
        event: Some("response.output_item.done".to_owned()),
        data: serde_json::json!({
            "type": "response.output_item.done",
            "sequence_number": sequence,
            "output_index": 0,
            "item": item,
        })
        .to_string(),
    });
    sequence += 1;
    frames.push(Frame {
        event: Some("response.completed".to_owned()),
        data: serde_json::json!({
            "type": "response.completed",
            "sequence_number": sequence,
            "response": completed,
        })
        .to_string(),
    });
    let stream = futures_util::stream::iter(
        frames
            .into_iter()
            .map(|frame| Ok::<_, std::convert::Infallible>(sse_event(frame))),
    );
    Sse::new(stream).into_response()
}

/// Converts an upstream stream into client-facing Responses SSE frames.
fn responses_frames(
    stream: ChatStream,
    model: String,
    meta: super::translate::ResponsesMeta,
    stats: std::sync::Arc<crate::stats::Stats>,
    quotas: std::sync::Arc<crate::throttle::Quotas>,
    permit: Option<tokio::sync::OwnedSemaphorePermit>,
) -> ReceiverStream<Result<Event, std::convert::Infallible>> {
    let (tx, rx) = tokio::sync::mpsc::channel(FRAME_BUFFER);
    tokio::spawn(async move {
        let _permit = permit;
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
fn sse_event(frame: Frame) -> Event {
    match frame.event {
        Some(name) => Event::default().event(name).data(frame.data),
        None => Event::default().data(frame.data),
    }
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
            let frames = responses_frames(
                stream,
                "m".to_owned(),
                super::super::translate::ResponsesMeta::default(),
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
