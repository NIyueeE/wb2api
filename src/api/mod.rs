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
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};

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
        let pool = Arc::new(AccountPool::new(store));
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
        // A client that cannot be built is a broken TLS stack, not a runtime
        // condition: the default client keeps the admin routes reachable so an
        // operator can still see why nothing is being served.
        let client = crate::http::HttpClient::new().unwrap_or_default();
        let welfare = Arc::new(WelfareRunner::with_gap(
            client.clone(),
            settings.welfare_gap,
        ));
        let sessions = Arc::new(Sessions::new(settings.session_ttl));
        // The record is replaced by the caller once one has been bootstrapped;
        // this default exists so a state is never without a door.
        let (password, _) = PasswordRecord::bootstrap();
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
            model_list: crate::catalog::ModelList::default(),
        }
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
    // wrap it in turn, so a preflight is counted as the request it is.
    cors::layer(stats::layer(router, &state), &state.settings).with_state(state)
}

/// A liveness probe that needs no credentials.
async fn health() -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({"status": "ok"}))
}

/// Whether the request carries an accepted key.
///
/// With no keys configured the gateway is open, which is what an operator gets
/// until they set `WB_API_KEYS`.
#[must_use]
pub fn authorized(headers: &axum::http::HeaderMap, settings: &Settings) -> bool {
    authorized_with(headers, &settings.api_keys)
}

/// Whether the request carries a key from an explicit set.
///
/// The admin routes share this so their fallback key set behaves exactly like
/// the API one: an empty set means "no key required". The comparison is
/// constant-time per candidate, so a caller cannot learn a key one character at
/// a time from how long a wrong one takes to refuse.
#[must_use]
pub fn authorized_with(headers: &axum::http::HeaderMap, keys: &[String]) -> bool {
    if keys.is_empty() {
        return true;
    }
    let Some(value) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let supplied = value.strip_prefix("Bearer ").unwrap_or(value).trim();
    keys.iter()
        .any(|key| crate::password::constant_time_eq(supplied.as_bytes(), key.as_bytes()))
}

/// The bearer value a request carries, whatever prefix it used.
#[must_use]
pub fn bearer(headers: &axum::http::HeaderMap) -> Option<&str> {
    let value = headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    let supplied = value.strip_prefix("Bearer ").unwrap_or(value).trim();
    (!supplied.is_empty()).then_some(supplied)
}
