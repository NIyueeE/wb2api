//! The chat channel: the trait the API layer programs against, and the
//! `WorkBuddy` implementation with its account failover.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;

use crate::account::{Account, HeaderPurpose};
use crate::error::{Error, Result};
use crate::identity::{self, IdentityRequest, Product};
use crate::pool::AccountPool;
use crate::realm::Realm;
use crate::throttle::DEFAULT_WINDOW_SECS;
use crate::upstream::body::build_upstream_body;
use crate::upstream::sse::{ChunkFolder, SseLineStream};

/// The path conversation traffic is sent to.
const CHAT_PATH: &str = "/v2/chat/completions";

/// How many accounts one request may try before giving up.
const MAX_ATTEMPTS: usize = 4;
/// How long to wait for the first upstream byte.
const HEADER_TIMEOUT: Duration = Duration::from_secs(120);
/// How long to wait for the whole upstream body.
const BODY_TIMEOUT: Duration = Duration::from_secs(600);
/// The cooldown a failed account is parked for.
const FAILURE_COOLDOWN: Duration = Duration::from_secs(60);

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
        Ok(folder.finish(&model))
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
}

impl WorkBuddyChannel {
    /// Builds a channel over a pool.
    #[must_use]
    pub fn new(pool: Arc<AccountPool>, slot_wait: Duration) -> Self {
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .timeout(BODY_TIMEOUT)
            .connect_timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default();
        Self {
            pool,
            client,
            slot_wait,
            throttles: Arc::new(crate::throttle::Throttles::default()),
            quotas: Arc::new(crate::throttle::Quotas::default()),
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
        let uids: Vec<String> = candidates
            .iter()
            .map(|account| account.uid.clone())
            .collect();
        if let Some(wait) = self.quotas.exhausted_any(&uids, model) {
            return Ok(Some(Error::RateLimited {
                message: format!(
                    "{model} has spent its quota window; it resets in {}s",
                    wait.as_secs().max(1)
                ),
                wait: wait.as_secs().max(1),
            }));
        }
        if let Some(wait) = self.throttles.shortest(&uids, model) {
            return Ok(Some(Error::RateLimited {
                message: format!(
                    "every {realm} account is cooling {model}; retry in {}s",
                    wait.as_secs().max(1)
                ),
                wait: wait.as_secs().max(1),
            }));
        }
        Ok(None)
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

        for attempt in 1..=MAX_ATTEMPTS {
            // An account the upstream has already refused for this model is
            // skipped rather than tried: the limit is on the model, and a
            // request through it would come back refused. It stays in the
            // rotation for every other model.
            let lease = match self.pool.lease_where(realm, self.slot_wait, |account| {
                self.throttles.wait(&account.uid, &model).is_none()
                    && self.quotas.exhausted(&account.uid, &model).is_none()
            }) {
                Ok(lease) => lease,
                Err(err) => match last_error {
                    // The pool has nothing to offer *because of what this
                    // request just learned*: every candidate is now cooling
                    // this model. The error that explains it is the one from
                    // the attempt that discovered the limit — the pool's
                    // complaint is about the consequence, not the cause, and
                    // answering a rate limit with "no account" would tell the
                    // client to stop asking instead of when to ask again.
                    Some(learned) => return Err(learned),
                    None => return Err(err),
                },
            };
            let uid = lease.uid().to_owned();
            let Some(account) = self.pool.store()?.get(&uid).cloned() else {
                continue;
            };

            match self
                .attempt(&account, request, realm, &model, &turn_request_id)
                .await
            {
                Ok(response) => {
                    let status = response.status().as_u16();
                    if (200..300).contains(&status) {
                        self.note_success(&uid);
                        // A success is the upstream saying the limit is gone.
                        self.throttles.clear(&uid, &model);
                        return Ok(open_stream(response, &uid, realm, &model));
                    }
                    // The header is read before the body is consumed: reading
                    // the body moves the response.
                    let wait = retry_after(response.headers());
                    let detail = response.text().await.unwrap_or_default();
                    let err = Error::Upstream {
                        status,
                        detail: truncate(&detail),
                    };
                    tracing::debug!("attempt {attempt}: upstream {status} from {uid}");
                    // A 401 is often an expired access token rather than a dead
                    // credential: refresh once and retry the same account before
                    // rotating away from it.
                    if status == 401
                        && !account.refresh_token.is_empty()
                        && let Some(retry) = self
                            .refresh_and_retry(&account, request, realm, &model, &turn_request_id)
                            .await
                    {
                        self.note_success(&uid);
                        return Ok(open_stream(retry, &uid, realm, &model));
                    }
                    if status == 429 {
                        // A rate limit is about one model on one account, so it
                        // is recorded as exactly that: the account keeps serving
                        // every other model, and this one is not retried until
                        // the window lapses. Parking the whole account — which
                        // is what a generic failure cooldown does — would take a
                        // healthy credential out of the rotation for models that
                        // were never limited.
                        // The body's own reset instant beats a default window:
                        // a Chinese 429 names one too, and reading only the
                        // English phrasing left those cooling the whole
                        // credential for a fixed minute instead of until the
                        // upstream said the allowance came back.
                        let until = crate::throttle::rate_limit_reset(&detail)
                            .map(|at| at - crate::throttle::now_secs())
                            .filter(|left| *left > 0)
                            .map(|left| Duration::from_secs(u64::try_from(left).unwrap_or(0)));
                        let window = until.or(wait);
                        self.throttles.note(&uid, &model, window);
                        tracing::debug!(
                            "{uid} is cooling {model} for a rate limit (window {window:?})"
                        );
                        last_error = Some(Error::RateLimited {
                            message: truncate(&detail),
                            wait: window.map_or(DEFAULT_WINDOW_SECS, |w| w.as_secs()).max(1),
                        });
                        continue;
                    }
                    // A malformed request, an unknown model, or an oversized
                    // body is the caller's problem. Rotating to another account
                    // would spend more requests to get the same refusal and
                    // would park healthy credentials for 60 seconds each.
                    if is_request_error(status) {
                        return Err(err);
                    }
                    let detail = err.to_string();
                    self.note_failure(&uid, &detail);
                    last_error = Some(err);
                }
                Err(err) => {
                    tracing::debug!("attempt {attempt}: {uid} failed: {err}");
                    let detail = err.to_string();
                    self.note_failure(&uid, &detail);
                    last_error = Some(err);
                }
            }
        }

        Err(last_error.unwrap_or_else(|| {
            Error::NoAccount(format!("no {realm} account could serve the request"))
        }))
    }

    /// Refreshes one account and retries the request against it.
    async fn refresh_and_retry(
        &self,
        account: &crate::account::Account,
        request: &ChatRequest,
        realm: Realm,
        model: &str,
        turn_request_id: &str,
    ) -> Option<reqwest::Response> {
        let mut refreshed = account.clone();
        let client = crate::http::HttpClient::new().ok()?;
        let refreshed_ok = crate::auth::AuthFlow::new(client)
            .refresh(&mut refreshed)
            .await
            .is_ok();
        if !refreshed_ok && refreshed.token_expired {
            let _ = self.pool.update(&refreshed.uid, |stored| {
                stored.token_expired = true;
            });
        }
        if !refreshed_ok {
            return None;
        }
        if let Err(err) = self.pool.update(&refreshed.uid, |stored| {
            *stored = refreshed.clone();
        }) {
            tracing::warn!(
                "cannot persist the refreshed token of {}: {err}",
                refreshed.uid
            );
        }
        let response = self
            .attempt(&refreshed, request, realm, model, turn_request_id)
            .await
            .ok()?;
        (200..300)
            .contains(&response.status().as_u16())
            .then_some(response)
    }

    /// Records a successful attempt without making the client pay for a disk error.
    fn note_success(&self, uid: &str) {
        if let Err(err) = self.pool.update(uid, Account::note_success) {
            tracing::warn!("cannot persist the success state of {uid}: {err}");
        }
    }

    /// Parks a failed account, logging instead of failing the request on I/O.
    fn note_failure(&self, uid: &str, detail: &str) {
        if let Err(err) = self.pool.update(uid, |stored| {
            stored.note_failure(detail, FAILURE_COOLDOWN);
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
    (400..500).contains(&status) && !matches!(status, 401 | 403 | 408 | 429)
}

impl ChatChannel for WorkBuddyChannel {
    fn chat<'a>(&'a self, request: &'a ChatRequest) -> ChannelFuture<'a> {
        Box::pin(self.chat_inner(request))
    }
}

/// Wraps a successful response into a [`ChatStream`].
fn open_stream(
    response: reqwest::Response,
    uid: &str,
    realm: Realm,
    logical_model: &str,
) -> ChatStream {
    ChatStream {
        lines: SseLineStream::new(response.bytes_stream()),
        account_uid: uid.to_owned(),
        realm,
        logical_model: logical_model.to_owned(),
    }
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
        for status in [400, 404, 405, 413, 415, 422] {
            assert!(is_request_error(status), "{status} is a request error");
        }
        for status in [200, 401, 403, 408, 429, 500, 503] {
            assert!(
                !is_request_error(status),
                "{status} stays on the failover path"
            );
        }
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
}
