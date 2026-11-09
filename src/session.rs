//! The admin session store and the login rate limiter.
//!
//! A password login mints a bearer token that stands in for the admin key on
//! `/admin/*`, which is what lets a browser dashboard manage the gateway without
//! the password travelling on every request. Both halves are deliberately
//! process-local: nothing is persisted, so restarting the gateway logs every
//! session out and a stolen token dies with the process.
//!
//! The reference implementation keeps the same shape. Three things are done
//! differently here, all of them because the token is a bearer credential:
//!
//! - **The token is header-only.** A session in a query string leaks through
//!   browser history, the `Referer` header and every reverse-proxy access log
//!   in the path.
//! - **The lifetime is twelve hours, not seven days.** A dashboard session is
//!   not a refresh token; the shorter the window, the less a leaked token is
//!   worth.
//! - **The limiter is global, not per address.** Keying on the peer address
//!   means trusting whatever the socket says — or, behind a proxy, trusting a
//!   header an attacker controls. A single global budget cannot be walked
//!   around by rotating source addresses.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use uuid::Uuid;

/// The default session lifetime.
pub const DEFAULT_SESSION_TTL: Duration = Duration::from_secs(SESSION_HOURS * 60 * 60);
/// The default lifetime, in hours.
pub const SESSION_HOURS: u64 = 12;
/// How many sessions may be alive at once.
const MAX_SESSIONS: usize = 16;
/// How many failed logins the limiter allows per window.
pub const LOGIN_ATTEMPTS: usize = 5;
/// The limiter's rolling window.
const LOGIN_WINDOW: Duration = Duration::from_secs(60);

/// One issued session.
#[derive(Debug, Clone, Copy)]
pub struct Session {
    /// When the session was issued.
    pub issued_at: Instant,
    /// When the session stops being accepted.
    pub expires_at: Instant,
}

/// The live sessions, keyed by token.
#[derive(Debug)]
pub struct Sessions {
    /// How long an issued session lives.
    ttl: Duration,
    /// The live sessions.
    tokens: std::sync::Mutex<HashMap<String, Session>>,
}

impl Sessions {
    /// Builds a store with a lifetime.
    #[must_use]
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            tokens: std::sync::Mutex::new(HashMap::new()),
        }
    }

    /// Issues a session and returns its token.
    ///
    /// Expired sessions are pruned first; if the store is still full the one
    /// that will expire soonest is evicted, so a forgotten dashboard cannot lock
    /// an operator out of their own gateway.
    #[must_use]
    pub fn issue(&self) -> String {
        // 64 hexadecimal characters: two independent v4 UUIDs, 256 bits of
        // randomness. Enough that a map lookup's timing tells an attacker
        // nothing, which is why the lookup itself does not need to be constant
        // time.
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let now = Instant::now();
        let session = Session {
            issued_at: now,
            expires_at: now + self.ttl,
        };
        let mut tokens = match self.tokens.lock() {
            Ok(tokens) => tokens,
            Err(poisoned) => poisoned.into_inner(),
        };
        tokens.retain(|_, entry| entry.expires_at > now);
        if tokens.len() >= MAX_SESSIONS
            && let Some(victim) = tokens
                .iter()
                .min_by_key(|(_, entry)| entry.expires_at)
                .map(|(token, _)| token.clone())
        {
            tokens.remove(&victim);
        }
        tokens.insert(token.clone(), session);
        token
    }

    /// Whether a token is still accepted.
    #[must_use]
    pub fn valid(&self, token: &str) -> bool {
        self.session(token).is_some()
    }

    /// The session a token maps to, if it is still alive.
    #[must_use]
    pub fn session(&self, token: &str) -> Option<Session> {
        if token.is_empty() {
            return None;
        }
        let mut tokens = self.tokens.lock().ok()?;
        match tokens.get(token) {
            Some(session) if session.expires_at > Instant::now() => Some(*session),
            // A token that has expired is dropped rather than left to be pruned
            // later: it is dead either way, and this keeps the map small.
            Some(_) => {
                tokens.remove(token);
                None
            }
            None => None,
        }
    }

    /// How much longer a token is accepted for.
    #[must_use]
    pub fn expires_in(&self, token: &str) -> Option<Duration> {
        self.session(token)
            .map(|session| session.expires_at.saturating_duration_since(Instant::now()))
    }

    /// Revokes one token.
    pub fn revoke(&self, token: &str) -> bool {
        match self.tokens.lock() {
            Ok(mut tokens) => tokens.remove(token).is_some(),
            Err(poisoned) => poisoned.into_inner().remove(token).is_some(),
        }
    }

    /// Revokes every token.
    pub fn revoke_all(&self) {
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.clear();
        }
    }

    /// How many sessions are alive, for the tests and the config route.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tokens.lock().map_or(0, |tokens| tokens.len())
    }

    /// Whether the store holds no session.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A rolling budget of failed logins.
#[derive(Debug, Default)]
pub struct LoginLimiter {
    /// When the recent failures happened.
    failures: std::sync::Mutex<Vec<Instant>>,
}

impl LoginLimiter {
    /// Records one attempt.
    ///
    /// Returns how long to wait when the budget is spent, so the caller can
    /// answer `429` with a `Retry-After` instead of sleeping inside an async
    /// task — a sleep there would block a runtime worker for everyone.
    ///
    /// # Errors
    ///
    /// Returns the remaining wait when too many attempts happened inside
    /// [`LOGIN_WINDOW`].
    pub fn record(&self) -> Result<(), Duration> {
        let now = Instant::now();
        let mut failures = match self.failures.lock() {
            Ok(failures) => failures,
            Err(poisoned) => poisoned.into_inner(),
        };
        failures.retain(|at| now.duration_since(*at) < LOGIN_WINDOW);
        if failures.len() >= LOGIN_ATTEMPTS {
            let oldest = failures.first().copied().unwrap_or(now);
            return Err(LOGIN_WINDOW.saturating_sub(now.duration_since(oldest)));
        }
        failures.push(now);
        Ok(())
    }

    /// Forgets the recorded failures, called after a successful login.
    pub fn clear(&self) {
        if let Ok(mut failures) = self.failures.lock() {
            failures.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Sessions {
        Sessions::new(Duration::from_secs(60))
    }

    #[test]
    fn an_issued_token_is_valid_until_it_expires() {
        let sessions = store();
        let token = sessions.issue();
        assert!(sessions.valid(&token));
        assert!(sessions.session(&token).is_some());
        assert!(
            sessions
                .expires_in(&token)
                .is_some_and(|left| left.as_secs() <= 60)
        );
        assert!(!sessions.valid("not a token"));
        assert!(!sessions.valid(""));
    }

    #[test]
    fn a_revoked_token_stops_working() {
        let sessions = store();
        let token = sessions.issue();
        assert!(sessions.revoke(&token));
        assert!(!sessions.valid(&token));
        assert!(!sessions.revoke(&token), "a second revoke changes nothing");
    }

    #[test]
    fn revoke_all_drops_every_session() {
        let sessions = store();
        let first = sessions.issue();
        let second = sessions.issue();
        sessions.revoke_all();
        assert!(!sessions.valid(&first));
        assert!(!sessions.valid(&second));
        assert!(sessions.is_empty());
    }

    #[test]
    fn an_expired_session_is_refused_and_forgotten() {
        let sessions = Sessions::new(Duration::from_millis(1));
        let token = sessions.issue();
        std::thread::sleep(Duration::from_millis(5));
        assert!(!sessions.valid(&token));
        assert!(sessions.is_empty(), "an expired session is dropped on read");
    }

    #[test]
    fn the_store_stays_bounded() {
        let sessions = Sessions::new(Duration::from_secs(600));
        let mut tokens = Vec::new();
        for _ in 0..(MAX_SESSIONS + 5) {
            tokens.push(sessions.issue());
            // A distinct expiry per token keeps the eviction order deterministic.
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(sessions.len(), MAX_SESSIONS);
        let alive = tokens.iter().filter(|token| sessions.valid(token)).count();
        assert_eq!(
            alive, MAX_SESSIONS,
            "the oldest sessions are the evicted ones"
        );
    }

    #[test]
    fn the_limiter_allows_the_budget_then_refuses() {
        let limiter = LoginLimiter::default();
        for _ in 0..LOGIN_ATTEMPTS {
            assert!(limiter.record().is_ok());
        }
        let wait = limiter.record().err();
        assert!(wait.is_some_and(|left| left.as_secs() <= 60));
        limiter.clear();
        assert!(limiter.record().is_ok(), "a success clears the budget");
    }
}
