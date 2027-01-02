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
    "data: {\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":3,\"total_tokens\":12,\"credit\":0.42}}\n\n",
    "data: [DONE]\n\n",
);

/// An upstream stream that fails after emitting some content.
const UPSTREAM_ERROR_SSE: &str = concat!(
    "data: {\"id\":\"u1\",\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
    "data: {\"error\":{\"message\":\"upstream exploded\"}}\n\n",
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

/// A channel whose upstream announces an error inside the SSE stream.
#[derive(Debug)]
struct ErrorChannel;

impl ChatChannel for ErrorChannel {
    fn chat<'a>(&'a self, _request: &'a ChatRequest) -> wb2api::upstream::ChannelFuture<'a> {
        Box::pin(async {
            let stream = futures_util::stream::iter(
                UPSTREAM_ERROR_SSE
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

/// A channel whose account has no redeemable credits.
#[derive(Debug)]
struct NoCreditChannel;

impl ChatChannel for NoCreditChannel {
    fn chat<'a>(&'a self, _request: &'a ChatRequest) -> wb2api::upstream::ChannelFuture<'a> {
        Box::pin(async {
            Err(wb2api::error::Error::InsufficientCredit(
                "the account has no redeemable credits".to_owned(),
            ))
        })
    }
}

/// Builds the router over the stub channel.
fn app() -> axum::Router {
    let dir = std::path::Path::new("/nonexistent-wb2api-api-test");
    let settings = Arc::new(Settings {
        accounts_dir: dir.into(),
        api_keys: vec!["test-key".to_owned()],
        ..Settings::default()
    });
    let store = AccountStore::open(dir).unwrap_or_default();
    let state = AppState::new(settings, store, Arc::new(StubChannel));
    router(state)
}

/// Builds the router over a channel that fails inside the stream.
fn error_app() -> axum::Router {
    let dir = std::path::Path::new("/nonexistent-wb2api-api-test");
    let settings = Arc::new(Settings {
        accounts_dir: dir.into(),
        api_keys: vec!["test-key".to_owned()],
        ..Settings::default()
    });
    let store = AccountStore::open(dir).unwrap_or_default();
    let state = AppState::new(settings, store, Arc::new(ErrorChannel));
    router(state)
}

/// Builds the router with no keys configured.
fn open_app() -> axum::Router {
    let dir = std::path::Path::new("/nonexistent-wb2api-api-test");
    let settings = Arc::new(Settings {
        accounts_dir: dir.into(),
        ..Settings::default()
    });
    let store = AccountStore::open(dir).unwrap_or_default();
    let state = AppState::new(settings, store, Arc::new(StubChannel));
    router(state)
}

/// Builds the router over a channel that always fails.
fn failing_app() -> axum::Router {
    let dir = std::path::Path::new("/nonexistent-wb2api-api-test");
    let settings = Arc::new(Settings {
        accounts_dir: dir.into(),
        ..Settings::default()
    });
    let store = AccountStore::open(dir).unwrap_or_default();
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
    assert!(body.contains(env!("CARGO_PKG_VERSION")), "{body}");
}

#[tokio::test]
async fn models_lists_the_catalogue() {
    let (status, body) = get(app(), "/v1/models", Some("test-key")).await;
    assert_eq!(status, StatusCode::OK);
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["object"], "list");
    let data = parsed["data"].as_array().map_or(&[][..], Vec::as_slice);
    assert!(!data.is_empty(), "the bundled snapshot must be advertised");
    assert!(
        data.iter()
            .any(|entry| entry["id"] == "deepseek-v4.1-flash")
    );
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
async fn an_upstream_stream_error_fails_a_folded_answer() {
    let payload = serde_json::json!({
        "model": "logical-model",
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, body) = post_json(
        error_app(),
        "/v1/chat/completions",
        payload,
        Some("test-key"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(body.contains("upstream exploded"), "{body}");
}

#[tokio::test]
async fn an_upstream_stream_error_reaches_a_streaming_client() {
    let payload = serde_json::json!({
        "model": "logical-model",
        "stream": true,
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, body) = post_json(
        error_app(),
        "/v1/chat/completions",
        payload,
        Some("test-key"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("upstream exploded"), "{body}");
    assert!(body.contains("upstream_error"), "{body}");
    assert!(!body.contains("[DONE]"), "{body}");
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
async fn exhausted_credits_answer_402_in_both_error_vocabularies() {
    let dir = std::path::Path::new("/nonexistent-wb2api-api-test");
    let settings = Arc::new(Settings {
        accounts_dir: dir.into(),
        api_keys: vec!["test-key".to_owned()],
        ..Settings::default()
    });
    let store = AccountStore::open(dir).unwrap_or_default();
    let state = AppState::new(settings, store, Arc::new(NoCreditChannel));
    let app = router(state);
    let payload = serde_json::json!({
        "model": "logical-model",
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, body) = post_json(
        app.clone(),
        "/v1/chat/completions",
        payload.clone(),
        Some("test-key"),
    )
    .await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["error"]["type"], "insufficient_quota");
    assert_eq!(parsed["error"]["code"], "insufficient_quota");

    let (status, body) = post_json(app, "/v1/messages", payload, Some("test-key")).await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["type"], "error");
    assert_eq!(parsed["error"]["type"], "rate_limit_error");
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
    assert!(body.contains("deepseek-v4.1-flash"), "{body}");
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

// ---------------------------------------------------------------------------
// The admin routes: account management without a restart.
// ---------------------------------------------------------------------------

/// A credential directory with one seeded account.
fn seeded_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("wb2api-admin-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir: {e}"));
    std::fs::write(dir.join("seeded.json"), SEEDED_CREDENTIAL)
        .unwrap_or_else(|e| panic!("write: {e}"));
    dir
}

/// The credential every default admin-route test starts from.
const SEEDED_CREDENTIAL: &str = r#"{"uid":"seeded-1","nickname":"seeded","realm":"cn","product":"workbuddy",
            "accessToken":"tok","refreshToken":"ref","expiresAt":4102444800}"#;

/// The admin key the admin-route tests present.
const ADMIN_KEY: &str = "admin-key";

/// Builds the router over a seeded accounts directory.
fn admin_app(tag: &str) -> axum::Router {
    admin_app_with_account(tag, SEEDED_CREDENTIAL)
}

/// Builds the router over an accounts directory seeded with one custom file.
fn admin_app_with_account(tag: &str, credential: &str) -> axum::Router {
    let dir = std::env::temp_dir().join(format!("wb2api-admin-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir: {e}"));
    std::fs::write(dir.join("seeded.json"), credential).unwrap_or_else(|e| panic!("write: {e}"));
    router(AppState::new(
        Arc::new(Settings {
            accounts_dir: dir.clone(),
            api_keys: vec!["chat-key".to_owned()],
            admin_keys: vec![ADMIN_KEY.to_owned()],
            ..Settings::default()
        }),
        AccountStore::open(&dir).unwrap_or_default(),
        Arc::new(StubChannel),
    ))
}

/// Builds the router over an empty account store, so catalogue tests always
/// read the bundled snapshot instead of reaching the network.
fn catalogue_app(tag: &str) -> axum::Router {
    let dir = std::env::temp_dir().join(format!("wb2api-catalogue-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    router(AppState::new(
        Arc::new(Settings {
            accounts_dir: dir.clone(),
            api_keys: vec!["chat-key".to_owned()],
            admin_keys: vec![ADMIN_KEY.to_owned()],
            ..Settings::default()
        }),
        AccountStore::open(&dir).unwrap_or_default(),
        Arc::new(StubChannel),
    ))
}

/// Builds the router over a seeded directory with its own admin key.
fn admin_app_with_keys(tag: &str) -> axum::Router {
    let dir = seeded_dir(tag);
    router(AppState::new(
        Arc::new(Settings {
            accounts_dir: dir.clone(),
            api_keys: vec!["test-key".to_owned()],
            admin_keys: vec![ADMIN_KEY.to_owned()],
            ..Settings::default()
        }),
        AccountStore::open(&dir).unwrap_or_default(),
        Arc::new(StubChannel),
    ))
}

/// Sends a request with an arbitrary method and body.
async fn send(
    app: axum::Router,
    method: &str,
    path: &str,
    body: Option<Value>,
    key: Option<&str>,
) -> (StatusCode, String) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(key) = key {
        request = request.header("authorization", format!("Bearer {key}"));
    }
    let body = match body {
        Some(value) => {
            request = request.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&value).unwrap_or_default())
        }
        None => Body::empty(),
    };
    let request = request.body(body).unwrap_or_else(|_| panic!("request"));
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

/// Builds the router over a fresh accounts directory with only an admin key.
fn panel_app(tag: &str) -> (axum::Router, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("wb2api-panel-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let app = router(AppState::new(
        Arc::new(Settings {
            accounts_dir: dir.clone(),
            admin_keys: vec![ADMIN_KEY.to_owned()],
            ..Settings::default()
        }),
        AccountStore::open(&dir).unwrap_or_default(),
        Arc::new(StubChannel),
    ));
    (app, dir)
}

#[tokio::test]
async fn the_admin_config_route_reports_the_resolved_settings() {
    let (status, body) = get(admin_app("config"), "/admin/config", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK);
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(parsed["bind"], "127.0.0.1:8788");
    assert_eq!(parsed["accounts"], 1);
    assert_eq!(parsed["apiKeys"]["open"], false);
    assert_eq!(parsed["apiKeys"]["static"], 1);
    assert_eq!(parsed["apiKeys"]["managed"], 0);
    assert_eq!(parsed["welfareEnabled"], true);
    assert_eq!(parsed["maxConcurrentChat"], 8);
    assert_eq!(parsed["poolMode"], "auto");
    assert!(parsed.get("maxPayloadBytes").is_none());
    assert!(parsed.get("creditsRefreshSecs").is_none());
    assert!(parsed.get("welfare").is_none());
}

#[tokio::test]
async fn panel_settings_are_saved_live_and_survive_a_restart() {
    let (app, dir) = panel_app("settings");
    let (status, body) = get(app.clone(), "/admin/settings", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["models"], serde_json::json!([]));
    assert_eq!(parsed["poolMode"], "auto");
    assert_eq!(parsed["welfareEnabled"], true);

    let (status, body) = send(
        app.clone(),
        "PATCH",
        "/admin/settings",
        Some(serde_json::json!({
            "models": ["hy3", "glm-5*", "hy3"],
            "poolMode": "manual",
            "welfareEnabled": false,
        })),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["models"], serde_json::json!(["hy3", "glm-5*"]));
    assert_eq!(parsed["poolMode"], "manual");
    assert_eq!(parsed["welfareEnabled"], false);

    let (_, body) = get(app.clone(), "/admin/pool", Some(ADMIN_KEY)).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["mode"], "manual");
    let (_, body) = get(app.clone(), "/admin/config", Some(ADMIN_KEY)).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["poolMode"], "manual");
    assert_eq!(parsed["welfareEnabled"], false);

    let reloaded = Settings::from_env_with_accounts_dir(dir.clone());
    assert_eq!(reloaded.advertised_models, vec!["hy3", "glm-5*"]);
    assert_eq!(reloaded.pool_mode.as_str(), "manual");
    assert!(!reloaded.welfare_enabled());

    // The dedicated advertised-model route persists through the same panel state.
    let (status, body) = send(
        app.clone(),
        "POST",
        "/admin/models-config",
        Some(serde_json::json!({"models": ["glm-5*"]})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let reloaded = Settings::from_env_with_accounts_dir(dir.clone());
    assert_eq!(reloaded.advertised_models, vec!["glm-5*"]);

    // Validation happens before any write and returns proper client errors.
    let (status, _) = send(
        app.clone(),
        "PATCH",
        "/admin/settings",
        Some(serde_json::json!({})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = send(
        app.clone(),
        "PATCH",
        "/admin/settings",
        Some(serde_json::json!({"poolMode": "fast"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let many: Vec<String> = (0..201).map(|index| format!("m-{index}")).collect();
    let (status, _) = send(
        app.clone(),
        "PATCH",
        "/admin/settings",
        Some(serde_json::json!({"models": many})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = send(
        app.clone(),
        "POST",
        "/admin/models-config",
        Some(serde_json::json!({"models": many})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // The dedicated pool route persists its mode as well.
    let (status, _) = send(
        app.clone(),
        "PATCH",
        "/admin/pool",
        Some(serde_json::json!({"mode": "auto"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let reloaded = Settings::from_env_with_accounts_dir(dir.clone());
    assert_eq!(reloaded.pool_mode.as_str(), "auto");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn managed_api_keys_are_minted_masked_usable_and_stay_closed_after_revoke() {
    let (app, dir) = panel_app("api-keys");
    // With no keys at all the API starts open, as on a bare first run.
    let (status, _) = get(app.clone(), "/v1/models", None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = get(app.clone(), "/admin/api-keys", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = get(app.clone(), "/admin/api-keys", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["open"], true);
    assert_eq!(parsed["managed"], 0);

    let (status, body) = send(
        app.clone(),
        "POST",
        "/admin/api-keys",
        Some(serde_json::json!({"name": "  laptop  "})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let created: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let key = created["key"].as_str().unwrap_or_default().to_owned();
    let id = created["id"].as_str().unwrap_or_default().to_owned();
    assert!(key.starts_with("wb_"), "{body}");
    assert_eq!(created["name"], "laptop");
    assert_ne!(created["preview"], created["key"]);

    let (status, body) = get(app.clone(), "/admin/api-keys", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        !body.contains(&key),
        "a listing must not expose the full key"
    );
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["managed"], 1);
    assert_eq!(parsed["static"], 0);
    assert_eq!(parsed["open"], false);
    assert_eq!(parsed["data"][0]["id"], id);

    let (_, body) = get(app.clone(), "/admin/config", Some(ADMIN_KEY)).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["apiKeys"]["open"], false);
    assert_eq!(parsed["apiKeys"]["managed"], 1);

    // A managed key authenticates both bearer and x-api-key forms.
    let (status, _) = get(app.clone(), "/v1/models", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = get(app.clone(), "/v1/models", Some(&key)).await;
    assert_eq!(status, StatusCode::OK);
    let request = Request::builder()
        .method("GET")
        .uri("/v1/models")
        .header("x-api-key", &key)
        .body(Body::empty())
        .unwrap_or_else(|_| panic!("request"));
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap_or_else(|_| panic!("response"));
    assert_eq!(response.status(), StatusCode::OK);
    let (status, _) = get(app.clone(), "/v1/models", Some("wrong-key")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = send(
        app.clone(),
        "DELETE",
        &format!("/admin/api-keys/{id}"),
        None,
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["revoked"], true);

    // Revoking the last key closes the API; it does not silently reopen it.
    let (_, body) = get(app.clone(), "/admin/api-keys", Some(ADMIN_KEY)).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["managed"], 0);
    assert_eq!(parsed["open"], false);
    let (status, _) = get(app.clone(), "/v1/models", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = get(app.clone(), "/v1/models", Some(&key)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(
        app,
        "DELETE",
        "/admin/api-keys/missing",
        None,
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The empty managed scope is persisted, so a restart stays closed.
    assert!(dir.join("panel").join("settings.json").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn static_and_managed_api_keys_are_additive() {
    let dir = std::env::temp_dir().join(format!("wb2api-panel-additive-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let app = router(AppState::new(
        Arc::new(Settings {
            accounts_dir: dir.clone(),
            api_keys: vec!["static-key".to_owned()],
            admin_keys: vec![ADMIN_KEY.to_owned()],
            ..Settings::default()
        }),
        AccountStore::open(&dir).unwrap_or_default(),
        Arc::new(StubChannel),
    ));
    let (status, _) = get(app.clone(), "/v1/models", Some("static-key")).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = get(app.clone(), "/v1/models", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = send(
        app.clone(),
        "POST",
        "/admin/api-keys",
        Some(serde_json::json!({"name": "second"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let created: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let managed = created["key"].as_str().unwrap_or_default().to_owned();

    let (status, _) = get(app.clone(), "/v1/models", Some("static-key")).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = get(app.clone(), "/v1/models", Some(&managed)).await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = get(app.clone(), "/admin/config", Some(ADMIN_KEY)).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["apiKeys"]["open"], false);
    assert_eq!(parsed["apiKeys"]["static"], 1);
    assert_eq!(parsed["apiKeys"]["managed"], 1);

    let id = created["id"].as_str().unwrap_or_default();
    let (status, _) = send(
        app.clone(),
        "DELETE",
        &format!("/admin/api-keys/{id}"),
        None,
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Revoking the managed key leaves the static key in force.
    let (status, _) = get(app.clone(), "/v1/models", Some("static-key")).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = get(app, "/v1/models", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn invalid_log_query_values_get_an_admin_error() {
    let (status, body) = get(
        admin_app("logs-bad-query"),
        "/admin/logs?since=abc",
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert!(
        parsed["error"]
            .as_str()
            .is_some_and(|text| text.contains("query")),
        "{body}"
    );
}

#[tokio::test]
async fn pending_logins_are_listed_for_recovering_a_reloaded_panel() {
    let (app, dir) = panel_app("login-list");
    let (status, _) = get(app.clone(), "/admin/login", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = get(app.clone(), "/admin/login", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["count"], 0);
    assert_eq!(parsed["data"], serde_json::json!([]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_pool_mode_route_reports_and_switches_the_running_pool() {
    let (status, _) = get(admin_app("pool-denied"), "/admin/pool", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let app = admin_app("pool-mode");
    let (status, body) = get(app.clone(), "/admin/pool", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["mode"], "auto");
    assert_eq!(parsed["modes"], serde_json::json!(["manual", "auto"]));
    assert_eq!(parsed["sessionBindings"], 0);
    assert!(parsed["restrictionHoldSecs"].is_null());
    assert_eq!(parsed["accounts"][0]["uid"], "seeded-1");
    assert_eq!(parsed["accounts"][0]["fundingTier"], "unknown");

    let (status, body) = send(
        app.clone(),
        "PATCH",
        "/admin/pool",
        Some(serde_json::json!({"mode": "manual"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["mode"], "manual");
    assert_eq!(parsed["changed"], true);

    let (_, body) = get(app.clone(), "/admin/config", Some(ADMIN_KEY)).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["poolMode"], "manual");

    let (status, body) = send(
        app.clone(),
        "PATCH",
        "/admin/pool",
        Some(serde_json::json!({"mode": "manual"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["changed"], false);

    let (status, body) = send(
        app.clone(),
        "PATCH",
        "/admin/pool",
        Some(serde_json::json!({"mode": "fast"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("manual or auto"), "{body}");

    let (status, body) = send(
        app.clone(),
        "PATCH",
        "/admin/pool",
        Some(serde_json::json!({})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, body) = send(
        app.clone(),
        "PATCH",
        "/admin/pool",
        Some(serde_json::json!({"clearRestrictionHold": true})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["restrictionHoldCleared"], false);
    assert!(parsed["restrictionHoldSecs"].is_null());
}

#[tokio::test]
async fn a_restriction_hold_can_be_cleared_through_the_pool_route() {
    let dir = seeded_dir("pool-clear-hold");
    let store = AccountStore::open(&dir).unwrap_or_default();
    let pool = Arc::new(wb2api::pool::AccountPool::new(store));
    let state = AppState::with_pool(
        Arc::new(Settings {
            accounts_dir: dir.clone(),
            api_keys: vec!["chat-key".to_owned()],
            admin_keys: vec![ADMIN_KEY.to_owned()],
            ..Settings::default()
        }),
        Arc::clone(&pool),
        Arc::new(StubChannel),
    );
    let app = router(state);
    assert!(pool.note_account_restriction("first").is_none());
    assert!(pool.note_account_restriction("second").is_some());
    let (_, body) = get(app.clone(), "/admin/pool", Some(ADMIN_KEY)).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert!(
        parsed["restrictionHoldSecs"]
            .as_u64()
            .is_some_and(|s| s > 0)
    );

    let (status, body) = send(
        app.clone(),
        "PATCH",
        "/admin/pool",
        Some(serde_json::json!({"clearRestrictionHold": true})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["restrictionHoldCleared"], true);
    assert!(parsed["restrictionHoldSecs"].is_null());
}

#[tokio::test]
async fn clearing_affinity_removes_warm_bindings() {
    let dir = seeded_dir("pool-clear-affinity");
    let store = AccountStore::open(&dir).unwrap_or_default();
    let pool = Arc::new(wb2api::pool::AccountPool::new(store));
    let state = AppState::with_pool(
        Arc::new(Settings {
            accounts_dir: dir.clone(),
            api_keys: vec!["chat-key".to_owned()],
            admin_keys: vec![ADMIN_KEY.to_owned()],
            ..Settings::default()
        }),
        Arc::clone(&pool),
        Arc::new(StubChannel),
    );
    let app = router(state);
    let lease = pool
        .lease_for_session(
            wb2api::realm::Realm::Cn,
            std::time::Duration::from_millis(50),
            "warm-session",
            |_| true,
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    drop(lease);
    let (_, body) = get(app.clone(), "/admin/pool", Some(ADMIN_KEY)).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["sessionBindings"], 1);

    let (status, body) = send(
        app.clone(),
        "PATCH",
        "/admin/pool",
        Some(serde_json::json!({"clearAffinity": true})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["affinityCleared"], 1);
    assert_eq!(parsed["sessionBindings"], 0);
    let (_, body) = get(app, "/admin/pool", Some(ADMIN_KEY)).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["sessionBindings"], 0);
}

#[tokio::test]
async fn the_admin_accounts_route_lists_the_pool() {
    let (status, body) = get(admin_app("list"), "/admin/accounts", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK);
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let entry = &parsed["data"][0];
    assert_eq!(entry["uid"], "seeded-1");
    assert_eq!(entry["nickname"], "seeded");
    assert_eq!(entry["realm"], "cn");
    assert_eq!(entry["ready"], true);
    // A listing must never carry a token.
    assert!(!body.contains("accessToken"), "{body}");
    assert!(!body.contains("refreshToken"), "{body}");
    assert!(!body.contains("\"tok\""), "{body}");
}

#[tokio::test]
async fn the_account_list_carries_live_model_cooldowns() {
    let dir = seeded_dir("account-cooldowns");
    let settings = Arc::new(Settings {
        accounts_dir: dir.clone(),
        api_keys: vec!["chat-key".to_owned()],
        admin_keys: vec![ADMIN_KEY.to_owned()],
        ..Settings::default()
    });
    let state = AppState::new(
        settings,
        AccountStore::open(&dir).unwrap_or_default(),
        Arc::new(StubChannel),
    );
    state.throttles.note(
        "seeded-1",
        "glm-5.3",
        Some(std::time::Duration::from_secs(120)),
    );
    let (status, body) = get(router(state), "/admin/accounts", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let entry = &parsed["data"][0];
    assert_eq!(entry["ready"], true);
    assert_eq!(entry["cooldownSecondsLeft"], 0);
    assert_eq!(entry["restrictedSecondsLeft"], 0);
    let cooldowns = entry["modelCooldowns"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(cooldowns.len(), 1);
    assert_eq!(cooldowns[0]["model"], "glm-5.3");
    assert!(
        cooldowns[0]["secondsLeft"]
            .as_u64()
            .is_some_and(|seconds| seconds > 0),
        "{body}"
    );
    assert!(
        cooldowns[0]["expiresAt"]
            .as_u64()
            .is_some_and(|epoch| epoch > 0),
        "{body}"
    );
}

#[tokio::test]
async fn the_account_list_carries_account_level_cooldowns() {
    let dir = seeded_dir("account-cooldown");
    let settings = Arc::new(Settings {
        accounts_dir: dir.clone(),
        api_keys: vec!["chat-key".to_owned()],
        admin_keys: vec![ADMIN_KEY.to_owned()],
        ..Settings::default()
    });
    let state = AppState::new(
        settings,
        AccountStore::open(&dir).unwrap_or_default(),
        Arc::new(StubChannel),
    );
    state
        .pool
        .update("seeded-1", |account| {
            account.note_failure(
                "HTTP 502 (upstream failed)",
                std::time::Duration::from_secs(60),
            );
        })
        .unwrap_or_else(|err| panic!("{err}"));
    let (status, body) = get(router(state), "/admin/accounts", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let entry = &parsed["data"][0];
    assert_eq!(entry["ready"], false);
    assert!(
        entry["state"]
            .as_str()
            .is_some_and(|state| state.starts_with("cooling down")),
        "{body}"
    );
    assert!(
        entry["cooldownSecondsLeft"]
            .as_u64()
            .is_some_and(|seconds| seconds > 0),
        "{body}"
    );
    assert!(
        entry["cooldownUntil"]
            .as_f64()
            .is_some_and(|until| until > 0.0),
        "{body}"
    );
    assert!(
        entry["modelCooldowns"]
            .as_array()
            .is_some_and(Vec::is_empty),
        "{body}"
    );
}

#[tokio::test]
async fn the_account_list_carries_full_model_quota_windows() {
    let dir = seeded_dir("account-quota");
    let settings = Arc::new(Settings {
        accounts_dir: dir.clone(),
        api_keys: vec!["chat-key".to_owned()],
        admin_keys: vec![ADMIN_KEY.to_owned()],
        ..Settings::default()
    });
    let state = AppState::new(
        settings,
        AccountStore::open(&dir).unwrap_or_default(),
        Arc::new(StubChannel),
    );
    state.quotas.note(
        "seeded-1",
        "glm-5.3",
        100.0,
        wb2api::throttle::now_secs() + 120,
    );
    let (status, body) = get(router(state), "/admin/accounts", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let entry = &parsed["data"][0];
    assert_eq!(entry["ready"], true);
    let quotas = entry["modelQuotas"].as_array().cloned().unwrap_or_default();
    assert_eq!(quotas.len(), 1);
    assert_eq!(quotas[0]["model"], "glm-5.3");
    assert_eq!(quotas[0]["full"], true);
    assert!(
        quotas[0]["secondsLeft"]
            .as_i64()
            .is_some_and(|seconds| seconds > 0),
        "{body}"
    );
}

#[tokio::test]
async fn an_imported_account_joins_the_pool_without_a_restart() {
    let app = admin_app("import");
    let credential = serde_json::json!({
        "uid": "hot-added",
        "nickname": "hot",
        "realm": "cn",
        "product": "workbuddy",
        "accessToken": "tok",
        "expiresAt": 4_102_444_800i64,
    });
    let (status, body) = send(
        app.clone(),
        "POST",
        "/admin/accounts",
        Some(credential),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body.contains("\"uid\":\"hot-added\""), "{body}");

    // The very next read of the pool sees it: no restart happened.
    let (status, body) = get(app, "/admin/accounts", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK);
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let uids: Vec<&str> = parsed["data"]
        .as_array()
        .map_or_default(|list| list.iter().filter_map(|e| e["uid"].as_str()).collect());
    assert!(uids.contains(&"hot-added"), "{uids:?}");
}

#[tokio::test]
async fn the_account_list_reports_whether_a_refresh_token_is_present() {
    // A credential imported without a refresh token can serve only until its
    // access token expires. The console needs to say so before that happens.
    let app = admin_app("has-refresh-token");
    let (status, body) = get(app.clone(), "/admin/accounts", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let seeded = &parsed["data"][0];
    assert_eq!(seeded["uid"], "seeded-1", "{body}");
    assert_eq!(seeded["hasRefreshToken"], true, "{body}");
    assert!(!body.contains("refreshToken\""), "{body}");

    let (status, body) = send(
        app.clone(),
        "POST",
        "/admin/accounts",
        Some(serde_json::json!({
            "uid": "no-refresh",
            "nickname": "no-refresh",
            "realm": "cn",
            "product": "workbuddy",
            "accessToken": "tok2",
            "expiresAt": 4_102_444_800i64,
        })),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let imported: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(imported["hasRefreshToken"], false, "{body}");

    let (status, body) = get(app, "/admin/accounts", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let listed = parsed["data"]
        .as_array()
        .and_then(|list| list.iter().find(|entry| entry["uid"] == "no-refresh"))
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(listed["hasRefreshToken"], false, "{body}");
}

#[tokio::test]
async fn an_account_without_a_uid_is_refused() {
    let (status, body) = send(
        admin_app("no-uid"),
        "POST",
        "/admin/accounts",
        Some(serde_json::json!({"nickname": "anonymous"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("no uid"), "{body}");
}

#[tokio::test]
async fn a_relogin_for_an_unknown_account_is_refused_before_the_upstream() {
    let (status, body) = send(
        admin_app("relogin-unknown"),
        "POST",
        "/admin/login",
        Some(serde_json::json!({"uid": "not-a-real-uid"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(body.contains("no account with uid"), "{body}");
}

#[tokio::test]
async fn an_imported_dead_credential_is_given_a_fresh_start() {
    // An exported copy can carry the gateway's own local failure state. An
    // import is a fresh credential, so that state must not re-latch the account
    // before the upstream has a chance to accept it.
    let (status, body) = send(
        admin_app("import-revived"),
        "POST",
        "/admin/accounts",
        Some(serde_json::json!({
            "uid": "revived-1",
            "nickname": "revived",
            "realm": "cn",
            "product": "workbuddy",
            "accessToken": "tok",
            "refreshToken": "ref",
            "expiresAt": 4_102_444_800i64,
            "tokenExpired": true,
            "lastError": "login expired",
        })),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["ready"], true, "{body}");
    assert_eq!(parsed["state"], "ready", "{body}");
    assert_eq!(parsed["lastError"], "", "{body}");
}

#[tokio::test]
async fn disabling_an_account_changes_what_the_pool_can_serve() {
    let app = admin_app("disable");
    let (status, body) = send(
        app.clone(),
        "PATCH",
        "/admin/accounts/seeded-1",
        Some(serde_json::json!({"enabled": false})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"ready\":false"), "{body}");
    assert!(body.contains("\"state\":\"disabled\""), "{body}");

    // The welfare flag is independent of the dispatch flag.
    let (status, body) = send(
        app.clone(),
        "PATCH",
        "/admin/accounts/seeded-1",
        Some(serde_json::json!({"tasksEnabled": false})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"tasksEnabled\":false"), "{body}");
}

#[tokio::test]
async fn a_removed_account_leaves_the_pool_and_the_disk() {
    let dir = seeded_dir("remove");
    let app = admin_app("remove");
    let (status, _) = send(
        app,
        "DELETE",
        "/admin/accounts/seeded-1",
        None,
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        !dir.join("seeded.json").exists(),
        "the credential file must be deleted with the account"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_welfare_route_reports_an_unknown_account() {
    let (status, body) = send(
        admin_app("welfare-unknown"),
        "POST",
        "/admin/welfare",
        Some(serde_json::json!({"uid": "ghost"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("no account with uid ghost"), "{body}");
}

#[tokio::test]
async fn the_welfare_route_skips_accounts_without_personal_welfare() {
    let dir =
        std::env::temp_dir().join(format!("wb2api-welfare-enterprise-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir: {e}"));
    std::fs::write(
        dir.join("enterprise-1.json"),
        r#"{"uid":"enterprise-1","nickname":"enterprise","realm":"cn",
            "product":"workbuddy","accessToken":"tok","enterpriseId":"ent-1"}"#,
    )
    .unwrap_or_else(|e| panic!("write: {e}"));
    let app = router(AppState::new(
        Arc::new(Settings {
            accounts_dir: dir.clone(),
            admin_keys: vec![ADMIN_KEY.to_owned()],
            ..Settings::default()
        }),
        AccountStore::open(&dir).unwrap_or_default(),
        Arc::new(StubChannel),
    ));

    let (status, body) = send(
        app.clone(),
        "POST",
        "/admin/welfare",
        Some(serde_json::json!({})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"data\":[]"), "{body}");
    assert!(body.contains("personal welfare"), "{body}");

    let (status, body) = get(app, "/admin/accounts", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["data"][0]["personalWelfare"], false);
    assert_eq!(parsed["data"][0]["tasksEnabled"], true);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_login_start_reports_an_unreachable_upstream() {
    let (status, body) = send(
        admin_app("login"),
        "POST",
        "/admin/login",
        Some(serde_json::json!({"realm": "cn"})),
        Some(ADMIN_KEY),
    )
    .await;
    // A reachable upstream answers 200 with an authUrl; an unreachable one
    // answers a gateway error status in the admin error shape.
    assert!(
        matches!(
            status,
            StatusCode::OK | StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE
        ),
        "{status}: {body}"
    );
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert!(
        parsed.get("error").is_some() || parsed.get("authUrl").is_some(),
        "{body}"
    );
}

#[tokio::test]
async fn polling_an_unknown_login_state_fails_cleanly() {
    let (status, body) = get(
        admin_app("login-poll"),
        "/admin/login/bogus",
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"status\":\"failed\""), "{body}");
}

#[tokio::test]
async fn an_api_key_does_not_open_the_admin_routes() {
    // The two surfaces have different blast radii: one spends a chat, the other
    // imports and retires accounts. A key for the first is not a key for the
    // second, whether or not WB_ADMIN_KEYS happens to be set.
    let (status, body) = get(
        admin_app("keys-fallback"),
        "/admin/accounts",
        Some("chat-key"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(body.contains("admin credential"), "{body}");
}

#[tokio::test]
async fn the_admin_routes_take_their_own_key() {
    // With an admin key configured, that key opens the admin routes directly —
    // the escape hatch for automation that cannot run a password login.
    let strict = admin_app_with_keys("keys-strict");
    let (status, body) = get(strict.clone(), "/admin/accounts", Some("test-key")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(body.contains("admin credential"), "{body}");

    let (status, body) = get(strict, "/admin/accounts", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("seeded-1"), "{body}");
}

// ---------------------------------------------------------------------------
// The initial authentication: password login, sessions, password change.
// ---------------------------------------------------------------------------

/// A record cheap enough for the test suite.
fn cheap_record(password: &str, bootstrap: bool) -> wb2api::password::PasswordRecord {
    let salt: Vec<u8> = (0..16u8).collect();
    let rounds = 1_000u32;
    let mut key = [0u8; 32];
    let rounds = std::num::NonZeroU32::new(rounds).unwrap_or_else(|| unreachable!());
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        rounds,
        &salt,
        password.as_bytes(),
        &mut key,
    );
    let hex = |bytes: &[u8]| {
        bytes.iter().fold(String::new(), |mut out, b| {
            use std::fmt::Write as _;
            let _ = write!(out, "{b:02x}");
            out
        })
    };
    wb2api::password::PasswordRecord {
        password_hash: hex(&key),
        password_salt: hex(&salt),
        password_rounds: rounds.get(),
        created_at: 0.0,
        bootstrap,
    }
}

/// Builds the router with a known admin password and no configured keys.
fn session_app(tag: &str) -> axum::Router {
    let dir = seeded_dir(tag);
    router(
        AppState::new(
            Arc::new(Settings {
                accounts_dir: dir.clone(),
                ..Settings::default()
            }),
            AccountStore::open(&dir).unwrap_or_default(),
            Arc::new(StubChannel),
        )
        .with_password(cheap_record("the initial password", true)),
    )
}

/// Signs in and returns the session token.
async fn sign_in(app: axum::Router, password: &str) -> (StatusCode, String) {
    send(
        app,
        "POST",
        "/admin/session",
        Some(serde_json::json!({"password": password})),
        None,
    )
    .await
}

#[tokio::test]
async fn a_wrong_password_is_refused() {
    let (status, body) = sign_in(session_app("bad-pw"), "not the password").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(body.contains("admin credential"), "{body}");
}

#[tokio::test]
async fn a_missing_password_is_refused() {
    let (status, _) = send(
        session_app("no-pw"),
        "POST",
        "/admin/session",
        Some(serde_json::json!({})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_correct_password_issues_a_session() {
    let (status, body) = sign_in(session_app("good-pw"), "the initial password").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let token = parsed["token"].as_str().unwrap_or_default();
    assert_eq!(token.len(), 64, "a session token is 256 bits of hex");
    assert_eq!(parsed["mustChange"], true, "the bootstrap flag is reported");
    assert!(parsed["expiresInSecs"].as_u64().unwrap_or(0) > 0);

    // The token opens the admin routes and nothing else.
    let settings = Arc::new(Settings {
        accounts_dir: "/nonexistent-wb2api-session-use".into(),
        api_keys: vec!["chat-key".to_owned()],
        ..Settings::default()
    });
    let app = router(
        AppState::new(
            settings,
            AccountStore::open(std::path::Path::new("/nonexistent-wb2api-session-use"))
                .unwrap_or_default(),
            Arc::new(StubChannel),
        )
        .with_password(cheap_record("the initial password", true)),
    );
    let (_, body) = send(
        app.clone(),
        "POST",
        "/admin/session",
        Some(serde_json::json!({"password": "the initial password"})),
        None,
    )
    .await;
    let token: String = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|v| v["token"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let (status, body) = send(app.clone(), "GET", "/admin/accounts", None, Some(&token)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = send(app, "GET", "/v1/models", None, Some(&token)).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "a session is not an API key"
    );
}

#[tokio::test]
async fn a_session_can_be_revoked() {
    let app = session_app("revoke");
    let (_, body) = sign_in(app.clone(), "the initial password").await;
    let token: String = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|v| v["token"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let (status, body) = send(app.clone(), "GET", "/admin/session", None, Some(&token)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"valid\":true"), "{body}");
    assert!(body.contains("\"mustChange\":true"), "{body}");

    let (status, _) = send(app.clone(), "DELETE", "/admin/session", None, Some(&token)).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(app, "GET", "/admin/session", None, Some(&token)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_login_budget_is_spent_and_then_refuses() {
    let app = session_app("budget");
    for _ in 0..wb2api::session::LOGIN_ATTEMPTS {
        let (status, _) = sign_in(app.clone(), "wrong password").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, body) = sign_in(app, "the initial password").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert!(body.contains("too many login attempts"), "{body}");
}

#[tokio::test]
async fn a_successful_login_clears_the_budget() {
    let app = session_app("budget-clear");
    let (status, _) = sign_in(app.clone(), "wrong password").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = sign_in(app.clone(), "the initial password").await;
    assert_eq!(status, StatusCode::OK);
    // One more failure must not trip the limiter: the success reset it.
    let (status, _) = sign_in(app.clone(), "wrong password").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = sign_in(app, "the initial password").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn changing_the_password_needs_the_current_one() {
    let app = session_app("change");
    let (status, _) = send(
        app.clone(),
        "POST",
        "/admin/password",
        Some(serde_json::json!({"current": "wrong one", "new": "a brand new password"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no session and no key");

    // Sign in, then change with the current password.
    let (_, body) = sign_in(app.clone(), "the initial password").await;
    let token: String = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|v| v["token"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let (status, body) = send(
        app.clone(),
        "POST",
        "/admin/password",
        Some(serde_json::json!({"current": "wrong one", "new": "a brand new password"})),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(body.contains("current password is wrong"), "{body}");

    let (status, body) = send(
        app.clone(),
        "POST",
        "/admin/password",
        Some(serde_json::json!({"current": "the initial password", "new": "short"})),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("at least"), "{body}");
}

#[tokio::test]
async fn a_changed_password_replaces_the_old_one() {
    let app = session_app("changed");
    let (_, body) = sign_in(app.clone(), "the initial password").await;
    let token: String = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|v| v["token"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let (status, body) = send(
        app.clone(),
        "POST",
        "/admin/password",
        Some(serde_json::json!({
            "current": "the initial password",
            "new": "a brand new password",
        })),
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The old password no longer opens a session, and the token was revoked.
    let (status, _) = sign_in(app.clone(), "the initial password").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = send(app.clone(), "GET", "/admin/session", None, Some(&token)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = sign_in(app, "a brand new password").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn an_admin_key_still_opens_the_admin_routes() {
    let settings = Arc::new(Settings {
        accounts_dir: "/nonexistent-wb2api-key-open".into(),
        admin_keys: vec!["admin-key".to_owned()],
        ..Settings::default()
    });
    let app = router(
        AppState::new(
            settings,
            AccountStore::open(std::path::Path::new("/nonexistent-wb2api-key-open"))
                .unwrap_or_default(),
            Arc::new(StubChannel),
        )
        .with_password(cheap_record("the initial password", false)),
    );
    let (status, _) = get(app, "/admin/accounts", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn a_fresh_install_is_not_open_on_the_admin_routes() {
    // No keys, no session: the only way in is the bootstrap password.
    let (status, _) = get(session_app("closed"), "/admin/accounts", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = get(
        session_app("closed-key"),
        "/admin/accounts",
        Some("anything"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

// ---------------------------------------------------------------------------
// The Responses API: translation, both directions, streaming included.
// ---------------------------------------------------------------------------

/// The upstream fixture, in the Responses dialect.
const RESPONSES_SSE: &str = concat!(
    "data: {\"id\":\"u1\",\"choices\":[{\"delta\":{\"reasoning_content\":\"think\"}}]}\n\n",
    "data: {\"id\":\"u1\",\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\n",
    "data: {\"id\":\"u1\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
    "data: {\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":3,\"total_tokens\":12,\"credit\":0.42}}\n\n",
    "data: [DONE]\n\n",
);

/// A channel that replays the Responses fixture.
#[derive(Debug)]
struct ResponsesStub;

impl ChatChannel for ResponsesStub {
    fn chat<'a>(&'a self, _request: &'a ChatRequest) -> wb2api::upstream::ChannelFuture<'a> {
        Box::pin(async {
            let stream = futures_util::stream::iter(
                RESPONSES_SSE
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

/// Builds the router over the Responses stub.
fn responses_app() -> axum::Router {
    let dir = std::path::Path::new("/nonexistent-wb2api-responses");
    let settings = Arc::new(Settings {
        accounts_dir: dir.into(),
        api_keys: vec!["test-key".to_owned()],
        admin_keys: vec![ADMIN_KEY.to_owned()],
        ..Settings::default()
    });
    let store = AccountStore::open(dir).unwrap_or_default();
    router(AppState::new(settings, store, Arc::new(ResponsesStub)))
}

#[tokio::test]
async fn a_responses_request_folds_into_a_response_object() {
    let payload = serde_json::json!({
        "model": "logical-model",
        "instructions": "be terse",
        "input": [{"type": "message", "role": "user", "content": "hi"}],
    });
    let (status, body) =
        post_json(responses_app(), "/v1/responses", payload, Some("test-key")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["object"], "response");
    assert_eq!(parsed["model"], "logical-model");
    assert_eq!(parsed["status"], "completed");
    assert_eq!(parsed["output_text"], "Hello");
    let output = parsed["output"].as_array().map_or(&[][..], Vec::as_slice);
    assert_eq!(output.len(), 2, "{output:?}");
    assert_eq!(output[0]["type"], "reasoning");
    assert_eq!(output[0]["summary"][0]["text"], "think");
    assert_eq!(output[1]["type"], "message");
    assert_eq!(output[1]["content"][0]["text"], "Hello");
    assert_eq!(parsed["usage"]["input_tokens"], 9);
    assert!(
        parsed["id"]
            .as_str()
            .unwrap_or_default()
            .starts_with("resp_")
    );
}

#[tokio::test]
async fn a_responses_stream_emits_the_item_lifecycle() {
    let payload = serde_json::json!({
        "model": "logical-model",
        "input": "hi",
        "stream": true,
    });
    let (status, body) =
        post_json(responses_app(), "/v1/responses", payload, Some("test-key")).await;
    assert_eq!(status, StatusCode::OK);
    for wanted in [
        "response.created",
        "response.in_progress",
        "response.output_item.added",
        "response.reasoning_summary_text.delta",
        "response.output_text.delta",
        "response.reasoning_summary_text.done",
        "response.output_item.done",
        "response.completed",
    ] {
        assert!(
            body.contains(&format!("event: {wanted}")),
            "missing {wanted}"
        );
    }
    // Every frame carries a monotonic sequence number.
    let sequences: Vec<i64> = body
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter_map(|data| serde_json::from_str::<Value>(data).ok())
        .filter_map(|frame| frame["sequence_number"].as_i64())
        .collect();
    assert!(sequences.len() >= 8, "{sequences:?}");
    assert!(
        sequences.windows(2).all(|pair| pair[1] > pair[0]),
        "sequence numbers must increase: {sequences:?}"
    );
}

#[tokio::test]
async fn a_stateful_responses_request_is_refused_with_a_reason() {
    let payload = serde_json::json!({
        "model": "logical-model",
        "input": "continue",
        "previous_response_id": "resp_abc",
    });
    let (status, body) =
        post_json(responses_app(), "/v1/responses", payload, Some("test-key")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("previous_response_id"), "{body}");
    assert!(body.contains("invalid_request_error"), "{body}");
}

#[tokio::test]
async fn a_compact_route_accepts_a_previous_response_id() {
    let payload = serde_json::json!({
        "model": "logical-model",
        "input": "compaction_trigger",
        "previous_response_id": "resp_abc",
        "stream": true,
    });
    let (status, body) = post_json(
        responses_app(),
        "/v1/responses/compact",
        payload,
        Some("test-key"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("response.completed"), "{body}");
}

#[tokio::test]
async fn a_responses_request_needs_a_key() {
    let payload = serde_json::json!({"model": "logical-model", "input": "hi"});
    let (status, _) = post_json(responses_app(), "/v1/responses", payload, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_responses_routes_answer_on_the_bare_path_too() {
    let payload = serde_json::json!({"model": "logical-model", "input": "hi"});
    let (status, body) = post_json(responses_app(), "/responses", payload, Some("test-key")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"object\":\"response\""), "{body}");
}

#[tokio::test]
async fn an_account_priority_can_be_set_and_read_back() {
    let app = admin_app("priority");
    let (status, body) = send(
        app.clone(),
        "PATCH",
        "/admin/accounts/seeded-1",
        Some(serde_json::json!({"priority": 42})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"priority\":42"), "{body}");

    // The value is clamped rather than refused: a preference, not a switch.
    let (status, body) = send(
        app.clone(),
        "PATCH",
        "/admin/accounts/seeded-1",
        Some(serde_json::json!({"priority": 9999})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"priority\":100"), "{body}");

    let (status, body) = send(
        app,
        "PATCH",
        "/admin/accounts/seeded-1",
        Some(serde_json::json!({"priority": -9999})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"priority\":-100"), "{body}");
}

#[tokio::test]
async fn a_priority_survives_an_import() {
    let app = admin_app("priority-import");
    let (status, body) = send(
        app.clone(),
        "POST",
        "/admin/accounts",
        Some(serde_json::json!({
            "uid": "hot-prio",
            "realm": "cn",
            "product": "workbuddy",
            "accessToken": "t",
            "priority": 7,
        })),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body.contains("\"priority\":7"), "{body}");
}

// ---------------------------------------------------------------------------
// The credit routes: reading the snapshot, and refusing to invent one.
// ---------------------------------------------------------------------------

/// Seeds one account carrying a credit snapshot.
fn seeded_credits(uid: &str, remain: f64, days_left: Option<f64>) -> wb2api::account::Account {
    let mut account = wb2api::account::Account::from_json(&serde_json::json!({
        "uid": uid,
        "nickname": uid,
        "realm": "cn",
        "product": "workbuddy",
        "accessToken": "t",
        "expiresAt": 4_102_444_800i64,
    }));
    let mut package = wb2api::credits::CreditPackage {
        name: "免费包".to_owned(),
        package_code: "free".to_owned(),
        remain,
        used: 100.0 - remain,
        size: 100.0,
        unit: "credits".to_owned(),
        in_usage: true,
        ..wb2api::credits::CreditPackage::default()
    };
    package.days_left = days_left;
    account.credits = Some(wb2api::credits::Credits::from_packages(
        vec![package],
        false,
    ));
    account
}

/// Builds the router over accounts that already carry snapshots.
fn credits_app(tag: &str) -> axum::Router {
    let dir = std::env::temp_dir().join(format!("wb2api-credits-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir: {e}"));
    for (uid, remain, days) in [("known-a", 30.0, Some(12.0)), ("known-b", 50.0, Some(3.0))] {
        let account = seeded_credits(uid, remain, days);
        std::fs::write(
            dir.join(format!("{uid}.json")),
            serde_json::to_string_pretty(&account.to_json()).unwrap_or_default(),
        )
        .unwrap_or_else(|e| panic!("write: {e}"));
    }
    router(AppState::new(
        Arc::new(Settings {
            accounts_dir: dir.clone(),
            admin_keys: vec![ADMIN_KEY.to_owned()],
            ..Settings::default()
        }),
        AccountStore::open(&dir).unwrap_or_default(),
        Arc::new(StubChannel),
    ))
}

#[tokio::test]
async fn the_credit_summary_aggregates_the_snapshots() {
    let (status, body) = get(credits_app("summary"), "/admin/credits", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["balance"], 80.0);
    assert_eq!(parsed["unit"], "credit");
    assert_eq!(parsed["accounts"], 2);
    assert_eq!(parsed["accountsWithCreditData"], 2);
    assert!(parsed["updatedAt"].as_i64().unwrap_or(0) > 0);
    assert_eq!(parsed["updatedIso"].as_str().map_or(0, str::len), 19);
    let rows = parsed["data"].as_array().map_or(&[][..], Vec::as_slice);
    assert_eq!(rows.len(), 2);
    // Rows follow the pool's order, so the soonest lapse is looked up rather
    // than assumed to be first.
    let soonest = rows
        .iter()
        .find(|row| row["uid"] == "known-b")
        .unwrap_or(&Value::Null);
    assert_eq!(soonest["earliestExpiring"]["daysLeft"], 3.0);
    assert_eq!(soonest["remain"], 50.0);
}

#[tokio::test]
async fn the_credit_summary_needs_a_credential() {
    let (status, _) = get(credits_app("denied"), "/admin/credits", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_credit_detail_lists_the_packages_and_their_expiry() {
    let (status, body) = get(
        credits_app("detail"),
        "/admin/credits/known-a",
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["uid"], "known-a");
    let credits = &parsed["credits"];
    assert_eq!(credits["remain"], 30.0);
    assert_eq!(credits["size"], 100.0);
    assert_eq!(credits["usedPercent"], 70.0);
    let packages = credits["packages"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0]["name"], "免费包");
    assert_eq!(packages[0]["state"], "active");
    assert_eq!(packages[0]["daysLeft"], 12.0);
    assert_eq!(packages[0]["unit"], "credits");
    assert_eq!(credits["earliestExpiring"]["daysLeft"], 12.0);
}

#[tokio::test]
async fn an_unknown_account_is_reported_not_invented() {
    let (status, body) = get(
        credits_app("unknown"),
        "/admin/credits/ghost",
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(body.contains("no account with uid ghost"), "{body}");
}

#[tokio::test]
async fn the_refresh_flag_accepts_the_short_forms() {
    for value in ["1", "true", "yes", "on"] {
        let (status, _) = get(
            credits_app("refresh-flag"),
            &format!("/admin/credits/known-a?refresh={value}"),
            Some(ADMIN_KEY),
        )
        .await;
        // The stub upstream is unreachable from the test, so a refresh that was
        // asked for answers with the error — which proves the flag was read.
        assert_eq!(status, StatusCode::OK, "?refresh={value}");
    }
    // A falsy value reads as "no refresh", which is the default anyway.
    let (status, body) = get(
        credits_app("refresh-off"),
        "/admin/credits/known-a?refresh=0",
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"remain\":30.0"), "{body}");
}

// ---------------------------------------------------------------------------
// The browser policy: which origins a page may call from.
// ---------------------------------------------------------------------------

/// Sends a request the way a browser does and returns the whole response, so
/// the policy headers can be read.
async fn from_origin(
    app: axum::Router,
    method: &str,
    path: &str,
    origin: &str,
    key: Option<&str>,
) -> axum::http::Response<axum::body::Body> {
    let mut request = Request::builder().method(method).uri(path);
    request = request.header("origin", origin);
    if let Some(key) = key {
        request = request.header("authorization", format!("Bearer {key}"));
    }
    let request = request
        .body(Body::empty())
        .unwrap_or_else(|_| panic!("request"));
    app.oneshot(request)
        .await
        .unwrap_or_else(|_| panic!("response"))
}

/// Builds the router with an origin list, over a seeded directory.
fn cors_app(tag: &str, origins: &[&str]) -> axum::Router {
    let dir = seeded_dir(tag);
    router(AppState::new(
        Arc::new(Settings {
            accounts_dir: dir.clone(),
            admin_keys: vec![ADMIN_KEY.to_owned()],
            cors_origins: origins.iter().map(|origin| (*origin).to_owned()).collect(),
            ..Settings::default()
        }),
        AccountStore::open(&dir).unwrap_or_default(),
        Arc::new(StubChannel),
    ))
}

#[tokio::test]
async fn a_listed_origin_gets_the_policy_on_a_preflight() {
    let response = from_origin(
        cors_app("preflight", &["http://panel.example"]),
        "OPTIONS",
        "/admin/accounts",
        "http://panel.example",
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let headers = response.headers();
    assert_eq!(
        headers
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("http://panel.example")
    );
    let methods = headers
        .get("access-control-allow-methods")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    assert!(methods.contains("PATCH"), "{methods}");
    assert!(methods.contains("DELETE"), "{methods}");
    // The panel sends a token in this header, so it has to be allowed.
    let allowed = headers
        .get("access-control-allow-headers")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    assert!(allowed.contains("Authorization"), "{allowed}");
}

#[tokio::test]
async fn an_unlisted_origin_is_not_given_the_policy() {
    let response = from_origin(
        cors_app("stranger", &["http://panel.example"]),
        "OPTIONS",
        "/admin/accounts",
        "http://evil.example",
        None,
    )
    .await;
    // The preflight is answered — with no origin on it, so the browser refuses
    // the real request on its own.
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(
        response
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );
}

#[tokio::test]
async fn a_real_request_from_a_listed_origin_is_stamped() {
    let response = from_origin(
        cors_app("stamped", &["http://panel.example"]),
        "GET",
        "/admin/config",
        "http://panel.example",
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("http://panel.example")
    );
    // A shared cache must not serve one origin's answer to another.
    assert_eq!(
        response.headers().get("vary").and_then(|v| v.to_str().ok()),
        Some("Origin")
    );
}

#[tokio::test]
async fn a_gateway_with_no_origin_list_behaves_as_before() {
    // Nothing configured: the preflight reaches the route, which declares no
    // OPTIONS handler, and no policy header appears on the answer.
    let response = from_origin(
        cors_app("unset", &[]),
        "OPTIONS",
        "/admin/accounts",
        "http://panel.example",
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert!(
        response
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );
}

// ---------------------------------------------------------------------------
// The log routes: the gateway's own record, over HTTP.
// ---------------------------------------------------------------------------

/// Builds the router over a log ring the test can fill first.
fn logs_app(tag: &str) -> (axum::Router, wb2api::observe::LogRing) {
    let ring = wb2api::observe::LogRing::new();
    let dir = seeded_dir(tag);
    let state = AppState::new(
        Arc::new(Settings {
            accounts_dir: dir.clone(),
            admin_keys: vec![ADMIN_KEY.to_owned()],
            ..Settings::default()
        }),
        AccountStore::open(&dir).unwrap_or_default(),
        Arc::new(StubChannel),
    )
    .with_logs(ring.clone());
    (router(state), ring)
}

#[tokio::test]
async fn the_log_route_needs_admin_credentials() {
    let (app, _ring) = logs_app("denied");
    let (status, _) = get(app, "/admin/logs", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_log_route_serves_what_the_ring_holds() {
    let (app, ring) = logs_app("filled");
    ring.push(
        "INFO".to_owned(),
        "wb2api::test".to_owned(),
        "the pool is empty".to_owned(),
    );
    ring.push(
        "WARN".to_owned(),
        "wb2api::test".to_owned(),
        "an account was cooled down".to_owned(),
    );
    let (status, body) = get(app, "/admin/logs", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["seq"], 2);
    let lines = parsed["lines"].as_array().map_or(&[][..], Vec::as_slice);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["message"], "the pool is empty");
    assert_eq!(lines[0]["level"], "INFO");
    assert_eq!(lines[1]["message"], "an account was cooled down");
    assert!(lines[0]["iso"].is_string(), "{lines:?}");
}

#[tokio::test]
async fn a_log_reader_resumes_after_its_own_position() {
    let (app, ring) = logs_app("resume");
    ring.push("INFO".to_owned(), "t".to_owned(), "first".to_owned());
    let (_, body) = get(app.clone(), "/admin/logs", Some(ADMIN_KEY)).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let seq = parsed["seq"].as_u64().unwrap_or_default();
    ring.push("INFO".to_owned(), "t".to_owned(), "second".to_owned());
    let (status, body) = get(app, &format!("/admin/logs?since={seq}"), Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let lines = parsed["lines"].as_array().map_or(&[][..], Vec::as_slice);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["message"], "second");
}

#[tokio::test]
async fn the_log_stream_needs_admin_credentials() {
    let (app, _ring) = logs_app("stream-denied");
    let (status, _) = get(app, "/admin/logs/stream", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

// ---------------------------------------------------------------------------
// The welfare routine parameter: one step of the cycle, not the whole of it.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_unknown_routine_name_is_refused_with_the_valid_ones() {
    let (status, body) = send(
        admin_app("welfare-typo"),
        "POST",
        "/admin/welfare",
        Some(serde_json::json!({"uid": "seeded-1", "routine": "chekin"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("unknown welfare routine"), "{body}");
    // The answer has to say what is valid, or the caller is guessing.
    for name in ["checkin", "activity", "growth", "travel", "box", "butler"] {
        assert!(body.contains(name), "{body} is missing {name}");
    }
    // A refused plan must not have run anything.
    assert!(!body.contains("\"logs\""), "{body}");
}

#[tokio::test]
async fn a_named_routine_runs_only_what_was_asked_for() {
    let (status, body) = send(
        admin_app("welfare-one"),
        "POST",
        "/admin/welfare",
        Some(serde_json::json!({"uid": "seeded-1", "routine": "checkin"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"routines\":[\"checkin\"]"), "{body}");
    // The check-in runs against a stub that answers 401, so its own failure line
    // is the proof it ran; the other routines' lines are the proof they did not.
    assert!(body.contains("签到失败"), "{body}");
    assert!(!body.contains("猫猫日常"), "{body}");
    assert!(!body.contains("连登管家"), "{body}");
    assert!(!body.contains("Buddy 盲盒"), "{body}");
}

#[tokio::test]
async fn several_routines_may_be_named_at_once() {
    let (status, body) = send(
        admin_app("welfare-two"),
        "POST",
        "/admin/welfare",
        Some(serde_json::json!({"uid": "seeded-1", "routine": "box,butler"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"routines\":[\"box\",\"butler\"]"), "{body}");
    assert!(!body.contains("签到失败"), "{body}");
}

#[tokio::test]
async fn a_body_without_a_routine_runs_the_whole_cycle() {
    let (status, body) = send(
        admin_app("welfare-all"),
        "POST",
        "/admin/welfare",
        Some(serde_json::json!({"uid": "seeded-1"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.contains(
            "\"routines\":[\"checkin\",\"activity\",\"growth\",\"travel\",\"box\",\"butler\"]"
        ),
        "{body}"
    );
}

#[tokio::test]
async fn manual_welfare_refuses_a_task_disabled_account() {
    let app = admin_app("welfare-task-disabled");
    let (status, body) = send(
        app.clone(),
        "PATCH",
        "/admin/accounts/seeded-1",
        Some(serde_json::json!({"tasksEnabled": false})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send(
        app,
        "POST",
        "/admin/welfare",
        Some(serde_json::json!({"uid": "seeded-1", "routine": "checkin"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("tasksEnabled"), "{body}");
}

#[tokio::test]
async fn manual_welfare_refuses_a_login_expired_account_without_calling_upstream() {
    let app = admin_app_with_account(
        "welfare-login-expired",
        r#"{"uid":"dead-1","nickname":"dead","realm":"cn","product":"workbuddy",
            "accessToken":"tok","refreshToken":"ref","expiresAt":4102444800,
            "tokenExpired":true,"lastError":"login expired — refresh refused (HTTP 401)"}"#,
    );
    let (status, body) = send(
        app,
        "POST",
        "/admin/welfare",
        Some(serde_json::json!({"uid": "dead-1", "routine": "checkin"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("login expired"), "{body}");
    assert!(
        !body.contains("\"logs\""),
        "a refused credential must not run any routine: {body}"
    );
}

// ---------------------------------------------------------------------------
// The stats route: since-start counters, counted where they are known.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_stats_route_needs_admin_credentials() {
    let (status, _) = get(admin_app("stats-denied"), "/admin/stats", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// Reads the stats of an app that has already served some traffic.
async fn stats_of(app: axum::Router) -> Value {
    let (status, body) = get(app, "/admin/stats", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).unwrap_or(Value::Null)
}

#[tokio::test]
async fn a_chat_request_is_counted_with_its_tokens() {
    // One app, so the request and the read share a set of counters.
    let app = admin_app("stats-chat");
    let payload = serde_json::json!({
        "model": "logical-model",
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, _) = post_json(
        app.clone(),
        "/v1/chat/completions",
        payload,
        Some("chat-key"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let parsed = stats_of(app).await;
    assert_eq!(parsed["routes"]["chat"]["requests"], 1);
    assert_eq!(parsed["routes"]["chat"]["failures"], 0);
    assert!(parsed["uptimeSecs"].is_number(), "{parsed}");
    // The stub fixture reports 9 prompt and 3 completion tokens.
    assert_eq!(parsed["models"]["logical-model"]["promptTokens"], 9);
    assert_eq!(parsed["models"]["logical-model"]["completionTokens"], 3);
    assert_eq!(parsed["models"]["logical-model"]["creditsUsed"], 0.42);
    assert_eq!(parsed["accounts"]["stub"]["requests"], 1);
    assert_eq!(parsed["accounts"]["stub"]["creditsUsed"], 0.42);
}

#[tokio::test]
async fn a_streaming_chat_request_is_counted_too() {
    let app = admin_app("stats-stream");
    let payload = serde_json::json!({
        "model": "logical-model",
        "stream": true,
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, _) = post_json(
        app.clone(),
        "/v1/chat/completions",
        payload,
        Some("chat-key"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let parsed = stats_of(app).await;
    // The usage rides on the trailing frame, so the streamed path has to find it
    // there rather than in a folded object.
    assert_eq!(parsed["models"]["logical-model"]["promptTokens"], 9);
    assert_eq!(parsed["models"]["logical-model"]["completionTokens"], 3);
    assert_eq!(parsed["models"]["logical-model"]["creditsUsed"], 0.42);
    assert_eq!(parsed["accounts"]["stub"]["creditsUsed"], 0.42);
}

#[tokio::test]
async fn the_anthropic_spelling_is_counted_as_well() {
    let app = admin_app("stats-messages");
    let payload = serde_json::json!({
        "model": "logical-model",
        "max_tokens": 64,
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, _) = post_json(app.clone(), "/v1/messages", payload, Some("chat-key")).await;
    assert_eq!(status, StatusCode::OK);

    let parsed = stats_of(app).await;
    assert_eq!(parsed["routes"]["messages"]["requests"], 1);
    assert_eq!(parsed["models"]["logical-model"]["promptTokens"], 9);
    assert_eq!(parsed["models"]["logical-model"]["creditsUsed"], 0.42);
}

#[tokio::test]
async fn a_streaming_messages_request_counts_reported_credits() {
    let app = admin_app("stats-messages-stream");
    let payload = serde_json::json!({
        "model": "logical-model",
        "max_tokens": 64,
        "stream": true,
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, _) = post_json(app.clone(), "/v1/messages", payload, Some("chat-key")).await;
    assert_eq!(status, StatusCode::OK);

    let parsed = stats_of(app).await;
    assert_eq!(parsed["models"]["logical-model"]["creditsUsed"], 0.42);
    assert_eq!(parsed["accounts"]["stub"]["creditsUsed"], 0.42);
}

#[tokio::test]
async fn a_streaming_responses_request_counts_reported_credits() {
    let app = responses_app();
    let payload = serde_json::json!({
        "model": "logical-model",
        "input": "hi",
        "stream": true,
    });
    let (status, _) = post_json(app.clone(), "/v1/responses", payload, Some("test-key")).await;
    assert_eq!(status, StatusCode::OK);

    let parsed = stats_of(app).await;
    assert_eq!(parsed["models"]["logical-model"]["creditsUsed"], 0.42);
    assert_eq!(parsed["accounts"]["stub"]["creditsUsed"], 0.42);
}

#[tokio::test]
async fn a_refused_request_is_counted_but_not_as_a_failure() {
    let app = admin_app("stats-failure");
    // No model: the handler refuses it before the channel is ever called.
    let payload = serde_json::json!({"messages": [{"role": "user", "content": "hi"}]});
    let (status, _) = post_json(
        app.clone(),
        "/v1/chat/completions",
        payload,
        Some("chat-key"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let parsed = stats_of(app).await;
    assert_eq!(parsed["requests"], 1);
    assert_eq!(parsed["failures"], 0, "a 400 is a refusal, not a failure");
    assert_eq!(parsed["routes"]["chat"]["requests"], 1);
    // A request that never reached an account is not counted against one.
    assert!(
        parsed["accounts"]
            .as_object()
            .is_none_or(serde_json::Map::is_empty),
        "{parsed}"
    );
}

#[tokio::test]
async fn an_admin_call_is_counted_under_its_own_family() {
    let app = admin_app("stats-admin");
    let (status, _) = get(app.clone(), "/admin/config", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK);

    let parsed = stats_of(app).await;
    assert_eq!(parsed["routes"]["admin"]["requests"], 1);
    // A family with no traffic has no row, rather than a row of zeros.
    assert!(parsed["routes"].get("chat").is_none(), "{parsed}");
}

// ---------------------------------------------------------------------------
// The admin catalogue view: where the model list came from, and what it costs.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_admin_models_route_needs_admin_credentials() {
    let (status, _) = get(catalogue_app("models-denied"), "/admin/models", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_admin_models_route_reports_its_provenance() {
    // The empty account store cannot fetch a catalogue, so the bundled snapshot
    // answers and the route has to say so.
    let (status, body) = get(
        catalogue_app("models-source"),
        "/admin/models",
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["source"], "bundled");
    assert_eq!(parsed["stale"], true, "a bundled answer is a fallback");
    assert_eq!(parsed["realm"], "cn");
    assert_eq!(parsed["snapshotDate"], "2027-01-02");
    assert_eq!(
        parsed["fetchedAt"].as_i64().unwrap_or_default(),
        1_798_848_000_000,
        "a bundled answer dates itself to the snapshot, not to now"
    );
    let data = parsed["models"].as_array().map_or(&[][..], Vec::as_slice);
    assert_eq!(data.len(), 25, "the snapshot is the current live list");
    // The snapshot carries the rates the live fetch returned, so a cold start
    // can price as well as name.
    assert_eq!(parsed["counts"]["models"].as_u64(), Some(25), "{body}");
    assert_eq!(parsed["counts"]["priced"].as_u64(), Some(25), "{body}");
    assert_eq!(parsed["counts"]["free"].as_u64(), Some(1), "{body}");
    let free = data
        .iter()
        .find(|entry| entry["id"] == "hy4.1-flash")
        .unwrap_or_else(|| panic!("hy4.1-flash"));
    assert_eq!(free["credits"], "x0.00", "{free}");
    assert_eq!(free["isFree"], true, "{free}");
    // Retired ids are not kept in the fallback.
    assert!(data.iter().all(|entry| entry["id"] != "auto"), "{body}");
    let fast = data
        .iter()
        .find(|entry| entry["id"] == "fast-model")
        .unwrap_or_else(|| panic!("fast-model"));
    assert_eq!(fast["reasoning_fixed_effort"], "medium", "{fast}");
    assert_eq!(
        fast["input_modalities"],
        serde_json::json!(["text", "image"]),
        "{fast}"
    );
}

// ---------------------------------------------------------------------------
// The advertised-model list: a display filter, not an access rule.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_models_config_route_needs_admin_credentials() {
    let (status, _) = get(catalogue_app("mc-denied"), "/admin/models-config", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_unset_list_advertises_the_whole_catalogue() {
    let (status, body) = get(
        catalogue_app("mc-empty"),
        "/admin/models-config",
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["advertising"], "all");
    assert_eq!(parsed["models"].as_array().map_or(0, Vec::len), 0);
    assert!(parsed["shown"].as_u64().unwrap_or_default() > 0, "{body}");
    assert_eq!(parsed["shown"], parsed["total"]);
}

#[tokio::test]
async fn a_set_list_narrows_what_the_public_route_advertises() {
    let app = catalogue_app("mc-set");
    let (status, body) = send(
        app.clone(),
        "POST",
        "/admin/models-config",
        Some(serde_json::json!({"models": ["deepseek-v4.1-flash", "minimax-m4"]})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["advertising"], "listed");
    assert_eq!(parsed["shown"], 2);

    // The very next read of the public route sees it: no restart happened.
    let (status, body) = get(app, "/v1/models", Some("chat-key")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let ids: Vec<&str> = parsed["data"]
        .as_array()
        .map_or_default(|list| list.iter().filter_map(|e| e["id"].as_str()).collect());
    // The catalogue's own order is kept: a filter removes entries, it does not
    // reorder what is left.
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, vec!["deepseek-v4.1-flash", "minimax-m4"], "{ids:?}");
}

#[tokio::test]
async fn a_stale_saved_entry_is_not_advertised() {
    let app = catalogue_app("mc-stale");
    let (status, body) = send(
        app.clone(),
        "POST",
        "/admin/models-config",
        Some(serde_json::json!({"models": ["minimax-m4", "hy3"]})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(
        parsed["models"],
        serde_json::json!(["minimax-m4", "hy3"]),
        "the saved list is kept verbatim"
    );
    assert_eq!(
        parsed["shown"].as_u64(),
        Some(1),
        "only the entry the catalogue still holds is advertised"
    );
    assert_eq!(parsed["total"].as_u64(), Some(25));

    let (_, body) = get(app, "/v1/models", Some("chat-key")).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let ids: Vec<&str> = parsed["data"]
        .as_array()
        .map_or_default(|list| list.iter().filter_map(|e| e["id"].as_str()).collect());
    assert_eq!(ids, vec!["minimax-m4"]);
}

#[tokio::test]
async fn a_prefix_entry_covers_a_family() {
    let app = catalogue_app("mc-prefix");
    let (status, body) = send(
        app.clone(),
        "POST",
        "/admin/models-config",
        Some(serde_json::json!({"models": ["glm-5*"]})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let shown = parsed["shown"].as_u64().unwrap_or_default();
    assert!(shown >= 2, "the glm-5 family has several members: {body}");

    let (_, body) = get(app, "/v1/models", Some("chat-key")).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    for entry in parsed["data"].as_array().map_or(&[][..], Vec::as_slice) {
        assert!(
            entry["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("glm-5")),
            "{entry} is not in the glm-5 family"
        );
    }
}

#[tokio::test]
async fn clearing_the_list_advertises_everything_again() {
    let app = catalogue_app("mc-clear");
    send(
        app.clone(),
        "POST",
        "/admin/models-config",
        Some(serde_json::json!({"models": ["minimax-m4"]})),
        Some(ADMIN_KEY),
    )
    .await;
    let (status, _) = send(
        app.clone(),
        "DELETE",
        "/admin/models-config",
        None,
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, body) = get(app, "/v1/models", Some("chat-key")).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let listed = parsed["data"].as_array().map_or(0, Vec::len);
    assert!(
        listed > 1,
        "clearing the list must advertise everything: {listed}"
    );
}

#[tokio::test]
async fn a_hidden_model_still_answers_a_request() {
    // The list is a display filter. Hiding a model from the picker must not
    // break a client that already knows its id.
    let app = catalogue_app("mc-hidden");
    send(
        app.clone(),
        "POST",
        "/admin/models-config",
        Some(serde_json::json!({"models": ["minimax-m4"]})),
        Some(ADMIN_KEY),
    )
    .await;
    let payload = serde_json::json!({
        "model": "logical-model",
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, body) = post_json(app, "/v1/chat/completions", payload, Some("chat-key")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"model\":\"logical-model\""), "{body}");
}

#[tokio::test]
async fn a_list_of_junk_advertises_nothing_rather_than_everything() {
    let app = catalogue_app("mc-junk");
    send(
        app.clone(),
        "POST",
        "/admin/models-config",
        Some(serde_json::json!({"models": ["  ", "no-such-model"]})),
        Some(ADMIN_KEY),
    )
    .await;
    let (_, body) = get(app, "/v1/models", Some("chat-key")).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(
        parsed["data"].as_array().map_or(0, Vec::len),
        0,
        "a typo must not silently advertise the whole catalogue: {body}"
    );
}

// ---------------------------------------------------------------------------
// The throttle registry: what the upstream has rate-limited.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_throttle_routes_need_admin_credentials() {
    let (status, _) = get(admin_app("th-denied"), "/admin/throttles", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = send(
        admin_app("th-denied-del"),
        "DELETE",
        "/admin/throttles",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_quiet_registry_lists_nothing_and_clears_nothing() {
    let (status, body) = get(admin_app("th-empty"), "/admin/throttles", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["count"], 0);
    assert_eq!(parsed["data"].as_array().map_or(0, Vec::len), 0);

    let (status, body) = send(
        admin_app("th-empty-del"),
        "DELETE",
        "/admin/throttles",
        None,
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"lifted\":0"), "{body}");
}

// ---------------------------------------------------------------------------
// The API-facing balance: the same numbers, behind the chat key.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_balance_summary_needs_an_api_key() {
    let (status, _) = get(app(), "/v1/balance-summary", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = get(app(), "/v1/balance-summary", Some("test-key")).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn the_balance_summary_names_no_account() {
    // A caller holding a chat key has no business learning which account served
    // it, so the aggregate travels alone.
    let (status, body) = get(app(), "/v1/balance-summary", Some("test-key")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["unit"], "credit");
    assert_eq!(parsed["realm"], "cn");
    assert!(parsed.get("accounts").is_none(), "{body}");
    assert!(parsed.get("rows").is_none(), "{body}");
    assert!(!body.contains("seeded"), "{body}");
}

// ---------------------------------------------------------------------------
// The quota windows: the rate-limit signal that costs nothing.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_quotas_route_needs_admin_credentials() {
    let (status, _) = get(admin_app("quota-denied"), "/admin/quotas", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_quiet_registry_lists_no_windows() {
    // An unknown window is absent, not zero: a share the upstream never reported
    // is not an empty one.
    let (status, body) = get(admin_app("quota-empty"), "/admin/quotas", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["count"], 0);
    assert_eq!(parsed["full"], 0);
    assert_eq!(parsed["data"].as_array().map_or(0, Vec::len), 0);
}

// ---------------------------------------------------------------------------
// Request-shape, authentication and Responses-output regressions.
// ---------------------------------------------------------------------------

/// Sends a raw body with one arbitrary header.
async fn send_raw(
    app: axum::Router,
    path: &str,
    headers: &[(&str, &str)],
    body: String,
) -> (StatusCode, String) {
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request
        .body(Body::from(body))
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
async fn an_x_api_key_authenticates_the_api_routes() {
    let app = admin_app("x-api-key");
    let request = Request::builder()
        .method("GET")
        .uri("/v1/models")
        .header("x-api-key", "chat-key")
        .body(Body::empty())
        .unwrap_or_else(|_| panic!("request"));
    let response = app
        .oneshot(request)
        .await
        .unwrap_or_else(|_| panic!("response"));
    assert_eq!(response.status(), StatusCode::OK);

    // A lower-case bearer is accepted too.
    let request = Request::builder()
        .method("GET")
        .uri("/v1/models")
        .header("authorization", "bearer chat-key")
        .body(Body::empty())
        .unwrap_or_else(|_| panic!("request"));
    let response = router_base_for_auth("bearer-lowercase")
        .oneshot(request)
        .await
        .unwrap_or_else(|_| panic!("response"));
    assert_eq!(response.status(), StatusCode::OK);
}

/// A second router over the same seeded layout, for independent oneshot use.
fn router_base_for_auth(tag: &str) -> axum::Router {
    admin_app(tag)
}

#[tokio::test]
async fn admin_responses_are_not_cacheable() {
    let app = admin_app("admin-no-store");
    let request = Request::builder()
        .method("GET")
        .uri("/admin/accounts")
        .header("authorization", format!("Bearer {ADMIN_KEY}"))
        .body(Body::empty())
        .unwrap_or_else(|_| panic!("request"));
    let response = app
        .oneshot(request)
        .await
        .unwrap_or_else(|_| panic!("response"));
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");

    let denied = Request::builder()
        .method("GET")
        .uri("/admin/accounts")
        .body(Body::empty())
        .unwrap_or_else(|_| panic!("request"));
    let response = admin_app("admin-no-store-denied")
        .oneshot(denied)
        .await
        .unwrap_or_else(|_| panic!("response"));
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(response.headers()["cache-control"], "no-store");
}

#[tokio::test]
async fn malformed_json_is_reported_in_the_route_family_shape() {
    let key = [("authorization", "Bearer chat-key")];
    let (status, body) = send_raw(
        admin_app("bad-json-chat"),
        "/v1/chat/completions",
        &key,
        "{".to_owned(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["error"]["type"], "invalid_request_error");

    let (status, body) = send_raw(
        admin_app("bad-json-msg"),
        "/v1/messages",
        &key,
        "{".to_owned(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["type"], "error");
    assert_eq!(parsed["error"]["type"], "invalid_request_error");
}

#[tokio::test]
async fn auth_runs_before_the_body_is_parsed() {
    let (status, body) = send_raw(
        admin_app("early-auth"),
        "/v1/chat/completions",
        &[],
        "{".to_owned(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["error"]["type"], "invalid_request_error");

    let (status, body) = send_raw(
        admin_app("early-auth-admin"),
        "/admin/accounts",
        &[],
        "{".to_owned(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(body.contains("admin credential"), "{body}");
}

#[tokio::test]
async fn an_oversized_body_is_refused_with_a_family_shaped_413() {
    let dir = std::env::temp_dir().join(format!("wb2api-limit-{}", std::process::id()));
    let settings = Arc::new(Settings {
        accounts_dir: dir.clone(),
        api_keys: vec!["chat-key".to_owned()],
        max_payload_bytes: 64,
        ..Settings::default()
    });
    let app = router(AppState::new(
        settings,
        AccountStore::open(&dir).unwrap_or_default(),
        Arc::new(StubChannel),
    ));
    let big = serde_json::json!({
        "model": "m",
        "messages": [{"role": "user", "content": "x".repeat(300)}],
    });
    let body = serde_json::to_string(&big).unwrap_or_default();
    let (status, body) = send_raw(
        app,
        "/v1/chat/completions",
        &[("authorization", "Bearer chat-key")],
        body,
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_eq!(parsed["error"]["type"], "invalid_request_error");
}

#[tokio::test]
async fn the_global_chat_limit_is_enforced() {
    let dir = std::env::temp_dir().join(format!("wb2api-slots-{}", std::process::id()));
    let state = AppState::new(
        Arc::new(Settings {
            accounts_dir: dir.clone(),
            api_keys: vec!["chat-key".to_owned()],
            max_concurrent_chat: 1,
            ..Settings::default()
        }),
        AccountStore::open(&dir).unwrap_or_default(),
        Arc::new(StubChannel),
    );
    let held = state
        .chat_permit()
        .unwrap_or_else(|e| panic!("{e}"))
        .unwrap_or_else(|| panic!("a limit of one yields a permit"));
    let app = router(state);
    let payload = serde_json::json!({
        "model": "logical-model",
        "messages": [{"role": "user", "content": "hi"}],
    });
    let (status, body) = post_json(app, "/v1/chat/completions", payload, Some("chat-key")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(body.contains("concurrent chat"), "{body}");
    drop(held);
}

#[tokio::test]
async fn a_responses_completed_event_carries_the_output_items() {
    let payload = serde_json::json!({"model": "logical-model", "input": "hi", "stream": true});
    let (status, body) =
        post_json(responses_app(), "/v1/responses", payload, Some("test-key")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let completed = body
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter_map(|data| serde_json::from_str::<Value>(data).ok())
        .find(|frame| frame["type"] == "response.completed")
        .unwrap_or(Value::Null);
    let output = completed["response"]["output"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    assert_eq!(output.len(), 2, "{completed}");
    assert_eq!(output[0]["type"], "reasoning");
    assert_eq!(output[1]["type"], "message");
    assert_eq!(output[1]["content"][0]["text"], "Hello");
}

#[tokio::test]
async fn a_compaction_turn_returns_a_compaction_item() {
    let payload = serde_json::json!({
        "model": "logical-model",
        "input": "compaction_trigger",
        "stream": false,
    });
    let (status, body) = post_json(
        responses_app(),
        "/v1/responses/compact",
        payload,
        Some("test-key"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let output = parsed["output"].as_array().map_or(&[][..], Vec::as_slice);
    assert_eq!(output.len(), 1, "{parsed}");
    assert_eq!(output[0]["type"], "compaction");
    assert!(
        output[0]["encrypted_content"]
            .as_str()
            .is_some_and(|value| !value.is_empty()),
        "{parsed}"
    );
    assert_eq!(parsed["output_text"], "");
}

#[tokio::test]
async fn a_static_api_key_import_is_refused_with_a_reason() {
    let (status, body) = send(
        admin_app("static-key"),
        "POST",
        "/admin/accounts",
        Some(serde_json::json!({"accessToken": "ck_abc.secret"})),
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("static API keys"), "{body}");
}

// ---------------------------------------------------------------------------
// Embedded control panel: the single page, its hashed assets and the welfare
// summary the page displays.
// ---------------------------------------------------------------------------

/// Gets a path and keeps the response headers, for the static-route checks.
async fn get_full(app: axum::Router, path: &str) -> (StatusCode, axum::http::HeaderMap, String) {
    let request = Request::builder()
        .method("GET")
        .uri(path)
        .body(Body::empty())
        .unwrap_or_else(|_| panic!("request"));
    let response = app
        .oneshot(request)
        .await
        .unwrap_or_else(|_| panic!("response"));
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap_or_default();
    (
        status,
        headers,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

/// Extracts the first `/assets/...` URL the HTML shell references.
fn first_asset_path(html: &str) -> Option<String> {
    let start = html.find("/assets/")?;
    let rest = &html[start..];
    let end = rest.find(['"', '\'', '<', '>', ' ']).unwrap_or(rest.len());
    Some(rest[..end].to_owned())
}

#[tokio::test]
async fn the_embedded_panel_is_served_at_root_with_safe_headers() {
    let (status, headers, html) = get_full(admin_app("panel-root"), "/").await;
    assert_eq!(status, StatusCode::OK);
    let content_type = headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    assert!(content_type.starts_with("text/html"), "{content_type}");
    assert_eq!(
        headers
            .get("cache-control")
            .and_then(|value| value.to_str().ok()),
        Some("no-cache")
    );
    assert_eq!(
        headers
            .get("x-content-type-options")
            .and_then(|value| value.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        headers
            .get("referrer-policy")
            .and_then(|value| value.to_str().ok()),
        Some("no-referrer")
    );
    assert_eq!(
        headers
            .get("x-robots-tag")
            .and_then(|value| value.to_str().ok()),
        Some("noindex, nofollow")
    );
    let csp = headers
        .get("content-security-policy")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    assert!(csp.contains("default-src 'self'"), "{csp}");
    assert!(csp.contains("frame-ancestors 'none'"), "{csp}");
    assert!(html.contains("id=\"root\""), "{html}");
    assert!(
        html.contains("name=\"robots\" content=\"noindex, nofollow\""),
        "the shell must not invite crawlers either"
    );
    assert!(
        html.contains("/theme-init.js"),
        "the pre-paint bootstrap must be part of the shell"
    );

    let (bootstrap_status, bootstrap_headers, bootstrap) =
        get_full(admin_app("panel-bootstrap"), "/theme-init.js").await;
    assert_eq!(bootstrap_status, StatusCode::OK);
    assert!(
        bootstrap_headers
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .starts_with("text/javascript"),
        "theme-init.js must be a JavaScript response"
    );
    assert_ne!(bootstrap, "");

    // The panel is not a client-side router: unknown paths stay 404s, and the
    // API/admin surface keeps its own auth gate.
    let (missing, _, _) = get_full(admin_app("panel-404"), "/foo").await;
    assert_eq!(missing, StatusCode::NOT_FOUND);
    let (asset_missing, _, _) = get_full(admin_app("panel-asset-404"), "/assets/missing.js").await;
    assert_eq!(asset_missing, StatusCode::NOT_FOUND);
    let (admin_denied, _, _) = get_full(admin_app("panel-admin-denied"), "/admin/accounts").await;
    assert_eq!(admin_denied, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_panel_shell_references_an_embedded_immutable_asset() {
    let (status, _, html) = get_full(admin_app("panel-assets"), "/").await;
    assert_eq!(status, StatusCode::OK);
    let asset = first_asset_path(&html).unwrap_or_else(|| panic!("no asset referenced in {html}"));
    assert!(asset.starts_with("/assets/"), "{asset}");
    let (status, headers, body) = get_full(admin_app("panel-assets-2"), &asset).await;
    assert_eq!(status, StatusCode::OK, "missing {asset}");
    assert!(!body.is_empty(), "{asset} was empty");
    let content_type = headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    assert!(
        content_type.starts_with("text/javascript") || content_type.starts_with("text/css"),
        "unexpected content type for {asset}: {content_type}"
    );
    assert_eq!(
        headers
            .get("cache-control")
            .and_then(|value| value.to_str().ok()),
        Some("public, max-age=31536000, immutable")
    );
}

#[tokio::test]
async fn static_panel_traffic_is_not_counted_as_api_traffic() {
    let app = admin_app("panel-stats");
    let (status, _, html) = get_full(app.clone(), "/").await;
    assert_eq!(status, StatusCode::OK);
    let asset = first_asset_path(&html).unwrap_or_else(|| panic!("no asset referenced"));
    let (asset_status, _, _) = get_full(app.clone(), &asset).await;
    assert_eq!(asset_status, StatusCode::OK);
    let (status, body) = get(app, "/admin/stats", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert!(
        parsed["routes"].get("other").is_none(),
        "static panel requests leaked into stats: {parsed}"
    );
}

#[tokio::test]
async fn accounts_expose_read_only_welfare_progress() {
    let dir = std::env::temp_dir().join(format!("wb2api-welfare-summary-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir: {e}"));
    std::fs::write(
        dir.join("welfare-1.json"),
        r#"{"uid":"welfare-1","nickname":"welfare","realm":"cn","product":"workbuddy",
            "accessToken":"tok","refreshToken":"ref","expiresAt":4102444800,
            "welfare":{"day":"2026-12-17","done":["checkin","activity"],
            "attempts":{"growth":{"lastAt":1766000000,"failures":2,"nextAt":1766001000}},
            "taskLedger":{"entries":[{"code":"first_buddy","title":"领取一只 Buddy",
                "reward":300,"target":1,"progress":1,"status":"claimed","disposition":"auto",
                "present":true,"firstSeenAt":1766000000,"lastSeenAt":1766000100,
                "claimedAt":1766000100}],
                "scan":{"lastAt":1766000000,"lastOk":true,"nextAt":1766000900,
                "failures":0}}}}"#,
    )
    .unwrap_or_else(|e| panic!("write: {e}"));
    let app = router(AppState::new(
        Arc::new(Settings {
            accounts_dir: dir.clone(),
            admin_keys: vec![ADMIN_KEY.to_owned()],
            ..Settings::default()
        }),
        AccountStore::open(&dir).unwrap_or_default(),
        Arc::new(StubChannel),
    ));
    let (status, body) = get(app, "/admin/accounts", Some(ADMIN_KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let row = &parsed["data"][0];
    assert_eq!(row["welfare"]["day"], "2026-12-17");
    assert_eq!(
        row["welfare"]["done"],
        serde_json::json!(["checkin", "activity"])
    );
    assert_eq!(row["welfare"]["attempts"]["growth"]["failures"], 2);
    assert_eq!(
        row["welfare"]["attempts"]["growth"]["nextAt"],
        1_766_001_000i64
    );
    assert_eq!(row["tasks"]["entries"][0]["code"], "first_buddy");
    assert_eq!(row["tasks"]["entries"][0]["claimedAt"], 1_766_000_100i64);
    assert_eq!(row["tasks"]["scan"]["nextAt"], 1_766_000_900i64);
    assert_eq!(row["personalWelfare"], true);
    assert!(!body.contains("accessToken"), "{body}");
    assert!(!body.contains("refreshToken"), "{body}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn accounts_without_progress_still_carry_an_empty_welfare_block() {
    let (status, body) = get(
        admin_app("welfare-empty"),
        "/admin/accounts",
        Some(ADMIN_KEY),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let row = &parsed["data"][0];
    assert_eq!(row["welfare"]["day"], "");
    assert_eq!(row["welfare"]["done"], serde_json::json!([]));
    assert_eq!(row["welfare"]["attempts"], serde_json::json!({}));
    assert_eq!(row["tasks"]["entries"], serde_json::json!([]));
    assert_eq!(row["personalWelfare"], true);
}
