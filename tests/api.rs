//! End-to-end tests of the HTTP API against a stub upstream channel.
//!
//! The router is driven through `tower`'s `oneshot`, so the whole stack — auth,
//! translation, dispatch, stream conversion — runs without a socket. The stub
//! channel stands in for the upstream and replays a fixed SSE fixture.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::Value;
use tower::ServiceExt;

use wb2api::api::{AppState, router};
use wb2api::config::Settings;
use wb2api::error::Result;
use wb2api::store::AccountStore;
use wb2api::upstream::{ChatChannel, ChatRequest, ChatStream, FailingChannel};

/// The fixture the stub channel replays.
const UPSTREAM_SSE: &str = concat!(
    "data: {\"id\":\"u1\",\"choices\":[{\"delta\":{\"reasoning_content\":\"think\"}}]}\n\n",
    "data: {\"id\":\"u1\",\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\n",
    "data: {\"id\":\"u1\",\"choices\":[{\"delta\":{\"content\":\" world\"}}]}\n\n",
    "data: {\"id\":\"u1\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
    "data: {\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":3,\"total_tokens\":12}}\n\n",
    "data: [DONE]\n\n",
);

/// A channel that replays a fixed fixture.
#[derive(Debug)]
struct StubChannel;

impl ChatChannel for StubChannel {
    fn chat<'a>(&'a self, _request: &'a ChatRequest) -> wb2api::upstream::ChannelFuture<'a> {
        Box::pin(async {
            let stream = futures_util::stream::iter(
                UPSTREAM_SSE
                    .split_inclusive('\n')
                    .map(|line| Ok(bytes::Bytes::copy_from_slice(line.as_bytes()))),
            );
            Ok(ChatStream::new(
                wb2api::upstream::SseLineStream::new(stream),
                "stub",
                wb2api::realm::Realm::Cn,
                "logical-model",
            ))
        })
    }
}

/// Builds the router over the stub channel.
fn app() -> axum::Router {
    let settings = Arc::new(Settings {
        api_keys: vec!["test-key".to_owned()],
        ..Settings::default()
    });
    let store = AccountStore::open(std::path::Path::new("/nonexistent-wb2api-api-test"))
        .unwrap_or_default();
    let state = AppState::new(settings, store, Arc::new(StubChannel));
    router(state)
}

/// Builds the router with no keys configured.
fn open_app() -> axum::Router {
    let settings = Arc::new(Settings::default());
    let store = AccountStore::open(std::path::Path::new("/nonexistent-wb2api-api-test"))
        .unwrap_or_default();
    let state = AppState::new(settings, store, Arc::new(StubChannel));
    router(state)
}

/// Builds the router over a channel that always fails.
fn failing_app() -> axum::Router {
    let settings = Arc::new(Settings::default());
    let store = AccountStore::open(std::path::Path::new("/nonexistent-wb2api-api-test"))
        .unwrap_or_default();
    let state = AppState::new(settings, store, Arc::new(FailingChannel));
    router(state)
}

/// Posts JSON and reads the whole body.
async fn post_json(
    app: axum::Router,
    path: &str,
    body: Value,
    key: Option<&str>,
) -> (StatusCode, String) {
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json");
    if let Some(key) = key {
        request = request.header("authorization", format!("Bearer {key}"));
    }
    let request = request
        .body(Body::from(serde_json::to_vec(&body).unwrap_or_default()))
        .unwrap_or_else(|_| panic!("request"));
    let response = app
        .oneshot(request)
        .await
        .unwrap_or_else(|_| panic!("response"));
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap_or_default();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

/// Gets a path and reads the whole body.
async fn get(app: axum::Router, path: &str, key: Option<&str>) -> (StatusCode, String) {
    let mut request = Request::builder().method("GET").uri(path);
    if let Some(key) = key {
        request = request.header("authorization", format!("Bearer {key}"));
    }
    let request = request
        .body(Body::empty())
        .unwrap_or_else(|_| panic!("request"));
    let response = app
        .oneshot(request)
        .await
        .unwrap_or_else(|_| panic!("response"));
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap_or_default();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn health_needs_no_credentials() {
    let (status, body) = get(app(), "/health", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"status\":\"ok\""), "{body}");
}

#[tokio::test]
async fn models_lists_the_catalogue() {
    let (status, body) = get(app(), "/v1/models", Some("test-key")).await;
    assert_eq!(status, StatusCode::OK);
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["object"], "list");
    let data = parsed["data"].as_array().map_or(&[][..], Vec::as_slice);
    assert!(!data.is_empty(), "the bundled snapshot must be advertised");
    assert!(data.iter().any(|entry| entry["id"] == "deepseek-v4-flash"));
}

#[tokio::test]
async fn a_missing_key_is_refused() {
    let payload =
        serde_json::json!({"model": "m", "messages": [{"role": "user", "content": "hi"}]});
    let (status, body) = post_json(app(), "/v1/chat/completions", payload, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("invalid_request_error"), "{body}");
}

#[tokio::test]
async fn a_wrong_key_is_refused() {
    let payload =
        serde_json::json!({"model": "m", "messages": [{"role": "user", "content": "hi"}]});
    let (status, _) = post_json(app(), "/v1/chat/completions", payload, Some("nope")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn chat_completions_folds_the_stream() {
    let payload = serde_json::json!({
        "model": "logical-model",
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, body) = post_json(app(), "/v1/chat/completions", payload, Some("test-key")).await;
    assert_eq!(status, StatusCode::OK);
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["object"], "chat.completion");
    assert_eq!(parsed["model"], "logical-model");
    assert_eq!(parsed["choices"][0]["message"]["content"], "Hello world");
    assert_eq!(
        parsed["choices"][0]["message"]["reasoning_content"],
        "think"
    );
    assert_eq!(parsed["choices"][0]["finish_reason"], "stop");
    assert_eq!(parsed["usage"]["total_tokens"], 12);
}

#[tokio::test]
async fn chat_completions_streams_frames() {
    let payload = serde_json::json!({
        "model": "logical-model",
        "stream": true,
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, body) = post_json(app(), "/v1/chat/completions", payload, Some("test-key")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"content\":\"Hello\""), "{body}");
    assert!(body.contains("\"reasoning_content\":\"think\""), "{body}");
    assert!(body.contains("\"finish_reason\":\"stop\""), "{body}");
    // Usage rides on a trailing choices-less frame.
    assert!(body.contains("\"choices\":[]"), "{body}");
    assert!(body.contains("\"total_tokens\":12"), "{body}");
    assert!(body.contains("data: [DONE]"), "{body}");
}

#[tokio::test]
async fn a_payload_without_a_model_is_refused() {
    let payload = serde_json::json!({"messages": [{"role": "user", "content": "hi"}]});
    let (status, body) = post_json(app(), "/v1/chat/completions", payload, Some("test-key")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("model is required"), "{body}");
}

#[tokio::test]
async fn messages_folds_into_an_anthropic_shape() {
    let payload = serde_json::json!({
        "model": "logical-model",
        "max_tokens": 64,
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, body) = post_json(app(), "/v1/messages", payload, Some("test-key")).await;
    assert_eq!(status, StatusCode::OK);
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["type"], "message");
    assert_eq!(parsed["role"], "assistant");
    assert_eq!(parsed["model"], "logical-model");
    let content = parsed["content"].as_array().map_or(&[][..], Vec::as_slice);
    assert_eq!(content[0]["type"], "thinking");
    assert_eq!(content[1]["type"], "text");
    assert_eq!(content[1]["text"], "Hello world");
    assert_eq!(parsed["stop_reason"], "end_turn");
    assert_eq!(parsed["usage"]["input_tokens"], 9);
    assert_eq!(parsed["usage"]["output_tokens"], 3);
}

#[tokio::test]
async fn messages_streams_the_fixed_frame_order() {
    let payload = serde_json::json!({
        "model": "logical-model",
        "stream": true,
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, body) = post_json(app(), "/v1/messages", payload, Some("test-key")).await;
    assert_eq!(status, StatusCode::OK);
    for event in [
        "message_start",
        "content_block_start",
        "content_block_delta",
        "message_delta",
        "message_stop",
    ] {
        assert!(
            body.contains(&format!("event: {event}")),
            "missing {event} in {body}"
        );
    }
    assert!(body.contains("thinking_delta"), "{body}");
    assert!(body.contains("text_delta"), "{body}");
    assert!(body.contains("\"stop_reason\":\"end_turn\""), "{body}");
}

#[tokio::test]
async fn a_bad_messages_payload_is_refused_in_the_anthropic_shape() {
    let payload = serde_json::json!({"messages": [{"role": "user", "content": "hi"}]});
    let (status, body) = post_json(app(), "/v1/messages", payload, Some("test-key")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["type"], "error");
    assert_eq!(parsed["error"]["type"], "invalid_request_error");
    assert!(
        parsed["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("model is required")
    );
}

#[tokio::test]
async fn count_tokens_estimates_the_input() {
    let payload = serde_json::json!({
        "model": "logical-model",
        "messages": [{"role": "user", "content": "hello there"}],
    });
    let (status, body) = post_json(
        app(),
        "/v1/messages/count_tokens",
        payload,
        Some("test-key"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let tokens = parsed["input_tokens"].as_i64().unwrap_or(0);
    assert!(tokens > 0, "{body}");
}

#[tokio::test]
async fn an_unusable_pool_reports_overloaded() {
    let payload = serde_json::json!({
        "model": "logical-model",
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, body) = post_json(failing_app(), "/v1/chat/completions", payload, None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(body.contains("no channel is configured"), "{body}");
}

#[tokio::test]
async fn an_unusable_pool_reports_an_anthropic_error() {
    let payload = serde_json::json!({
        "model": "logical-model",
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, body) = post_json(failing_app(), "/v1/messages", payload, None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["error"]["type"], "overloaded_error");
}

#[tokio::test]
async fn an_open_gateway_needs_no_key() {
    let payload = serde_json::json!({
        "model": "logical-model",
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, body) = post_json(open_app(), "/v1/chat/completions", payload, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"content\":\"Hello world\""), "{body}");
}

#[tokio::test]
async fn the_models_route_answers_on_the_bare_path_too() {
    let (status, body) = get(app(), "/models", Some("test-key")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("deepseek-v4-flash"), "{body}");
}

/// The stub channel must be usable through the trait object the router holds.
#[tokio::test]
async fn the_stub_channel_opens_a_stream() -> Result<()> {
    let channel = StubChannel;
    let request = ChatRequest {
        payload: serde_json::json!({"model": "m"}),
        session_key: String::new(),
        realm: None,
    };
    let folded = channel.chat(&request).await?.aggregate().await?;
    assert_eq!(folded["choices"][0]["message"]["content"], "Hello world");
    Ok(())
}
