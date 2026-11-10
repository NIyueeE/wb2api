//! The per-account, per-model cooldowns the upstream's rate limits create.
//!
//! A rate limit is a fact about *one model on one account*, not about the
//! account: the upstream refuses `glm-5.3` for a minute while
//! `deepseek-v4-flash` keeps working on the same credential. Parking the whole
//! account for it — which is what a generic failure cooldown does — takes a
//! healthy credential out of the rotation for every model it could still serve,
//! and it does so only *after* a request has already been spent to discover the
//! limit.
//!
//! So a `429` is recorded here instead, scoped to what it was about, and the
//! dispatcher consults the registry *before* it leases an account: an account
//! the upstream has already refused for this model is not worth another call, so
//! the request rotates to another account without spending anything. When every
//! account of the realm is cooling the same model, no account can serve it and
//! the answer is a `429` with a `Retry-After` immediately — four requests that
//! each come back refused would only tell the client what it could have been
//! told for free.
//!
//! The state is deliberately not persisted. A window is minutes long, so a
//! restart losing it costs one wasted request at worst; writing a file on every
//! rate limit would cost a disk write for information that expires on its own.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a model stays throttled when the upstream does not say.
///
/// The upstream's own `Retry-After` wins when it sends one; this is the floor
/// for a bare `429`, and it matches the generic failure cooldown so a rate limit
/// is never *shorter* than an ordinary failure.
const DEFAULT_WINDOW: Duration = Duration::from_secs(60);

/// The window the `Retry-After` header asks for, in seconds, when it is absent.
///
/// Reported to the client alongside a `429` so a caller learns how long to wait
/// even though the upstream said nothing.
pub const DEFAULT_WINDOW_SECS: u64 = 60;

/// The longest window an upstream answer may install.
///
/// A header that asks for a day is a misreading of something — a date rather
/// than a delay, usually — and honouring it would take a model out of service
/// for the rest of the operator's patience.
const MAX_WINDOW: Duration = Duration::from_hours(6);

/// The shortest window that is worth recording at all.
const MIN_WINDOW: Duration = Duration::from_secs(1);

/// The live model cooldowns, keyed by account and model.
#[derive(Debug, Default)]
pub struct Throttles {
    /// `(uid, model)` → the instant the limit lifts.
    until: Mutex<HashMap<(String, String), Instant>>,
}

impl Throttles {
    /// Records that the upstream refused one model on one account.
    ///
    /// The window is the upstream's own number when it sent one. A repeat hit
    /// restarts the window rather than extending it: the newest answer is the
    /// most recent thing the upstream said about this limit, and a stale longer
    /// window would keep a model parked after the upstream had already lifted
    /// it.
    pub fn note(&self, uid: &str, model: &str, wait: Option<Duration>) {
        if uid.is_empty() || model.is_empty() {
            return;
        }
        let window = wait.unwrap_or(DEFAULT_WINDOW).clamp(MIN_WINDOW, MAX_WINDOW);
        let until = Instant::now() + window;
        let mut guard = self.lock();
        guard.insert((uid.to_owned(), model.to_owned()), until);
    }

    /// How much longer this account is refused for this model.
    ///
    /// A lapsed entry is dropped on the way past, so the map does not grow with
    /// every model the gateway has ever been throttled on.
    #[must_use]
    pub fn wait(&self, uid: &str, model: &str) -> Option<Duration> {
        let mut guard = self.lock();
        let key = (uid.to_owned(), model.to_owned());
        let until = guard.get(&key).copied()?;
        match until.checked_duration_since(Instant::now()) {
            Some(left) if !left.is_zero() => Some(left),
            _ => {
                guard.remove(&key);
                None
            }
        }
    }

    /// The shortest wait among these accounts, or `None` when one of them is
    /// free.
    ///
    /// That is the question the dispatcher asks before it leases anything: if
    /// even one account can serve the model, the request should go to it rather
    /// than be answered with a rate limit.
    #[must_use]
    pub fn shortest(&self, uids: &[String], model: &str) -> Option<Duration> {
        if uids.is_empty() {
            return None;
        }
        let mut soonest: Option<Duration> = None;
        for uid in uids {
            // One account that can serve it makes the realm unthrottled, which
            // is why a `None` returns rather than being skipped.
            let left = self.wait(uid, model)?;
            soonest = Some(soonest.map_or(left, |best| best.min(left)));
        }
        soonest.filter(|left| !left.is_zero())
    }

    /// Lifts the cooldown of one account and model, because a request through it
    /// just succeeded.
    ///
    /// A success is the upstream's own statement that the limit is gone, which
    /// is worth more than the window that was recorded when it was hit.
    pub fn clear(&self, uid: &str, model: &str) {
        let mut guard = self.lock();
        guard.remove(&(uid.to_owned(), model.to_owned()));
    }

    /// Every live cooldown, for the operator route.
    #[must_use]
    pub fn snapshot(&self) -> Vec<serde_json::Value> {
        let now = Instant::now();
        let mut rows: Vec<serde_json::Value> = self
            .lock()
            .iter()
            .filter_map(|((uid, model), until)| {
                let left = until.checked_duration_since(now)?;
                (!left.is_zero()).then(|| {
                    serde_json::json!({
                        "uid": uid,
                        "model": model,
                        "secondsLeft": left.as_secs(),
                    })
                })
            })
            .collect();
        // A stable order: the map's iteration order is not, and a panel that
        // re-renders on every poll should not see rows jump around.
        rows.sort_by(|a, b| {
            let left = (
                a["uid"].as_str().unwrap_or_default(),
                a["model"].as_str().unwrap_or_default(),
            );
            let right = (
                b["uid"].as_str().unwrap_or_default(),
                b["model"].as_str().unwrap_or_default(),
            );
            left.cmp(&right)
        });
        rows
    }

    /// Drops every cooldown.
    pub fn clear_all(&self) {
        self.lock().clear();
    }

    /// Locks the map, recovering from a poisoned lock.
    ///
    /// A panic while a cooldown is being recorded must not take the registry
    /// down with it: the numbers are already approximate by then, and the next
    /// record simply continues from whatever was written.
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<(String, String), Instant>> {
        self.until
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn throttles() -> Throttles {
        Throttles::default()
    }

    /// Asserts a remaining wait is the expected window, to the second.
    ///
    /// The elapsed nanoseconds between recording and reading are truncated away
    /// by `as_secs`, so a 60-second window reads back as 59.
    fn assert_near(left: Option<Duration>, expected: u64) {
        let left = left.unwrap_or_else(|| panic!("no cooldown recorded"));
        let low = expected.saturating_sub(1);
        assert!(
            (low..=expected).contains(&left.as_secs()),
            "expected about {expected}s, got {}s",
            left.as_secs()
        );
    }

    #[test]
    fn a_note_blocks_that_account_and_model() {
        let t = throttles();
        t.note("u1", "glm-5.3", Some(Duration::from_secs(30)));
        assert!(t.wait("u1", "glm-5.3").is_some());
    }

    #[test]
    fn the_same_account_is_free_for_another_model() {
        // The whole point: a rate limit is about one model, not the account.
        let t = throttles();
        t.note("u1", "glm-5.3", Some(Duration::from_secs(30)));
        assert!(t.wait("u1", "deepseek-v4-flash").is_none());
    }

    #[test]
    fn another_account_is_free_for_the_same_model() {
        let t = throttles();
        t.note("u1", "glm-5.3", Some(Duration::from_secs(30)));
        assert!(t.wait("u2", "glm-5.3").is_none());
    }

    #[test]
    fn a_lapsed_window_drops_itself() {
        // The window is planted in the past rather than waited out: `note`
        // clamps to a one-second floor, so a short sleep would only prove the
        // clamp works.
        let t = throttles();
        {
            let mut guard = t.lock();
            guard.insert(
                ("u1".to_owned(), "m".to_owned()),
                Instant::now()
                    .checked_sub(Duration::from_secs(1))
                    .unwrap_or_else(Instant::now),
            );
        }
        assert!(t.wait("u1", "m").is_none(), "a lapsed window is not a wait");
        assert_eq!(t.snapshot().len(), 0, "a lapsed row must not be listed");
    }

    #[test]
    fn the_shortest_wait_wins_only_when_no_account_is_free() {
        let t = throttles();
        t.note("u1", "m", Some(Duration::from_secs(90)));
        t.note("u2", "m", Some(Duration::from_secs(10)));
        let uids = vec!["u1".to_owned(), "u2".to_owned()];
        assert_near(t.shortest(&uids, "m"), 10);
    }

    #[test]
    fn one_free_account_means_no_realm_wait_at_all() {
        let t = throttles();
        t.note("u1", "m", Some(Duration::from_secs(90)));
        let uids = vec!["u1".to_owned(), "u2".to_owned()];
        assert!(t.shortest(&uids, "m").is_none(), "u2 can still serve it");
    }

    #[test]
    fn a_window_without_a_retry_after_uses_the_default() {
        let t = throttles();
        t.note("u1", "m", None);
        assert_near(t.wait("u1", "m"), DEFAULT_WINDOW.as_secs());
    }

    #[test]
    fn an_absurd_window_is_clamped() {
        let t = throttles();
        t.note("u1", "m", Some(Duration::from_hours(24)));
        assert_near(t.wait("u1", "m"), MAX_WINDOW.as_secs());
    }

    #[test]
    fn a_repeat_hit_restarts_the_window() {
        let t = throttles();
        t.note("u1", "m", Some(Duration::from_secs(120)));
        t.note("u1", "m", Some(Duration::from_secs(5)));
        // The newest answer wins: a stale longer window would keep the model
        // parked after the upstream had already lifted it.
        assert_near(t.wait("u1", "m"), 5);
    }

    #[test]
    fn a_success_clears_the_cooldown() {
        let t = throttles();
        t.note("u1", "m", Some(Duration::from_secs(120)));
        t.clear("u1", "m");
        assert!(t.wait("u1", "m").is_none());
    }

    #[test]
    fn a_note_without_an_account_or_a_model_is_ignored() {
        let t = throttles();
        t.note("", "m", Some(Duration::from_secs(5)));
        t.note("u1", "", Some(Duration::from_secs(5)));
        assert_eq!(t.snapshot().len(), 0);
    }

    #[test]
    fn the_snapshot_names_the_account_the_model_and_the_wait() {
        let t = throttles();
        t.note("u1", "glm-5.3", Some(Duration::from_secs(42)));
        let rows = t.snapshot();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["uid"], "u1");
        assert_eq!(rows[0]["model"], "glm-5.3");
        // Whole seconds, so a fresh window reads one below what was asked for.
        assert_eq!(rows[0]["secondsLeft"], 41);
    }

    #[test]
    fn clearing_everything_empties_the_registry() {
        let t = throttles();
        t.note("u1", "m", Some(Duration::from_secs(5)));
        t.note("u2", "m", Some(Duration::from_secs(5)));
        t.clear_all();
        assert_eq!(t.snapshot().len(), 0);
    }
}
