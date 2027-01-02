//! The HTTP API: the router, the shared state and the client-facing error
//! mapping.
//!
//! Every handler returns either a success response or an [`ApiError`], which is
//! the single place a gateway error becomes an `OpenAI`-shaped or
//! Anthropic-shaped body. The `OpenAI` routes live in [`openai`], the Messages
//! routes in [`claude`], and both share the converters in [`stream`] and the
//! translation table in [`translate`]. The operator's routes live in [`admin`].

pub mod admin;
pub mod claude;
pub mod cors;
pub mod credits;
pub mod logs;
pub mod models;
pub mod models_config;
pub mod openai;
pub mod responses;
pub mod session;
pub mod stats;
pub mod stream;
pub mod throttles;
pub mod translate;

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, FromRequest, Request, State};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use serde::de::DeserializeOwned;

use crate::auth::AuthFlow;
use crate::config::Settings;
use crate::error::Error;
use crate::password::PasswordRecord;
use crate::pool::AccountPool;
use crate::session::{LoginLimiter, Sessions};
use crate::store::AccountStore;
use crate::upstream::ChatChannel;
use crate::welfare::WelfareRunner;

/// Everything a handler needs.
#[derive(Clone)]
pub struct AppState {
    /// The runtime settings.
    pub settings: Arc<Settings>,
    /// The account pool.
    pub pool: Arc<AccountPool>,
    /// The upstream channel the chat routes dispatch over.
    pub channel: Arc<dyn ChatChannel>,
    /// The device-code flow the admin login routes drive.
    pub auth: Arc<AuthFlow>,
    /// The welfare cycle the admin welfare route triggers.
    pub welfare: Arc<WelfareRunner>,
    /// The stored admin password, behind a lock because a change rewrites it.
    pub password: Arc<std::sync::Mutex<PasswordRecord>>,
    /// The sessions a password login has minted.
    pub sessions: Arc<Sessions>,
    /// The rolling budget of failed password logins.
    pub login_limiter: Arc<LoginLimiter>,
    /// The gateway's own log, readable over HTTP.
    pub logs: crate::observe::LogRing,
    /// The since-start counters the stats route serves.
    pub stats: Arc<crate::stats::Stats>,
    /// The model catalogue, shared so its cache is worth having.
    pub catalog: Arc<crate::catalog::ModelCatalog>,
    /// The per-account, per-model cooldowns a rate limit creates.
    pub throttles: Arc<crate::throttle::Throttles>,
    /// The quota windows the upstream reports on every answer.
    pub quotas: Arc<crate::throttle::Quotas>,
    /// The models the public route advertises, changeable at runtime.
    pub model_list: crate::catalog::ModelList,
    /// Panel-owned settings and managed API keys.
    pub panel: Arc<crate::panel::PanelStore>,
    /// The global in-flight chat limit, when one is configured.
    chat_slots: Option<Arc<tokio::sync::Semaphore>>,
    /// Serialises a panel preference write with its in-memory application so
    /// `/admin/settings`, `/admin/pool` and `/admin/models-config` cannot apply
    /// one caller's saved value after another caller has already replaced it.
    pub settings_writes: Arc<tokio::sync::Mutex<()>>,
}

impl AppState {
    /// Builds the state over an already-loaded store.
    ///
    /// The auth flow and the welfare runner are built here from the shared HTTP
    /// client, so a test that never touches the network still gets a state the
    /// admin routes can be driven against.
    #[must_use]
    pub fn new(
        settings: Arc<Settings>,
        store: AccountStore,
        channel: Arc<dyn ChatChannel>,
    ) -> Self {
        let pool = Arc::new(AccountPool::with_mode(store, settings.pool_mode));
        Self::assemble(settings, pool, channel)
    }

    /// Builds the state over an already-built pool.
    ///
    /// Used when the channel and the API must share one pool: two pools over the
    /// same directory would each keep their own selection state and their own
    /// view of an account added at runtime.
    #[must_use]
    pub fn with_pool(
        settings: Arc<Settings>,
        pool: Arc<AccountPool>,
        channel: Arc<dyn ChatChannel>,
    ) -> Self {
        Self::assemble(settings, pool, channel)
    }

    /// Replaces the admin password this state guards.
    ///
    /// `serve` bootstraps one before it builds the router; a test that needs a
    /// cheap digest uses this instead of paying for 600,000 iterations per case.
    #[must_use]
    pub fn with_password(mut self, record: PasswordRecord) -> Self {
        self.password = Arc::new(std::sync::Mutex::new(record));
        self
    }

    /// Replaces the log ring this state serves.
    ///
    /// `serve` installs the tracing layer over the same ring it puts in the
    /// state, so what a reader sees over HTTP is what the terminal shows.
    #[must_use]
    pub fn with_logs(mut self, ring: crate::observe::LogRing) -> Self {
        self.logs = ring;
        self
    }

    /// Replaces the counters this state serves.
    ///
    /// `serve` builds one set and hands the same one to the middleware, so a
    /// request is counted exactly once however many routes it crosses.
    #[must_use]
    pub fn with_stats(mut self, stats: Arc<crate::stats::Stats>) -> Self {
        self.stats = stats;
        self
    }

    /// Replaces the model catalogue this state serves.
    ///
    /// It is shared rather than built per request, because a catalogue that is
    /// constructed for each answer has a cache nothing can hit: the TTL would
    /// only ever apply inside one request's lifetime, and every `/v1/models`
    /// would spend an upstream call.
    #[must_use]
    pub fn with_catalog(mut self, catalog: Arc<crate::catalog::ModelCatalog>) -> Self {
        self.catalog = catalog;
        self
    }

    /// Replaces the throttle registry this state serves.
    ///
    /// `serve` hands the channel the same registry it puts here, so a panel reads
    /// what dispatch is acting on rather than a copy of it.
    #[must_use]
    pub fn with_throttles(mut self, throttles: Arc<crate::throttle::Throttles>) -> Self {
        self.throttles = throttles;
        self
    }

    /// Replaces the quota registry this state serves.
    #[must_use]
    pub fn with_quotas(mut self, quotas: Arc<crate::throttle::Quotas>) -> Self {
        self.quotas = quotas;
        self
    }

    /// Seeds the advertised-model list from the resolved settings.
    ///
    /// The settings are read once at startup, so a preference has to be copied
    /// into something a handler can rewrite for it to be changeable at runtime.
    #[must_use]
    pub fn with_model_list(mut self, entries: Vec<String>) -> Self {
        self.model_list = crate::catalog::ModelList::new(entries);
        self
    }

    /// Builds the shared pieces every constructor needs.
    fn assemble(
        settings: Arc<Settings>,
        pool: Arc<AccountPool>,
        channel: Arc<dyn ChatChannel>,
    ) -> Self {
        // One pooled client for every non-streaming upstream call. A client
        // that cannot be built falls back to the default one, keeping the admin
        // routes reachable so an operator can still see why nothing is served.
        let client = crate::http::HttpClient::shared();
        let welfare = Arc::new(WelfareRunner::with_gap(
            client.clone(),
            settings.welfare_gap,
        ));
        let sessions = Arc::new(Sessions::new(settings.session_ttl));
        // The record is replaced by the caller once one has been bootstrapped;
        // a cheap placeholder avoids spending a 600,000-round derivation on
        // every state construction for a value that is immediately replaced.
        let password = PasswordRecord::placeholder();
        let chat_slots = (settings.max_concurrent_chat > 0)
            .then(|| Arc::new(tokio::sync::Semaphore::new(settings.max_concurrent_chat)));
        let panel = Arc::new(crate::panel::PanelStore::open(&settings.accounts_dir));
        let initial_models = settings.advertised_models.clone();
        Self {
            settings,
            pool,
            channel,
            auth: Arc::new(AuthFlow::new(client)),
            welfare,
            password: Arc::new(std::sync::Mutex::new(password)),
            sessions,
            login_limiter: Arc::new(LoginLimiter::default()),
            logs: crate::observe::LogRing::new(),
            stats: Arc::new(crate::stats::Stats::new()),
            catalog: Arc::new(crate::catalog::ModelCatalog::default()),
            throttles: Arc::new(crate::throttle::Throttles::default()),
            quotas: Arc::new(crate::throttle::Quotas::default()),
            model_list: crate::catalog::ModelList::new(initial_models),
            panel,
            chat_slots,
            settings_writes: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// Takes a global chat slot, or reports that every one is in use.
    ///
    /// The permit is held for the whole request: for a stream it moves into
    /// the streaming task, so a long reply keeps its slot until the last frame
    /// or a client disconnect. A limit of zero disables the global cap.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoAccount`] when the configured number of chats is
    /// already in flight. The API maps it to an overloaded `503`.
    pub fn chat_permit(&self) -> crate::error::Result<Option<tokio::sync::OwnedSemaphorePermit>> {
        match &self.chat_slots {
            None => Ok(None),
            Some(slots) => slots.clone().try_acquire_owned().map(Some).map_err(|_| {
                Error::NoAccount(format!(
                    "too many concurrent chat requests (limit {})",
                    self.settings.max_concurrent_chat
                ))
            }),
        }
    }
}

impl AppState {
    /// Whether an API route may be called with the presented credential.
    ///
    /// Static keys from the environment/config and panel-managed keys are
    /// additive. With neither present the API is open, matching the
    /// zero-configuration first start.
    #[must_use]
    pub fn api_authorized(&self, headers: &axum::http::HeaderMap) -> bool {
        if self.settings.api_keys.is_empty() && !self.panel.api_keys_managed() {
            return true;
        }
        let Some(supplied) = api_credential(headers) else {
            return false;
        };
        self.settings
            .api_keys
            .iter()
            .any(|key| crate::password::constant_time_eq(supplied.as_bytes(), key.as_bytes()))
            || self.panel.api_key_valid(supplied)
    }
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppState")
            .field("accounts_dir", &self.settings.accounts_dir)
            .finish_non_exhaustive()
    }
}

/// Which error vocabulary a route speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    /// The `OpenAI` error object shape.
    OpenAI,
    /// The Anthropic error object shape.
    Anthropic,
}

/// A JSON body extractor with the gateway's own error shape.
///
/// Unlike `axum::Json`, this accepts JSON regardless of the request's
/// `Content-Type`, reads through the configured body limit, and reports a
/// malformed or oversized body in the vocabulary of the route's family. The
/// route family is read from the path, so one extractor serves the `OpenAI`,
/// Anthropic and admin routes.
#[derive(Debug)]
pub struct ApiJson<T>(pub T);

impl<T> FromRequest<AppState> for ApiJson<T>
where
    T: DeserializeOwned,
{
    type Rejection = Response;

    async fn from_request(request: Request, state: &AppState) -> Result<Self, Self::Rejection> {
        let path = request.uri().path().to_owned();
        let bytes = match Bytes::from_request(request, state).await {
            Ok(bytes) => bytes,
            Err(rejection) => {
                let status = rejection.status();
                let message = if status == StatusCode::PAYLOAD_TOO_LARGE {
                    format!(
                        "request body exceeds the {} byte limit",
                        state.settings.max_payload_bytes
                    )
                } else {
                    rejection.body_text()
                };
                return Err(json_error_response(&path, status, &message));
            }
        };
        match serde_json::from_slice::<T>(&bytes) {
            Ok(value) => Ok(Self(value)),
            Err(err) => Err(json_error_response(
                &path,
                StatusCode::BAD_REQUEST,
                &format!("invalid JSON body: {err}"),
            )),
        }
    }
}

/// Builds a body-shaped error for an extraction failure.
fn json_error_response(path: &str, status: StatusCode, message: &str) -> Response {
    let body = if path.starts_with("/admin") {
        serde_json::json!({"error": message})
    } else if matches!(api_family(path), Some(Family::Anthropic)) {
        serde_json::json!({
            "type": "error",
            "error": {"type": "invalid_request_error", "message": message},
        })
    } else {
        serde_json::json!({
            "error": {
                "message": message,
                "type": "invalid_request_error",
                "code": null,
            }
        })
    };
    (status, axum::Json(body)).into_response()
}

/// A gateway error bound for one route family.
///
/// The body is built from the family at response time rather than stored, so
/// there is exactly one place that decides what a client sees.
pub struct ApiError {
    /// The gateway error.
    err: Error,
    /// The family this route speaks.
    family: Family,
}

impl ApiError {
    /// Builds an error for the `OpenAI` route family.
    #[must_use]
    pub fn openai(err: Error) -> Self {
        Self {
            err,
            family: Family::OpenAI,
        }
    }

    /// Builds an error for the Anthropic route family.
    #[must_use]
    pub fn anthropic(err: Error) -> Self {
        Self {
            err,
            family: Family::Anthropic,
        }
    }

    /// Builds an `OpenAI`-shaped 400.
    #[must_use]
    pub fn openai_bad_request(message: impl Into<String>) -> Self {
        Self::openai(Error::BadRequest(message.into()))
    }

    /// Builds an Anthropic-shaped 400.
    #[must_use]
    pub fn anthropic_bad_request(message: impl Into<String>) -> Self {
        Self::anthropic(Error::BadRequest(message.into()))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.err.status_code())
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let body = match self.family {
            Family::OpenAI => self.err.to_openai_body(),
            Family::Anthropic => self.err.to_anthropic_body(),
        };
        let mut response = (status, axum::Json(body)).into_response();
        if let Some(seconds) = self.err.retry_after()
            && let Ok(value) = HeaderValue::from_str(&seconds.to_string())
        {
            response
                .headers_mut()
                .insert(axum::http::header::RETRY_AFTER, value);
        }
        response
    }
}

/// Builds the router.
pub fn router(state: AppState) -> Router {
    let router = Router::new()
        .route("/health", get(health))
        .route("/v1/models", get(openai::models))
        .route("/v1/balance-summary", get(credits::balance_summary))
        .route("/models", get(openai::models))
        .route("/v1/chat/completions", post(openai::chat_completions))
        .route("/chat/completions", post(openai::chat_completions))
        .route("/v1/messages", post(claude::messages))
        .route("/messages", post(claude::messages))
        .route("/v1/messages/count_tokens", post(claude::count_tokens))
        .route("/messages/count_tokens", post(claude::count_tokens))
        .route("/admin/config", get(admin::config))
        .route("/admin/settings", get(admin::settings_read))
        .route("/admin/settings", patch(admin::settings_patch))
        .route("/admin/api-keys", get(admin::api_keys))
        .route("/admin/api-keys", post(admin::create_api_key))
        .route("/admin/api-keys/{id}", delete(admin::revoke_api_key))
        .route("/admin/login", get(admin::login_list))
        .route("/admin/pool", get(admin::pool_status))
        .route("/admin/pool", patch(admin::patch_pool))
        .route("/admin/accounts", get(admin::accounts))
        .route("/admin/accounts", post(admin::import_account))
        .route("/admin/accounts/refresh", post(admin::refresh_accounts))
        .route("/admin/accounts/{uid}", patch(admin::patch_account))
        .route("/admin/accounts/{uid}", delete(admin::delete_account))
        .route(
            "/admin/accounts/{uid}/refresh",
            post(admin::refresh_account),
        )
        .route("/admin/login", post(admin::login_start))
        .route("/admin/login/{state}", get(admin::login_status))
        .route("/admin/login/{state}", delete(admin::login_cancel))
        .route("/v1/responses", post(responses::responses))
        .route("/responses", post(responses::responses))
        .route("/v1/responses/compact", post(responses::responses_compact))
        .route("/responses/compact", post(responses::responses_compact))
        .route("/admin/session", post(admin::session_start))
        .route("/admin/session", get(admin::session_status))
        .route("/admin/session", delete(admin::session_revoke))
        .route("/admin/password", post(admin::password_change))
        .route("/admin/welfare", post(admin::welfare))
        .route("/admin/credits", get(credits::summary))
        .route("/admin/credits", post(credits::refresh))
        .route("/admin/credits/{uid}", get(credits::detail))
        .route("/admin/logs", get(logs::recent))
        .route("/admin/logs/stream", get(logs::stream))
        .route("/admin/stats", get(stats::snapshot))
        .route("/admin/models", get(models::models))
        .route("/admin/models-config", get(models_config::read))
        .route("/admin/models-config", post(models_config::write))
        .route(
            "/admin/models-config",
            axum::routing::delete(models_config::clear),
        )
        .route("/admin/throttles", get(throttles::list))
        .route("/admin/quotas", get(throttles::quotas))
        .route("/admin/throttles", axum::routing::delete(throttles::clear));
    // The browser policy wraps every route, so a preflight for any path above
    // is answered before that route's own method set is consulted. The counters
    // sit outside it, so a preflight is still counted as a request.
    let router = router
        .layer(DefaultBodyLimit::max(
            state.settings.max_payload_bytes.max(1),
        ))
        .layer(middleware::from_fn_with_state(state.clone(), auth_guard));
    // The embedded panel is merged after the API layers: its page and hero
    // assets need no admin session, and their loads must not inflate the API
    // counters the diagnostics view reads.
    let api = stats::layer(cors::layer(router, &state.settings), &state);
    api.merge(crate::web::router()).with_state(state)
}

/// The API family a path belongs to, when it is an API path.
fn api_family(path: &str) -> Option<Family> {
    let anthropic = path == "/v1/messages"
        || path.starts_with("/v1/messages/")
        || path == "/messages"
        || path.starts_with("/messages/");
    if anthropic {
        return Some(Family::Anthropic);
    }
    let openai = path.starts_with("/v1/")
        || path == "/models"
        || path == "/chat/completions"
        || path == "/responses"
        || path.starts_with("/responses/");
    openai.then_some(Family::OpenAI)
}

/// Rejects an unauthenticated API/admin request before its body is read.
///
/// A handler's own check still runs; this layer exists so a malformed or
/// oversized body cannot make an unauthenticated caller spend parse work or
/// receive a body-shaped error instead of `401`. CORS sits outside it, so a
/// preflight is still answered.
async fn auth_guard(State(state): State<AppState>, request: Request, next: Next) -> Response {
    // A preflight carries no credentials. When CORS is configured it is answered
    // by the outer layer; when it is not, it reaches the route as before.
    if request.method() == Method::OPTIONS {
        return next.run(request).await;
    }
    let path = request.uri().path().to_owned();
    if let Some(family) = api_family(&path) {
        if !state.api_authorized(request.headers()) {
            let err = Error::TokenExpired("missing or invalid API key".to_owned());
            return match family {
                Family::OpenAI => ApiError::openai(err),
                Family::Anthropic => ApiError::anthropic(err),
            }
            .into_response();
        }
    } else if path.starts_with("/admin")
        && !(path == "/admin/session" && request.method() == Method::POST)
        && !admin::authorized(request.headers(), &state)
    {
        return no_store(admin::deny());
    }
    let mut response = next.run(request).await;
    // Admin answers include credentials, login state and account metadata, so
    // a browser or proxy must not store them.
    if path.starts_with("/admin") {
        response = no_store(response);
    }
    response
}

/// Adds `Cache-Control: no-store` to an admin response.
fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    response
}

/// A liveness probe that needs no credentials.
async fn health() -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

/// Whether the request carries an accepted key.
///
/// With no keys configured the gateway is open, which is what an operator gets
/// until they set `WB_API_KEYS`.
#[must_use]
pub fn authorized(headers: &axum::http::HeaderMap, settings: &Settings) -> bool {
    authorized_with(headers, &settings.api_keys)
}

/// The credential headers the API accepts.
///
/// `x-api-key` is what the Anthropic SDK and Claude Code send; `Authorization`
/// is the `OpenAI` convention. Accepting both on the same routes is what lets one
/// gateway serve both client families. An admin session/key is not looked up
/// here: admin routes keep their own extractor.
const API_KEY_HEADERS: [&str; 3] = ["x-api-key", "api-key", "x-auth-token"];

/// Whether the request carries a key from an explicit set.
///
/// An empty set means "no key required". The comparison is constant-time per
/// candidate, so a caller cannot learn a key one character at a time from how
/// long a wrong one takes to refuse.
#[must_use]
pub fn authorized_with(headers: &axum::http::HeaderMap, keys: &[String]) -> bool {
    if keys.is_empty() {
        return true;
    }
    let Some(supplied) = api_credential(headers) else {
        return false;
    };
    keys.iter()
        .any(|key| crate::password::constant_time_eq(supplied.as_bytes(), key.as_bytes()))
}

/// The API credential a request carries, from any accepted header.
#[must_use]
pub fn api_credential(headers: &axum::http::HeaderMap) -> Option<&str> {
    for name in API_KEY_HEADERS {
        if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok()) {
            let supplied = clean_credential(value);
            if !supplied.is_empty() {
                return Some(supplied);
            }
        }
    }
    bearer(headers)
}

/// The bearer value a request carries, whatever prefix it used.
#[must_use]
pub fn bearer(headers: &axum::http::HeaderMap) -> Option<&str> {
    let value = headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    let supplied = clean_credential(value);
    (!supplied.is_empty()).then_some(supplied)
}

/// Trims a credential, removes a case-insensitive `Bearer ` prefix and unwraps
/// matching quotes.
///
/// Clients differ on all three; the header name is the contract, not the
/// decoration around the value.
fn clean_credential(value: &str) -> &str {
    let value = unwrap_quotes(value.trim());
    let value = if value.len() >= 7 && value.as_bytes()[..7].eq_ignore_ascii_case(b"bearer ") {
        value[7..].trim()
    } else if value.eq_ignore_ascii_case("bearer") {
        ""
    } else {
        value
    };
    unwrap_quotes(value).trim()
}

/// Removes one pair of matching surrounding quotes.
fn unwrap_quotes(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, HeaderValue};

    fn headers(entries: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in entries {
            if let Ok(name) = axum::http::HeaderName::from_bytes(name.as_bytes()) {
                map.insert(
                    name,
                    HeaderValue::from_str(value).unwrap_or_else(|_| HeaderValue::from_static("")),
                );
            }
        }
        map
    }

    #[test]
    fn the_api_accepts_x_api_key_and_a_lowercase_bearer() {
        let keys = vec!["key-1".to_owned()];
        assert!(authorized_with(&headers(&[("x-api-key", "key-1")]), &keys));
        assert!(authorized_with(
            &headers(&[("authorization", "bearer key-1")]),
            &keys
        ));
        assert!(authorized_with(
            &headers(&[("authorization", "\"Bearer key-1\"")]),
            &keys
        ));
        assert!(authorized_with(&headers(&[("api-key", "key-1")]), &keys));
        assert!(!authorized_with(&headers(&[("x-api-key", "wrong")]), &keys));
    }

    #[test]
    fn the_api_credential_prefers_an_explicit_key_header() {
        let headers = headers(&[("x-api-key", "api-key"), ("authorization", "Bearer other")]);
        assert_eq!(api_credential(&headers), Some("api-key"));
    }

    #[test]
    fn a_blank_bearer_is_not_a_credential() {
        assert_eq!(bearer(&headers(&[("authorization", "Bearer   ")])), None);
        assert_eq!(bearer(&headers(&[])), None);
    }
}
