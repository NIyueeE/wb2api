//! The chat channel: the trait the API layer programs against, and the
//! `WorkBuddy` implementation with its account failover.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use regex::Regex;

use crate::account::HeaderPurpose;
use crate::error::{Error, Result};
use crate::identity::{self, IdentityRequest, Product};
use crate::pool::{AccountLease, AccountPool};
use crate::realm::Realm;
use crate::upstream::body::build_upstream_body;
use crate::upstream::sse::{ChunkFolder, SseLineStream};

/// The path conversation traffic is sent to.
const CHAT_PATH: &str = "/v2/chat/completions";

/// How many accounts one request may try before giving up.
const MAX_ATTEMPTS: usize = 4;
/// How long to wait for the first upstream byte.
const HEADER_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the stream may stay silent between two reads.
///
/// There is deliberately no total-duration cap: a long reasoning answer may
/// stream for many minutes and is still alive. A silent connection, on the
/// other hand, fails out after this interval so its account slot is released.
const READ_TIMEOUT: Duration = Duration::from_secs(300);
/// The cooldown a failed account is parked for.
const FAILURE_COOLDOWN: Duration = Duration::from_secs(60);

/// The failure text recorded when a refresh has proved the credential dead.
const LOGIN_EXPIRED_DETAIL: &str = "login expired — sign in again";

/// How long a pre-dispatch refresh waits before trying the same account again.
///
/// A request path must not hammer a transiently failing refresh endpoint: at
/// most one attempt per account per window, the same bound the reference puts
/// on forced refreshes.
const PRE_DISPATCH_REFRESH_RETRY: Duration = Duration::from_mins(5);

/// How many lapsed accounts a pre-dispatch pass renews at once.
///
/// A cold start with several expired credentials should not spend one full
/// auth timeout per account serially before the first chat can proceed. The
/// bound keeps the fan-out polite while cutting worst-case startup latency.
const PRE_DISPATCH_REFRESH_CONCURRENCY: usize = 4;

/// How long an upstream account restriction (`403 / 11140`) keeps the account
/// out of the pool. The upstream lifts these on its own schedule; two hours is
/// the first safe window, and a real success lifts it sooner.
const RESTRICTED_COOLDOWN: Duration = Duration::from_hours(2);

/// One chat request as the API layer sees it.
///
/// The payload is the client's own JSON, untouched: the channel owns every
/// translation the upstream needs.
#[derive(Debug, Clone)]
pub struct ChatRequest {
    /// The client payload.
    pub payload: serde_json::Value,
    /// The client-supplied session key, used to derive a stable conversation id.
    pub session_key: String,
    /// The region to target; `None` lets the channel pick.
    pub realm: Option<Realm>,
}

/// An open upstream response.
#[derive(Debug)]
pub struct ChatStream {
    /// The response body as an SSE line stream.
    pub lines: SseLineStream,
    /// The uid of the account that served the request.
    pub account_uid: String,
    /// The region of the account that served the request.
    pub realm: Realm,
    /// The model id the client asked for, kept out of the upstream's echoes.
    logical_model: String,
    /// The in-flight slot of the account that served the request.
    ///
    /// It lives as long as the stream, so the account is not handed another
    /// request while its response is still being read.
    _lease: Option<AccountLease>,
}

impl ChatStream {
    /// Builds a stream from its parts.
    ///
    /// An alternative channel implementation needs this to hand a response back
    /// without reaching into the gateway's own plumbing.
    #[must_use]
    pub fn new(lines: SseLineStream, account_uid: &str, realm: Realm, logical_model: &str) -> Self {
        Self {
            lines,
            account_uid: account_uid.to_owned(),
            realm,
            logical_model: logical_model.to_owned(),
            _lease: None,
        }
    }

    /// Folds the stream into one non-streaming chat completion object.
    ///
    /// # Errors
    ///
    /// Returns an error when the stream breaks mid-body.
    pub async fn aggregate(self) -> Result<serde_json::Value> {
        let model = self.logical_model;
        let mut folder = ChunkFolder::default();
        let mut lines = self.lines;
        let mut saw_done = false;
        let mut saw_finish = false;
        let mut reasoning = crate::upstream::sse::ReasoningNormalizer::default();
        while let Some(line) = lines.next().await {
            let line = line?;
            if crate::upstream::sse::is_done_line(&line) {
                saw_done = true;
                break;
            }
            if let Some(mut chunk) = crate::upstream::sse::UpstreamChunk::parse(&line) {
                if let Some(message) = chunk.error_message() {
                    return Err(Error::UpstreamStream(message));
                }
                if chunk.finish_reason().is_some() {
                    saw_finish = true;
                }
                reasoning.normalize(&mut chunk);
                folder.feed(&chunk);
            }
        }
        if !saw_done && !saw_finish {
            return Err(Error::UpstreamStream(
                "upstream stream ended without [DONE]".to_owned(),
            ));
        }
        let mut completion = folder.finish(&model);
        let finish = completion
            .get("choices")
            .and_then(serde_json::Value::as_array)
            .and_then(|choices| choices.first())
            .and_then(|choice| choice.get("finish_reason"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if (!saw_done || finish == "length")
            && let Some(message) = completion
                .get_mut("choices")
                .and_then(serde_json::Value::as_array_mut)
                .and_then(|choices| choices.first_mut())
                .and_then(|choice| choice.get_mut("message"))
                .and_then(serde_json::Value::as_object_mut)
        {
            crate::upstream::sse::drop_truncated_tool_calls(message);
        }
        Ok(completion)
    }
}

/// The future a [`ChatChannel`] returns.
///
/// Spelled out rather than written as `async fn` in the trait so the bound is
/// explicit: a request spends its life inside an axum handler, which needs the
/// future to be `Send`.
pub type ChannelFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<ChatStream>> + Send + 'a>>;

/// One upstream exit.
///
/// The API layer depends on this trait and nothing else, so a test or
/// replacement channel is a new implementation rather than a change to every
/// route. The trait is object safe, so the router can hold an
/// `Arc<dyn ChatChannel>`.
pub trait ChatChannel: Send + Sync + std::fmt::Debug {
    /// Opens a chat request against this channel.
    ///
    /// # Errors
    ///
    /// Returns an error when no account can serve the request, when the upstream
    /// refuses every candidate, or when the response cannot be read.
    fn chat<'a>(&'a self, request: &'a ChatRequest) -> ChannelFuture<'a>;
}

/// One non-success upstream answer, ready to be classified.
struct UpstreamFailure<'a> {
    /// The account that answered.
    uid: &'a str,
    /// The access token the answered attempt carried.
    ///
    /// Failure writebacks are keyed by uid, so a late failure from an old
    /// credential could otherwise park the new credential a re-login just
    /// stored. Matching this token keeps the writeback on the same credential.
    observed_token: &'a str,
    /// The requested model.
    model: &'a str,
    /// The conversation binding to demote on an account-scoped refusal.
    session_key: &'a str,
    /// The upstream HTTP status.
    status: u16,
    /// The upstream body.
    detail: &'a str,
    /// The parsed `Retry-After`, if one came with the answer.
    wait: Option<Duration>,
}

/// What follows a `401` answer from one attempt.
enum After401 {
    /// The token was refreshed; classify this retry response instead.
    Retry(reqwest::Response, String),
    /// No usable refresh happened; classify the original response.
    Keep(reqwest::Response),
    /// The account was parked; the turn should try another one.
    Skip(Error),
    /// The failure is about this host, not the account; return it directly.
    Fatal(Error),
}

/// The outcome of refreshing after a `401` and retrying once.
enum Retry {
    /// The retry was sent; the response and the access token it carried.
    Sent(reqwest::Response, String),
    /// The refresh itself failed; the original `401` still applies.
    NotRefreshed,
    /// The retry could not be opened; the error belongs to this credential.
    Failed(Error, String),
}

/// The `WorkBuddy` exit.
#[derive(Debug)]
pub struct WorkBuddyChannel {
    /// The account pool to dispatch over.
    pool: Arc<AccountPool>,
    /// The shared HTTP client.
    client: reqwest::Client,
    /// How long a request waits for a free per-account slot.
    slot_wait: Duration,
    /// The per-account, per-model cooldowns the upstream's rate limits create.
    throttles: Arc<crate::throttle::Throttles>,
    /// The quota windows the upstream reports on every answer.
    quotas: Arc<crate::throttle::Quotas>,
    /// When each account last had a pre-dispatch refresh *fail*.
    ///
    /// A successful refresh moves the stored token out of the expired state, so
    /// there is nothing to clear on success; failures back off for
    /// [`PRE_DISPATCH_REFRESH_RETRY`]. Concurrent callers wait on the auth
    /// lock and then observe the rotated token rather than starting their own
    /// attempt.
    pre_dispatch_failures: std::sync::Mutex<HashMap<String, Instant>>,
}

impl WorkBuddyChannel {
    /// Builds a channel over a pool.
    #[must_use]
    pub fn new(pool: Arc<AccountPool>, slot_wait: Duration) -> Self {
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .read_timeout(READ_TIMEOUT)
            .connect_timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default();
        Self {
            pool,
            client,
            slot_wait,
            throttles: Arc::new(crate::throttle::Throttles::default()),
            quotas: Arc::new(crate::throttle::Quotas::default()),
            pre_dispatch_failures: std::sync::Mutex::new(HashMap::new()),
        }
    }

    /// Shares the throttle registry with the caller.
    ///
    /// The admin routes read the same registry the dispatcher consults, so what
    /// a panel shows is what dispatch is acting on — and an operator can lift a
    /// window without restarting the process.
    #[must_use]
    pub fn with_throttles(mut self, throttles: Arc<crate::throttle::Throttles>) -> Self {
        self.throttles = throttles;
        self
    }

    /// Shares the quota registry with the caller.
    ///
    /// The same registry the dispatcher consults, so a panel reads what dispatch
    /// is acting on rather than a copy of it.
    #[must_use]
    pub fn with_quotas(mut self, quotas: Arc<crate::throttle::Quotas>) -> Self {
        self.quotas = quotas;
        self
    }

    /// The quota registry this channel records into.
    #[must_use]
    pub fn quotas(&self) -> &Arc<crate::throttle::Quotas> {
        &self.quotas
    }

    /// The throttle registry this channel records into.
    #[must_use]
    pub fn throttles(&self) -> &Arc<crate::throttle::Throttles> {
        &self.throttles
    }

    /// Sends one attempt against one account.
    async fn attempt(
        &self,
        account: &crate::account::Account,
        request: &ChatRequest,
        realm: Realm,
        model: &str,
        turn_request_id: &str,
    ) -> Result<reqwest::Response> {
        let upstream_body = build_upstream_body(&request.payload);
        let url = format!("{}{CHAT_PATH}", account.chat_base_url());
        // The official CLI rides the Responses API's fields on the chat body and
        // pins its prompt-cache retention; neither is part of the upstream
        // protocol, so they are folded here rather than in the shared builder.
        let upstream_body = match account.product_enum() {
            Product::Cli => cli_body(upstream_body),
            _ => upstream_body,
        };

        let conversation_id = identity::conversation_id_for(&account.uid, &request.session_key);
        let mut headers = identity::build_identity_headers(&IdentityRequest {
            uid: &account.uid,
            token: &account.access_token,
            realm,
            product: account.product_enum(),
            conversation_id: &conversation_id,
            session_key: &request.session_key,
            turn_request_id,
            model,
            enterprise_id: &account.enterprise_id,
            tenant_id: &account.enterprise_id,
            ..IdentityRequest::default()
        });
        // The channel builds the identity itself so it can keep the per-turn
        // ids; the browser-shaped headers the account's other calls already use
        // still belong on a chat request. Merge only the ones the identity did
        // not set, so an attempt keeps exactly one value per header.
        for (name, value) in account.headers(HeaderPurpose::Chat) {
            if !headers
                .iter()
                .any(|(existing, _)| existing.eq_ignore_ascii_case(&name))
            {
                headers.push((name, value));
            }
        }

        // The desktop client sends compact JSON with no whitespace between
        // tokens; matching it keeps the byte count off the fingerprint list.
        let mut encoded = serde_json::to_vec(&upstream_body).unwrap_or_default();
        // The CLI and the VSCode extension gzip their chat bodies, so the
        // content-encoding header has to match the bytes actually sent. It is
        // pushed before the headers are applied below: appending it afterwards
        // sent a gzipped body the upstream was never told was gzipped.
        if matches!(account.product_enum(), Product::Cli | Product::Vscode) {
            encoded = gzip(&encoded);
            headers.push(("Content-Encoding".to_owned(), "gzip".to_owned()));
        }

        let mut http = self.client.post(&url);
        for (name, value) in &headers {
            http = http.header(name, value);
        }
        tokio::time::timeout(HEADER_TIMEOUT, http.body(encoded).send())
            .await
            .map_err(|_| {
                Error::UpstreamStream(format!(
                    "upstream did not send headers within {}s",
                    HEADER_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|err| map_send_error(&err))
    }

    /// Whether this model is already known to be unservable, before a lease.
    ///
    /// Two signals, both consulted before anything is spent. A full quota window
    /// is the same statement as a refusal, arrived at for free: the usage block
    /// names the share spent and the instant it resets, and only a *full* window
    /// counts — a high one is not the upstream saying the model is unavailable,
    /// and refusing a request it would have served would be this gateway
    /// inventing a limit. A model cooldown is the same fact learned the
    /// expensive way.
    ///
    /// `Ok(None)` means at least one account can serve the model.
    ///
    /// # Errors
    ///
    /// Returns an error when the pool cannot be read.
    fn already_limited(&self, realm: Realm, model: &str) -> Result<Option<Error>> {
        let candidates = self.pool.candidates(realm)?;
        if candidates.is_empty() {
            return Ok(None);
        }
        // Per account, both a full quota window and a rate-limit cooldown make
        // it unusable; it is free only when neither applies. Checking the two
        // registries separately could say "someone can serve" while no single
        // account passed both predicates, and the lease then answered 503 where
        // the client needed a 429 with a Retry-After.
        let mut soonest: Option<Duration> = None;
        for account in &candidates {
            let quota = self.quotas.exhausted(&account.uid, model);
            let throttle = self.throttles.wait(&account.uid, model);
            let blocked = match (quota, throttle) {
                (None, None) => return Ok(None),
                (Some(wait), None) | (None, Some(wait)) => wait,
                (Some(quota), Some(throttle)) => quota.max(throttle),
            };
            soonest = Some(soonest.map_or(blocked, |best| best.min(blocked)));
        }
        let Some(wait) = soonest else {
            return Ok(None);
        };
        let seconds = wait.as_secs().max(1);
        Ok(Some(Error::RateLimited {
            message: format!(
                "every {realm} account is blocked for {model} (rate limit or quota window); retry in {seconds}s"
            ),
            wait: seconds,
        }))
    }

    /// Leases an account that can serve this model.
    ///
    /// The predicate skips accounts already cooling this model or holding a
    /// full quota window, so the lease is never spent on a known refusal.
    async fn lease_for_request(
        &self,
        realm: Realm,
        model: &str,
        session_key: &str,
    ) -> Result<AccountLease> {
        self.pool
            .lease_for_session(realm, self.slot_wait, session_key, |account| {
                self.throttles.wait(&account.uid, model).is_none()
                    && self.quotas.exhausted(&account.uid, model).is_none()
            })
            .await
    }

    /// Renews access tokens that have lapsed but still carry a refresh token.
    ///
    /// The background loop renews an hour before expiry, but a process that was
    /// down, or a request that arrives before the first tick, can meet an
    /// already-expired token. Refusing the request for a credential a single
    /// refresh recovers would be needless: try the renewal once before
    /// selection and leave a refusal to the normal 401 path.
    async fn refresh_expired_accounts(&self, realm: Realm) {
        let Ok(accounts) = self.pool.list() else {
            return;
        };
        let expired: Vec<_> = accounts
            .into_iter()
            .filter(|account| {
                renewable_expired(account, realm) && self.pre_dispatch_refresh_allowed(&account.uid)
            })
            .collect();
        if expired.is_empty() {
            return;
        }
        let client = crate::http::HttpClient::shared();
        let auth = Arc::new(crate::auth::AuthFlow::new(client));
        let pool = Arc::clone(&self.pool);
        let mut tasks = futures_util::stream::iter(expired)
            .map(move |account| {
                let auth = Arc::clone(&auth);
                let pool = Arc::clone(&pool);
                async move {
                    let uid = account.uid.clone();
                    let result = auth.refresh_for(&pool, &uid, &account.access_token).await;
                    (uid, result)
                }
            })
            .buffer_unordered(PRE_DISPATCH_REFRESH_CONCURRENCY);
        while let Some((uid, result)) = tasks.next().await {
            match result {
                Ok(_) => self.clear_pre_dispatch_failure(&uid),
                Err(err) => {
                    self.note_pre_dispatch_failure(&uid);
                    tracing::debug!("the pre-dispatch refresh of {uid} failed: {err}");
                }
            }
        }
    }

    /// Whether this account may be offered a pre-dispatch refresh now.
    ///
    /// Only a recent failure suppresses another attempt. A concurrent caller
    /// that passed this check waits on the per-uid refresh lock and then sees
    /// the rotated token instead of reporting an unavailable account; that is
    /// what stops two cold-start requests from racing into a spurious 503.
    fn pre_dispatch_refresh_allowed(&self, uid: &str) -> bool {
        let Ok(mut attempts) = self.pre_dispatch_failures.lock() else {
            return false;
        };
        attempts.retain(|_, at| at.elapsed() < PRE_DISPATCH_REFRESH_RETRY);
        !attempts.contains_key(uid)
    }

    /// Remembers that a pre-dispatch refresh failed for this account.
    fn note_pre_dispatch_failure(&self, uid: &str) {
        if let Ok(mut attempts) = self.pre_dispatch_failures.lock() {
            attempts.insert(uid.to_owned(), Instant::now());
        }
    }

    /// Forgets a previous pre-dispatch failure after a successful rotation.
    fn clear_pre_dispatch_failure(&self, uid: &str) {
        if let Ok(mut attempts) = self.pre_dispatch_failures.lock() {
            attempts.remove(uid);
        }
    }

    /// Whether the stored credential has been marked dead by a refresh.
    fn account_needs_login(&self, uid: &str) -> bool {
        self.pool
            .store()
            .ok()
            .and_then(|store| store.get(uid).map(|account| account.token_expired))
            .unwrap_or(false)
    }

    /// The readable reason the stored credential was refused.
    ///
    /// `refresh_for` already wrote the upstream's own message into `lastError`
    /// before this handler runs; recording the generic fallback over it would
    /// throw that evidence away.
    fn login_expired_detail(&self, uid: &str) -> String {
        self.pool
            .store()
            .ok()
            .and_then(|store| store.get(uid).map(|account| account.last_error.clone()))
            .filter(|error| !error.is_empty())
            .unwrap_or_else(|| LOGIN_EXPIRED_DETAIL.to_owned())
    }

    /// The body of [`ChatChannel::chat`], boxed by the trait method.
    async fn chat_inner(&self, request: &ChatRequest) -> Result<ChatStream> {
        let realm = request.realm.unwrap_or_default();
        let model = request
            .payload
            .get("model")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_owned();
        let mut last_error: Option<Error> = None;

        // A lapsed access token whose refresh token still works is recovered
        // here rather than treated as an unavailable account.
        self.refresh_expired_accounts(realm).await;

        // Before anything is leased: if every account that can serve this realm
        // is already cooling this model — or is inside a quota window the
        // upstream has declared full — no account can serve the request, and
        // spending four attempts to find that out would only delay the answer
        // the client needs.
        if let Some(err) = self.already_limited(realm, &model)? {
            return Err(err);
        }
        // One turn's request id is minted outside the retry loop and reused by
        // every attempt, exactly as the official `CLI` reuses it across retries.
        let turn_request_id = identity::new_message_id();
        let mut least_rate_wait: Option<u64> = None;

        for attempt in 1..=MAX_ATTEMPTS {
            // An account the upstream has already refused for this model is
            // skipped rather than tried: the limit is on the model, and a
            // request through it would come back refused. It stays in the
            // rotation for every other model. The same lease that makes that
            // choice also keeps the conversation on one account while it is
            // usable, so the upstream's prompt cache survives the next turn.
            let lease = match self
                .lease_for_request(realm, &model, &request.session_key)
                .await
            {
                Ok(lease) => lease,
                // The pool has nothing to offer *because of what this request
                // just learned*: every candidate is now cooling this model. The
                // error that explains it is the one from the attempt that
                // discovered the limit — the pool's complaint is about the
                // consequence, not the cause.
                Err(err) => {
                    return Err(shortest_rate_limit(
                        last_error.unwrap_or(err),
                        least_rate_wait,
                    ));
                }
            };
            let uid = lease.uid().to_owned();
            let Some(account) = self.pool.store()?.get(&uid).cloned() else {
                continue;
            };
            let mut effective_token = account.access_token.clone();
            let attempt_started = crate::throttle::now_secs_f64();
            let mut response = match self
                .attempt(&account, request, realm, &model, &turn_request_id)
                .await
            {
                Ok(response) => response,
                Err(err) => {
                    tracing::debug!("attempt {attempt}: {uid} failed: {err}");
                    self.pool.demote_session(&request.session_key, Some(&uid));
                    // A host with no working network path would fail every
                    // other account the same way. Reporting it directly is what
                    // tells an operator to check this machine, and it keeps the
                    // healthy accounts out of the failure bookkeeping.
                    if matches!(err, Error::LocalNetwork(_)) {
                        return Err(err);
                    }
                    let detail = err.summary();
                    self.note_failure(&uid, &effective_token, &detail);
                    last_error = Some(err);
                    continue;
                }
            };
            let mut status = response.status().as_u16();
            // A 401 is often an expired access token rather than a dead
            // credential: refresh once and retry the same account before
            // rotating away from it. The retry's own status goes through the
            // same classification as a first attempt, so a 429 or 5xx that
            // appears only after the refresh is not mistaken for a bad token.
            if status == 401 {
                match self
                    .after_401(&account, response, request, &model, &turn_request_id)
                    .await
                {
                    After401::Retry(retry, token) => {
                        response = retry;
                        status = response.status().as_u16();
                        effective_token = token;
                    }
                    After401::Keep(original) => response = original,
                    After401::Skip(err) => {
                        last_error = Some(err);
                        continue;
                    }
                    After401::Fatal(err) => return Err(err),
                }
            }

            if (200..300).contains(&status) {
                self.note_success(&uid, &effective_token, attempt_started);
                // A success is the upstream saying the limit is gone.
                self.throttles.clear(&uid, &model);
                return Ok(open_stream(response, lease, realm, &model));
            }
            // The header is read before the body is consumed: reading the body
            // moves the response.
            let wait = retry_after(response.headers());
            let detail = error_detail(response).await;
            tracing::debug!("attempt {attempt}: upstream {status} from {uid}");
            self.classify_failure(
                &UpstreamFailure {
                    uid: &uid,
                    observed_token: &effective_token,
                    model: &model,
                    session_key: &request.session_key,
                    status,
                    detail: &detail,
                    wait,
                },
                &mut last_error,
                &mut least_rate_wait,
            )?;
        }

        Err(shortest_rate_limit(
            last_error.unwrap_or_else(|| {
                Error::NoAccount(format!("no {realm} account could serve the request"))
            }),
            least_rate_wait,
        ))
    }

    /// Decides what to do after a `401` from one attempt.
    ///
    /// A `401` is often an expired access token rather than a dead credential:
    /// refresh once and retry the same account before rotating away. The
    /// retry's own status goes through the same classification as a first
    /// attempt, so a 429 or 5xx that appears only after the refresh is not
    /// mistaken for a bad token. A refresh that proves the credential dead
    /// parks the account with a readable reason instead of the raw 401 page.
    async fn after_401(
        &self,
        account: &crate::account::Account,
        response: reqwest::Response,
        request: &ChatRequest,
        model: &str,
        turn_request_id: &str,
    ) -> After401 {
        let uid = account.uid.as_str();
        let realm = request.realm.unwrap_or_default();
        match self
            .refresh_and_retry(account, request, realm, model, turn_request_id)
            .await
        {
            Retry::Sent(response, token) => After401::Retry(response, token),
            Retry::NotRefreshed => {
                if self.account_needs_login(uid) {
                    let detail = self.login_expired_detail(uid);
                    self.note_failure(uid, &account.access_token, &detail);
                    self.pool.demote_session(&request.session_key, Some(uid));
                    After401::Skip(Error::TokenExpired(format!(
                        "account {uid} needs a new login"
                    )))
                } else {
                    After401::Keep(response)
                }
            }
            Retry::Failed(err, token) => {
                self.pool.demote_session(&request.session_key, Some(uid));
                if matches!(err, Error::LocalNetwork(_)) {
                    return After401::Fatal(err);
                }
                tracing::debug!("the retry of {uid} after 401 failed: {err}");
                self.note_failure(uid, &token, &err.summary());
                After401::Skip(err)
            }
        }
    }

    /// Refreshes the account behind a `401` and retries the same request.
    ///
    /// A failed retry reports the access token it used, so its failure is
    /// recorded against the credential that actually failed rather than the
    /// pre-refresh one the guard would now reject.
    async fn refresh_and_retry(
        &self,
        account: &crate::account::Account,
        request: &ChatRequest,
        realm: Realm,
        model: &str,
        turn_request_id: &str,
    ) -> Retry {
        let client = crate::http::HttpClient::shared();
        let refreshed = match crate::auth::AuthFlow::new(client)
            .refresh_for(&self.pool, &account.uid, &account.access_token)
            .await
        {
            Ok(refreshed) => refreshed,
            Err(err) => {
                tracing::debug!("the token refresh of {} failed: {err}", account.uid);
                return Retry::NotRefreshed;
            }
        };
        match self
            .attempt(&refreshed, request, realm, model, turn_request_id)
            .await
        {
            Ok(response) => Retry::Sent(response, refreshed.access_token),
            Err(err) => Retry::Failed(err, refreshed.access_token),
        }
    }

    /// Records an account-level upstream restriction and pauses the pool when
    /// enough distinct accounts have been hit to look like a device-wide wave.
    fn record_restriction(&self, uid: &str, observed_token: &str, session_key: &str, detail: &str) {
        self.pool.demote_session(session_key, Some(uid));
        if self.note_restricted(uid, observed_token, detail)
            && let Some(wait) = self.pool.note_account_restriction(uid)
        {
            tracing::warn!(
                "upstream restricted {uid}; dispatch paused for {}s to avoid a cross-account wave",
                wait.as_secs()
            );
        }
    }

    /// Records an account's exhausted credits and refreshes its snapshot.
    fn record_insufficient_credit(
        &self,
        uid: &str,
        observed_token: &str,
        session_key: &str,
        detail: &str,
    ) -> Error {
        self.pool.demote_session(session_key, Some(uid));
        self.note_failure(
            uid,
            observed_token,
            &format!("HTTP 402 (insufficient credits): {detail}"),
        );
        self.refresh_credits_in_background(uid);
        Error::InsufficientCredit(truncate(detail))
    }

    /// Records a model-scoped rate limit and returns the error for the client.
    ///
    /// The body's own reset instant beats a default window: a Chinese 429 names
    /// one too, and reading only the English phrasing left those cooling the
    /// whole credential for a fixed minute instead of until the upstream said
    /// the allowance came back.
    fn record_rate_limit(
        &self,
        uid: &str,
        model: &str,
        session_key: &str,
        detail: &str,
        wait: Option<Duration>,
        least_rate_wait: &mut Option<u64>,
    ) -> Error {
        let until = crate::throttle::rate_limit_reset(detail)
            .map(|at| at - crate::throttle::now_secs())
            .filter(|left| *left > 0)
            .map(|left| Duration::from_secs(u64::try_from(left).unwrap_or(0)));
        let window = until.or(wait);
        let clamped = self.throttles.note(uid, model, window);
        tracing::debug!("{uid} is cooling {model} for a rate limit (window {window:?})");
        self.pool.demote_session(session_key, Some(uid));
        let wait = clamped.as_secs().max(1);
        *least_rate_wait = Some(least_rate_wait.map_or(wait, |least| least.min(wait)));
        Error::RateLimited {
            message: truncate(detail),
            wait,
        }
    }

    /// Records a non-success response; `Ok` means the turn should try another
    /// account and `Err` is a refusal to hand back to the client.
    ///
    /// A `403` with the upstream's account-restriction code is not a content
    /// rejection: the credential has been restricted, and rotating this same
    /// request through the pool is how one restriction turns into a wave.
    /// A malformed request, unknown model or oversized body is the caller's
    /// problem; rotating would spend requests on the same refusal and park
    /// healthy credentials. A `402` parks no account itself, but records the
    /// exhausted credits and refreshes the snapshot while rotating.
    fn classify_failure(
        &self,
        failure: &UpstreamFailure<'_>,
        last_error: &mut Option<Error>,
        least_rate_wait: &mut Option<u64>,
    ) -> Result<()> {
        let err = Error::Upstream {
            status: failure.status,
            detail: truncate(failure.detail),
        };
        if failure.status == 403 && restriction_is_account_level(failure.detail) {
            self.record_restriction(
                failure.uid,
                failure.observed_token,
                failure.session_key,
                failure.detail,
            );
            return Err(err);
        }
        if failure.status == 429 {
            *last_error = Some(self.record_rate_limit(
                failure.uid,
                failure.model,
                failure.session_key,
                failure.detail,
                failure.wait,
                least_rate_wait,
            ));
            return Ok(());
        }
        if failure.status == 402 {
            *last_error = Some(self.record_insufficient_credit(
                failure.uid,
                failure.observed_token,
                failure.session_key,
                failure.detail,
            ));
            return Ok(());
        }
        if is_request_error(failure.status) {
            return Err(err);
        }
        let detail = err.summary();
        self.pool
            .demote_session(failure.session_key, Some(failure.uid));
        self.note_failure(failure.uid, failure.observed_token, &detail);
        *last_error = Some(err);
        Ok(())
    }

    /// Refreshes the credit snapshot after a `402` without delaying the turn.
    ///
    /// The account is already parked by the caller; this keeps auto mode's next
    /// ranking honest even if the stored snapshot still showed credits.
    fn refresh_credits_in_background(&self, uid: &str) {
        let pool = std::sync::Arc::clone(&self.pool);
        let uid = uid.to_owned();
        tokio::spawn(async move {
            let client = crate::http::HttpClient::shared();
            let auth = crate::auth::AuthFlow::new(client.clone());
            if let Err(err) =
                crate::credits::refresh_account_snapshot(&pool, &uid, &client, &auth, true).await
            {
                tracing::debug!("the credit refresh after HTTP 402 for {uid} failed: {err}");
            }
        });
    }

    /// Records a successful attempt without making the client pay for a disk error.
    ///
    /// The writeback only applies to the credential the attempt carried: a
    /// re-login that replaced it while the request was in flight has already
    /// reset the failure state, and a late success must not touch the new one.
    fn note_success(&self, uid: &str, observed_token: &str, started_at: f64) {
        if let Err(err) = self.pool.update(uid, |stored| {
            if stored.access_token == observed_token {
                stored.note_success(started_at);
            }
        }) {
            tracing::warn!("cannot persist the success state of {uid}: {err}");
        }
    }

    /// Persists an upstream account restriction.
    ///
    /// Returns whether it was written: a late restriction from a credential a
    /// re-login already replaced must not count toward the pool-wide wave hold.
    fn note_restricted(&self, uid: &str, observed_token: &str, detail: &str) -> bool {
        let mut matched = false;
        let outcome = self.pool.update(uid, |stored| {
            if stored.access_token == observed_token {
                stored.note_restricted(detail, RESTRICTED_COOLDOWN);
                matched = true;
            }
        });
        if let Err(err) = outcome {
            tracing::warn!("cannot persist the restriction of {uid}: {err}");
            return false;
        }
        // The write is what parks the account and records the restriction for
        // the wave hold; a failed persistence rolled the in-memory record back,
        // so reporting success would arm a hold for a state that never stuck.
        matched
    }

    /// Parks a failed account, logging instead of failing the request on I/O.
    ///
    /// A failure from a credential that has since been replaced by a re-login
    /// is ignored: it describes the old login, not the one now stored.
    fn note_failure(&self, uid: &str, observed_token: &str, detail: &str) {
        if let Err(err) = self.pool.update(uid, |stored| {
            if stored.access_token == observed_token {
                stored.note_failure(detail, FAILURE_COOLDOWN);
            }
        }) {
            tracing::warn!("cannot persist the failure state of {uid}: {err}");
        }
    }
}

/// Whether a status describes the request rather than the account.
///
/// Authentication, permission, timeout and rate-limit statuses stay on the
/// failover path: an expired token or a restricted account can be recovered by
/// another credential. The remaining 4xx statuses describe the call itself.
fn is_request_error(status: u16) -> bool {
    (400..500).contains(&status) && !matches!(status, 401 | 402 | 408 | 429)
}

/// The upstream's account-restriction code (`403 / 11140`).
///
/// The JSON code is checked structurally so a hex request id that happens to
/// contain `11140` does not look like a restriction. The wording markers catch
/// bodies whose code was cut off or spelled differently; the phrase set is the
/// one observed from the upstream, not a guess at content-review language.
fn restriction_is_account_level(detail: &str) -> bool {
    static CODE: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r#"(?i)"code"\s*:\s*"?11140"?"#).ok());
    if detail.is_empty() {
        return false;
    }
    if CODE.as_ref().is_some_and(|re| re.is_match(detail)) {
        return true;
    }
    let lower = detail.to_ascii_lowercase();
    ["unusual activity", "账号存在异常行为", "已被限制"]
        .iter()
        .any(|marker| lower.contains(marker))
}

impl ChatChannel for WorkBuddyChannel {
    fn chat<'a>(&'a self, request: &'a ChatRequest) -> ChannelFuture<'a> {
        Box::pin(self.chat_inner(request))
    }
}

/// Wraps a successful response into a [`ChatStream`].
fn open_stream(
    response: reqwest::Response,
    lease: AccountLease,
    realm: Realm,
    logical_model: &str,
) -> ChatStream {
    ChatStream {
        lines: SseLineStream::new(response.bytes_stream()),
        account_uid: lease.uid().to_owned(),
        realm,
        logical_model: logical_model.to_owned(),
        _lease: Some(lease),
    }
}

/// Whether an account's lapsed access token can be renewed before dispatch.
///
/// Only an enabled credential that is actually expired, not already marked
/// dead, and carrying a refresh token qualifies: a disabled account should not
/// spend requests, and a dead credential cannot be recovered by refreshing.
fn renewable_expired(account: &crate::account::Account, realm: Realm) -> bool {
    account.enabled
        && account.realm_enum() == realm
        && account.is_expired()
        && !account.token_expired
        && !account.restriction_active()
        && !account.cooldown_active()
        && !account.refresh_token.is_empty()
        && !account.access_token.is_empty()
        && !crate::credits::is_api_key(&account.access_token)
}

/// Reads the `Retry-After` a rate limit carried.
///
/// The upstream's own number wins when it sends one; a header that is absent,
/// unparsable, or not a plain delay (`HTTP-date` form) is left to the default
/// window rather than guessed at.
fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let value = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    let seconds: u64 = value.trim().parse().ok()?;
    Some(Duration::from_secs(seconds))
}

/// Reads a failed response's body with its `WWW-Authenticate` challenge folded in.
///
/// Chat traffic builds its own request instead of going through `HttpClient`,
/// so the challenge has to be read here too. Without it a dead token's HTML 401
/// loses the `invalid_token` reason the upstream put in the header.
async fn error_detail(response: reqwest::Response) -> String {
    let challenge = crate::http::auth_challenge(response.headers());
    // A failed upstream may return a large HTML page. The detail is truncated
    // to a few hundred characters anyway, so read only a bounded prefix instead
    // of buffering the whole body first.
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            break;
        };
        body.extend_from_slice(&chunk);
        if body.len() >= 4096 {
            break;
        }
    }
    let body = String::from_utf8_lossy(&body);
    crate::http::compose_error_detail(challenge.as_deref(), &body)
}

/// Reports the shortest rate-limit window observed during one turn.
fn shortest_rate_limit(error: Error, least: Option<u64>) -> Error {
    match error {
        Error::RateLimited { message, wait } => Error::RateLimited {
            message,
            wait: least.unwrap_or(wait),
        },
        other => other,
    }
}

/// Adjusts the body for the official CLI identity.///
/// The CLI drops the Responses API's fields and pins `cache_retention` to
/// `long`, which is what its request handler injects when the client left the
/// field out.
fn cli_body(mut body: serde_json::Value) -> serde_json::Value {
    if let Some(object) = body.as_object_mut() {
        for key in ["metadata", "conversation_id", "previous_response_id"] {
            object.remove(key);
        }
        object.insert(
            "cache_retention".to_owned(),
            serde_json::Value::String("long".to_owned()),
        );
    }
    body
}

/// Gzips a request body.
///
/// The gzip header's mtime is pinned to zero so the same body always compresses
/// to the same bytes, which keeps the outbound request reproducible.
fn gzip(body: &[u8]) -> Vec<u8> {
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write as _;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    if encoder.write_all(body).is_err() {
        return body.to_vec();
    }
    encoder.finish().unwrap_or_else(|_| body.to_vec())
}

/// Maps a transport failure onto the gateway's error vocabulary.
///
/// A DNS or routing failure is the gateway host's problem, not the account's, so
/// it is reported separately: the two call for opposite investigations.
fn map_send_error(err: &reqwest::Error) -> Error {
    if err.is_timeout() {
        return Error::UpstreamStream(format!("upstream timed out: {err}"));
    }
    if err.is_connect() {
        return Error::LocalNetwork(err.to_string());
    }
    Error::UpstreamStream(err.to_string())
}

/// Trims a response body so an error message stays readable.
fn truncate(body: &str) -> String {
    const LIMIT: usize = 600;
    let trimmed = body.trim();
    if trimmed.chars().count() <= LIMIT {
        return trimmed.to_owned();
    }
    trimmed.chars().take(LIMIT).collect()
}

/// A channel that always fails, for tests and for a misconfigured deployment.
#[derive(Debug, Default)]
pub struct FailingChannel;

impl ChatChannel for FailingChannel {
    fn chat<'a>(&'a self, _request: &'a ChatRequest) -> ChannelFuture<'a> {
        Box::pin(async { Err(Error::NoAccount("no channel is configured".to_owned())) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connect_failure_is_the_hosts_network_not_the_accounts() {
        // A refused connection says nothing about the credential's health, so it
        // must not park the account.
        let err = Error::LocalNetwork("connection refused".to_owned());
        assert_eq!(err.status_code(), 503);
        assert_eq!(err.anthropic_type(), "api_error");
    }

    #[test]
    fn client_request_errors_do_not_park_accounts() {
        for status in [400, 403, 404, 405, 413, 415, 422] {
            assert!(is_request_error(status), "{status} is a request error");
        }
        for status in [200, 401, 402, 408, 429, 500, 503] {
            assert!(
                !is_request_error(status),
                "{status} stays on the failover path"
            );
        }
    }

    #[test]
    fn only_the_restriction_code_marks_an_account_restricted() {
        let real = r#"{"code":11140,"msg":"request illegal","requestId":"11140abcdef","displayMsg":{"en":"Your account has been restricted due to unusual activity","zh":"账号存在异常行为，已被限制使用"}}"#;
        assert!(restriction_is_account_level(real));
        assert!(restriction_is_account_level(r#"{"code": "11140"}"#));
        assert!(restriction_is_account_level(
            "账号存在异常行为，已被限制使用"
        ));
        assert!(
            !restriction_is_account_level(
                r#"{"code":10001,"msg":"content rejected","requestId":"11140abcdef"}"#
            ),
            "a request id that contains the number is not the restriction code"
        );
        assert!(!restriction_is_account_level(""));
    }

    #[test]
    fn the_failing_channel_reports_a_missing_configuration() {
        let channel = FailingChannel;
        let request = ChatRequest {
            payload: serde_json::json!({"model": "m"}),
            session_key: String::new(),
            realm: None,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap_or_else(|err| panic!("runtime: {err}"));
        let err = runtime
            .block_on(channel.chat(&request))
            .err()
            .unwrap_or_else(|| panic!("the failing channel must fail"));
        assert!(err.to_string().contains("no channel is configured"));
    }

    #[test]
    fn a_rate_limit_reports_the_shortest_observed_window() {
        let paced = shortest_rate_limit(
            Error::RateLimited {
                message: "last account".to_owned(),
                wait: 90,
            },
            Some(30),
        );
        assert!(matches!(paced, Error::RateLimited { wait: 30, .. }));
        let unchanged = shortest_rate_limit(
            Error::Upstream {
                status: 500,
                detail: String::new(),
            },
            Some(30),
        );
        assert!(matches!(unchanged, Error::Upstream { .. }));
    }

    #[test]
    fn only_an_expired_credential_with_a_refresh_token_is_renewed_before_dispatch() {
        let mut expired = crate::account::Account::from_json(&serde_json::json!({
            "uid": "u1", "realm": "cn", "accessToken": "tok",
            "refreshToken": "ref", "expiresAt": 1,
        }));
        assert!(renewable_expired(&expired, Realm::Cn));

        expired.token_expired = true;
        assert!(
            !renewable_expired(&expired, Realm::Cn),
            "a credential already marked dead is not renewed"
        );

        let mut no_refresh = crate::account::Account::from_json(&serde_json::json!({
            "uid": "u2", "realm": "cn", "accessToken": "tok", "expiresAt": 1,
        }));
        assert!(
            !renewable_expired(&no_refresh, Realm::Cn),
            "a credential without a refresh token cannot be renewed"
        );

        no_refresh.refresh_token = "ref".to_owned();
        no_refresh.enabled = false;
        assert!(
            !renewable_expired(&no_refresh, Realm::Cn),
            "a disabled account is not renewed for traffic"
        );

        let mut fresh = no_refresh;
        fresh.enabled = true;
        fresh.expires_at = 4_102_444_800;
        assert!(
            !renewable_expired(&fresh, Realm::Cn),
            "a token that has not expired is left alone"
        );
    }

    #[test]
    fn a_parked_or_restricted_account_is_not_renewed_before_dispatch() {
        let mut account = crate::account::Account::from_json(&serde_json::json!({
            "uid": "u1", "realm": "cn", "accessToken": "tok",
            "refreshToken": "ref", "expiresAt": 1,
            "cooldownUntil": 4_000_000_000.0,
        }));
        assert!(!renewable_expired(&account, Realm::Cn));
        account.cooldown_until = 0.0;
        account.restricted_until = 4_000_000_000.0;
        assert!(!renewable_expired(&account, Realm::Cn));
    }

    #[test]
    fn a_failed_pre_dispatch_refresh_is_throttled_per_account() {
        let dir = std::env::temp_dir().join(format!("wb2api-pre-dispatch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = crate::store::AccountStore::open(&dir).unwrap_or_else(|e| panic!("{e}"));
        let pool = Arc::new(AccountPool::new(store));
        let channel = WorkBuddyChannel::new(pool, Duration::from_secs(1));
        assert!(channel.pre_dispatch_refresh_allowed("u1"));
        channel.note_pre_dispatch_failure("u1");
        assert!(!channel.pre_dispatch_refresh_allowed("u1"));
        assert!(channel.pre_dispatch_refresh_allowed("u2"));
        channel.clear_pre_dispatch_failure("u1");
        assert!(channel.pre_dispatch_refresh_allowed("u1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_failure_does_not_park_the_credential_a_relogin_replaced() {
        let dir = std::env::temp_dir().join(format!("wb2api-token-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = crate::store::AccountStore::open(&dir).unwrap_or_else(|e| panic!("{e}"));
        store
            .upsert(crate::account::Account::from_json(&serde_json::json!({
                "uid": "u1", "realm": "cn", "accessToken": "new-token",
                "refreshToken": "new-refresh", "expiresAt": 4_102_444_800i64,
            })))
            .unwrap_or_else(|e| panic!("{e}"));
        let pool = Arc::new(AccountPool::new(store));
        let channel = WorkBuddyChannel::new(Arc::clone(&pool), Duration::from_secs(1));

        channel.note_failure("u1", "old-token", "upstream HTTP 500");
        channel.note_restricted("u1", "old-token", "restricted");
        channel.note_success("u1", "old-token", crate::throttle::now_secs_f64() + 10.0);
        let stored = pool
            .store()
            .unwrap_or_else(|e| panic!("{e}"))
            .get("u1")
            .cloned()
            .unwrap_or_else(|| panic!("u1"));
        assert_eq!(stored.last_error, "");
        assert_eq!(stored.cooldown_until, 0.0);
        assert_eq!(stored.restricted_until, 0.0);

        channel.note_failure("u1", "new-token", "upstream HTTP 500");
        channel.note_success("u1", "old-token", crate::throttle::now_secs_f64() + 10.0);
        let stored = pool
            .store()
            .unwrap_or_else(|e| panic!("{e}"))
            .get("u1")
            .cloned()
            .unwrap_or_else(|| panic!("u1"));
        assert!(
            stored.last_error.contains("500"),
            "a late success from the old token must not clear the new failure"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_quota_full_account_plus_a_throttled_one_reports_the_shortest_wait() {
        let dir = std::env::temp_dir().join(format!("wb2api-limited-mix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = crate::store::AccountStore::open(&dir).unwrap_or_else(|e| panic!("{e}"));
        for uid in ["a", "b"] {
            store
                .upsert(crate::account::Account::from_json(&serde_json::json!({
                    "uid": uid, "realm": "cn", "accessToken": "tok",
                    "refreshToken": "ref", "expiresAt": 4_102_444_800i64,
                })))
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let pool = Arc::new(AccountPool::new(store));
        let channel = WorkBuddyChannel::new(Arc::clone(&pool), Duration::from_secs(1));
        channel
            .throttles
            .note("a", "m", Some(Duration::from_secs(30)));
        channel
            .quotas
            .note("b", "m", 100.0, crate::throttle::now_secs() + 60);
        // Neither account can serve the model, but each for a different
        // reason. The old separate checks each saw the other account as
        // available and let the request reach the lease, which answered 503.
        let limited = channel
            .already_limited(Realm::Cn, "m")
            .unwrap_or_else(|e| panic!("{e}"))
            .unwrap_or_else(|| panic!("both accounts are blocked"));
        match limited {
            Error::RateLimited { wait, .. } => {
                assert!(
                    (28..=30).contains(&wait),
                    "expected the shorter ~30s wait, got {wait}s"
                );
            }
            other => panic!("expected a rate limit, got {other:?}"),
        }
        channel.throttles.clear("a", "m");
        assert!(
            channel
                .already_limited(Realm::Cn, "m")
                .unwrap_or_else(|e| panic!("{e}"))
                .is_none(),
            "one free account is enough to attempt the model"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
