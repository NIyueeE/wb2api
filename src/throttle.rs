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

/// The longest quota reset the usage block may park a model for.
///
/// A normal quota window resets within hours or a day; a stamp years out is a
/// conversion error or a malformed answer rather than a useful deadline.
const MAX_QUOTA_RESET_SECS: i64 = 30 * 24 * 60 * 60;

/// The shortest window that is worth recording at all.
const MIN_WINDOW: Duration = Duration::from_secs(1);

/// How many `(account, model)` rows one registry may hold.
///
/// Model names come from requests, so an unbounded map would be a client-driven
/// memory leak. Expired rows are pruned first; a full table refuses new rows
/// rather than evicting a still-useful limit.
const MAX_ENTRIES: usize = 4_096;

/// Reads the reset instant out of a rate-limit body, when it names one.
///
/// The upstream answers `code 6004` in two phrasings — "your usage will reset at
/// 2026-09-19 18:29:03 UTC+8" and "您的使用量已超出频率限制，将在 2026-10-02
/// 16:00:34 UTC+8 重置" — and matching only the English one left every Chinese
/// answer without a reset time. Such an answer read as an account-level soft
/// limit, which cooled the whole credential instead of parking just the
/// throttled model.
///
/// The stamp is wall-clock time in the body's own offset, so that offset is
/// applied rather than the host's: a machine at UTC+0 would otherwise land hours
/// off. Returns an epoch in seconds, or `None` when the body names no time — an
/// unreadable body must not break the request path.
#[must_use]
pub fn rate_limit_reset(detail: &str) -> Option<i64> {
    let (start, naive) = find_timestamp(detail)?;
    let offset = offset_hours(&detail[start..]);
    Some(naive - i64::from(offset) * 3600)
}

/// Finds the first `YYYY-MM-DD HH:MM:SS` in a body, as an offset into the text
/// and a naive epoch.
///
/// The shape is matched positionally rather than by keyword, so a localized
/// phrasing the gateway has never seen still yields its timestamp.
fn find_timestamp(text: &str) -> Option<(usize, i64)> {
    for (index, _) in text.char_indices() {
        // `get` rather than a slice: a 19-byte window that ends inside a
        // multi-byte character is not a boundary, and skipping past it is the
        // difference between finding a timestamp in a Chinese body and giving up
        // on the first one.
        if let Some(slice) = text.get(index..index + 19)
            && let Some(epoch) = read_timestamp(slice)
        {
            return Some((index, epoch));
        }
    }
    None
}

/// Reads one fixed-width timestamp, or `None` when the slice is not one.
fn read_timestamp(slice: &str) -> Option<i64> {
    let field = |at: usize, len: usize| slice.get(at..at + len)?.parse::<u32>().ok();
    let byte = |at: usize, expected: u8| slice.as_bytes().get(at) == Some(&expected);
    let space = |at: usize| matches!(slice.as_bytes().get(at), Some(b' ' | b'T'));
    if !byte(4, b'-') || !byte(7, b'-') || !space(10) || !byte(13, b':') || !byte(16, b':') {
        return None;
    }
    let date = chrono::NaiveDate::from_ymd_opt(
        i32::try_from(field(0, 4)?).ok()?,
        field(5, 2)?,
        field(8, 2)?,
    )?;
    let moment = date.and_hms_opt(field(11, 2)?, field(14, 2)?, field(17, 2)?)?;
    Some(moment.and_utc().timestamp())
}

/// The UTC offset a timestamp is written in, in hours.
///
/// Read from the `UTC±N` that follows the stamp. A body that names no offset is
/// read as UTC, which is what the upstream writes when it has no local zone to
/// declare.
fn offset_hours(after: &str) -> i32 {
    let Some(at) = after.find("UTC") else {
        return 0;
    };
    let rest = &after[at + 3..];
    let sign = match rest.as_bytes().first() {
        Some(b'+') => 1,
        Some(b'-') => -1,
        _ => return 0,
    };
    let digits: String = rest[1..]
        .chars()
        .take_while(char::is_ascii_digit)
        .take(2)
        .collect();
    sign * digits.parse::<i32>().unwrap_or(0)
}

/// One model's quota window, as the upstream reports it on every answer.
///
/// The usage block carries `quota: {model, percent, reset_at}` — the share of the
/// window's allowance already spent and the instant it comes back. Neither the
/// reference nor this gateway read it, which is a shame: it arrives on every
/// successful response at no extra cost, so it is the one rate-limit signal that
/// costs nothing to have.
#[derive(Debug, Clone)]
pub struct QuotaWindow {
    /// The share of the window's allowance already used, 0–100.
    pub percent: f64,
    /// When the allowance resets, in epoch seconds.
    pub reset_at: i64,
    /// When the upstream last told us, in epoch seconds.
    pub seen_at: i64,
}

impl QuotaWindow {
    /// Whether the upstream says the window is full.
    ///
    /// Only a full window is treated as a limit. A high one is not: the upstream
    /// has not said the model is unavailable, and refusing a request it would
    /// have served would be this gateway inventing a limit.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.percent >= 100.0
    }
}

/// The quota windows the upstream has reported, keyed by account and model.
#[derive(Debug, Default)]
pub struct Quotas {
    /// `(uid, model)` → the last window the upstream described.
    windows: Mutex<HashMap<(String, String), QuotaWindow>>,
}

impl Quotas {
    /// Records the window one answer described.
    pub fn note(&self, uid: &str, model: &str, percent: f64, reset_at: i64) {
        if uid.is_empty() || model.is_empty() || !percent.is_finite() {
            return;
        }
        let now = now_secs();
        // The upstream normally sends seconds; tolerate a millisecond stamp and
        // bound an absurd deadline the same way a rate-limit header is bounded,
        // so one bad answer cannot park a model forever.
        let reset_at = if reset_at > 100_000_000_000 {
            reset_at / 1000
        } else {
            reset_at
        };
        let max_reset = now.saturating_add(MAX_QUOTA_RESET_SECS);
        let reset_at = if reset_at > max_reset {
            max_reset
        } else {
            reset_at
        };
        let key = (uid.to_owned(), model.to_owned());
        if reset_at <= now {
            // A window with no usable reset instant (0 or already past) cannot
            // be scheduled. Dropping any existing row for the key also clears
            // a stale full window once the upstream reports its successor, so
            // dispatch and the account summary stop disagreeing about it.
            self.lock().remove(&key);
            return;
        }
        let mut guard = self.lock();
        guard.retain(|_, window| window.reset_at > now);
        if !guard.contains_key(&key) && guard.len() >= MAX_ENTRIES {
            return;
        }
        guard.insert(
            key,
            QuotaWindow {
                percent: percent.clamp(0.0, 100.0),
                reset_at,
                seen_at: now,
            },
        );
    }

    /// The window one account and model last reported.
    #[must_use]
    pub fn window(&self, uid: &str, model: &str) -> Option<QuotaWindow> {
        self.lock()
            .get(&(uid.to_owned(), model.to_owned()))
            .cloned()
    }

    /// How much longer a full window keeps this model unavailable.
    ///
    /// `None` when the window is not full, has already reset, or was never
    /// reported — a caller should then try the model rather than assume.
    #[must_use]
    pub fn exhausted(&self, uid: &str, model: &str) -> Option<Duration> {
        let window = self.window(uid, model)?;
        if !window.is_full() {
            return None;
        }
        let left = window.reset_at - now_secs();
        (left > 0).then(|| Duration::from_secs(u64::try_from(left).unwrap_or(0)))
    }

    /// The shortest wait among these accounts' full windows.
    ///
    /// The question the dispatcher asks before it leases anything, the same shape
    /// as [`Throttles::shortest`]: one account whose window is not full is enough
    /// to carry on.
    #[must_use]
    pub fn exhausted_any(&self, uids: &[String], model: &str) -> Option<Duration> {
        if uids.is_empty() {
            return None;
        }
        let mut soonest: Option<Duration> = None;
        for uid in uids {
            let left = self.exhausted(uid, model)?;
            soonest = Some(soonest.map_or(left, |best| best.min(left)));
        }
        soonest.filter(|left| !left.is_zero())
    }

    /// Every window, for the operator route.
    #[must_use]
    pub fn snapshot(&self) -> Vec<serde_json::Value> {
        let now = now_secs();
        let mut guard = self.lock();
        guard.retain(|_, window| window.reset_at > now);
        let mut rows: Vec<serde_json::Value> = guard
            .iter()
            .map(|((uid, model), window)| {
                serde_json::json!({
                    "uid": uid,
                    "model": model,
                    "percent": window.percent,
                    "resetAt": window.reset_at,
                    "resetIso": iso(window.reset_at),
                    "secondsLeft": (window.reset_at - now).max(0),
                    "full": window.is_full(),
                    "seenAt": window.seen_at,
                })
            })
            .collect();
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

    /// One account's full quota windows, for the account listing.
    ///
    /// A window the upstream declared full makes dispatch skip that model just
    /// like a rate-limit cooldown does, so the account row has to carry it too.
    #[must_use]
    pub fn exhausted_for_account(&self, uid: &str) -> Vec<serde_json::Value> {
        let now = now_secs();
        let mut guard = self.lock();
        guard.retain(|_, window| window.reset_at > now);
        let mut rows: Vec<serde_json::Value> = guard
            .iter()
            .filter(|((row_uid, _), window)| row_uid == uid && window.is_full())
            .map(|((row_uid, model), window)| {
                serde_json::json!({
                    "uid": row_uid,
                    "model": model,
                    "percent": window.percent,
                    "resetAt": window.reset_at,
                    "resetIso": iso(window.reset_at),
                    "secondsLeft": (window.reset_at - now).max(0),
                    "full": window.is_full(),
                    "seenAt": window.seen_at,
                })
            })
            .collect();
        rows.sort_by(|a, b| {
            a["model"]
                .as_str()
                .unwrap_or_default()
                .cmp(b["model"].as_str().unwrap_or_default())
        });
        rows
    }

    /// Locks the map, recovering from a poisoned lock.
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<(String, String), QuotaWindow>> {
        self.windows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The current time in epoch seconds.
///
/// Public because a caller that has an instant from the upstream — a reset time
/// in a rate-limit body — has to compare it against the same clock.
#[must_use]
pub fn now_secs() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |span| span.as_secs()),
    )
    .unwrap_or(i64::MAX)
}

/// The current time in fractional Unix seconds.
///
/// Used to order concurrent request outcomes; second precision would let two
/// races within the same second look simultaneous.
#[must_use]
pub fn now_secs_f64() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |span| span.as_secs_f64())
}

/// An epoch as a Beijing wall-clock string.
fn iso(secs: i64) -> String {
    crate::clock::stamp_from_epoch(secs).unwrap_or_else(|| secs.to_string())
}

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
    pub fn note(&self, uid: &str, model: &str, wait: Option<Duration>) -> Duration {
        if uid.is_empty() || model.is_empty() {
            return wait.unwrap_or(DEFAULT_WINDOW).clamp(MIN_WINDOW, MAX_WINDOW);
        }
        let window = wait.unwrap_or(DEFAULT_WINDOW).clamp(MIN_WINDOW, MAX_WINDOW);
        let now = Instant::now();
        let until = now + window;
        let key = (uid.to_owned(), model.to_owned());
        let mut guard = self.lock();
        guard.retain(|_, until| *until > now);
        if !guard.contains_key(&key) && guard.len() >= MAX_ENTRIES {
            return window;
        }
        guard.insert(key, until);
        window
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
        let epoch = now_secs();
        let mut guard = self.lock();
        guard.retain(|_, until| *until > now);
        let mut rows: Vec<serde_json::Value> = guard
            .iter()
            .filter_map(|((uid, model), until)| {
                let left = until.checked_duration_since(now)?;
                let seconds = left.as_secs();
                (!left.is_zero()).then(|| {
                    serde_json::json!({
                        "uid": uid,
                        "model": model,
                        "expiresAt": epoch.saturating_add(i64::try_from(seconds).unwrap_or(i64::MAX)),
                        "secondsLeft": seconds,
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

    /// One account's live cooldowns, for the account listing.
    ///
    /// The account row stays `ready` while only some models are cooling, so
    /// the listing carries these rows instead of hiding the limit in the
    /// diagnostics view. They come from the same registry the dispatcher
    /// consults.
    #[must_use]
    pub fn for_account(&self, uid: &str) -> Vec<serde_json::Value> {
        let now = Instant::now();
        let epoch = now_secs();
        let mut guard = self.lock();
        guard.retain(|_, until| *until > now);
        let mut rows: Vec<serde_json::Value> = guard
            .iter()
            .filter_map(|((row_uid, model), until)| {
                if row_uid != uid {
                    return None;
                }
                let left = until.checked_duration_since(now)?;
                let seconds = left.as_secs();
                (!left.is_zero()).then(|| {
                    serde_json::json!({
                        "uid": row_uid,
                        "model": model,
                        "expiresAt": epoch.saturating_add(i64::try_from(seconds).unwrap_or(i64::MAX)),
                        "secondsLeft": seconds,
                    })
                })
            })
            .collect();
        rows.sort_by(|a, b| {
            a["model"]
                .as_str()
                .unwrap_or_default()
                .cmp(b["model"].as_str().unwrap_or_default())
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

    #[test]
    fn the_english_reset_phrasing_yields_an_epoch() {
        // 2026-09-19 18:29:03 at UTC+8 is 10:29:03 UTC.
        let detail = "your usage will reset at 2026-09-19 18:29:03 UTC+8";
        let reset = rate_limit_reset(detail).unwrap_or_else(|| panic!("a reset"));
        assert_eq!(reset, 1_789_813_743);
    }

    #[test]
    fn the_chinese_reset_phrasing_yields_the_same_epoch() {
        let detail = "您的使用量已超出频率限制，将在 2026-10-02 16:00:34 UTC+8 重置";
        let reset = rate_limit_reset(detail).unwrap_or_else(|| panic!("a reset"));
        assert_eq!(reset, 1_790_928_034);
    }

    #[test]
    fn a_negative_offset_moves_the_instant_the_other_way() {
        let east = rate_limit_reset("reset at 2026-09-19 18:29:03 UTC+8").unwrap_or_default();
        let west = rate_limit_reset("reset at 2026-09-19 18:29:03 UTC-5").unwrap_or_default();
        assert_eq!(west - east, 13 * 3600, "the offsets are 13 hours apart");
    }

    #[test]
    fn a_body_with_no_offset_is_read_as_utc() {
        let reset = rate_limit_reset("reset at 2026-09-19 18:29:03").unwrap_or_default();
        assert_eq!(reset, 1_789_842_543);
    }

    #[test]
    fn a_timestamp_with_a_t_separator_is_read() {
        let reset = rate_limit_reset("reset at 2026-09-19T18:29:03Z").unwrap_or_default();
        assert_eq!(reset, 1_789_842_543);
    }

    #[test]
    fn a_body_with_no_time_names_no_reset() {
        assert!(rate_limit_reset("rate limited").is_none());
        assert!(rate_limit_reset("").is_none());
        // A date with no time is not the shape the upstream writes.
        assert!(rate_limit_reset("reset at 2026-09-19").is_none());
    }

    #[test]
    fn an_impossible_timestamp_names_no_reset() {
        assert!(rate_limit_reset("reset at 2026-13-45 99:99:99 UTC+8").is_none());
    }

    #[test]
    fn a_full_window_blocks_and_a_partial_one_does_not() {
        let quotas = Quotas::default();
        quotas.note("u1", "m", 100.0, crate::throttle::now_secs() + 600);
        assert!(
            quotas.exhausted("u1", "m").is_some(),
            "a full window blocks"
        );
        quotas.note("u1", "m", 99.9, crate::throttle::now_secs() + 600);
        assert!(
            quotas.exhausted("u1", "m").is_none(),
            "a high window is not the upstream saying no"
        );
    }

    #[test]
    fn a_window_that_has_reset_blocks_nothing() {
        let quotas = Quotas::default();
        quotas.note("u1", "m", 100.0, crate::throttle::now_secs() - 10);
        assert!(quotas.exhausted("u1", "m").is_none());
    }

    #[test]
    fn a_window_with_an_unknown_reset_is_not_recorded_or_blocking() {
        let quotas = Quotas::default();
        quotas.note("u1", "m", 100.0, 0);
        assert_eq!(quotas.snapshot().len(), 0);
        assert!(quotas.exhausted("u1", "m").is_none());
        assert_eq!(quotas.exhausted_for_account("u1").len(), 0);
    }

    #[test]
    fn a_report_after_the_reset_clears_a_stale_full_window() {
        let quotas = Quotas::default();
        let now = crate::throttle::now_secs();
        quotas.note("u1", "m", 100.0, now + 600);
        assert!(quotas.exhausted("u1", "m").is_some());
        assert_eq!(quotas.exhausted_for_account("u1").len(), 1);
        // The upstream has rolled over to a new window: the old full row must
        // not keep the model parked or shown as exhausted.
        quotas.note("u1", "m", 10.0, now - 1);
        assert!(quotas.exhausted("u1", "m").is_none());
        assert_eq!(quotas.snapshot().len(), 0);
        assert_eq!(quotas.exhausted_for_account("u1").len(), 0);
    }

    #[test]
    fn one_account_with_room_means_no_realm_wait() {
        let quotas = Quotas::default();
        let soon = crate::throttle::now_secs() + 600;
        quotas.note("u1", "m", 100.0, soon);
        let uids = vec!["u1".to_owned(), "u2".to_owned()];
        assert!(
            quotas.exhausted_any(&uids, "m").is_none(),
            "u2 has room, so the model is servable"
        );
    }

    #[test]
    fn every_account_full_means_the_soonest_reset_wins() {
        let quotas = Quotas::default();
        let now = crate::throttle::now_secs();
        quotas.note("u1", "m", 100.0, now + 900);
        quotas.note("u2", "m", 100.0, now + 300);
        let uids = vec!["u1".to_owned(), "u2".to_owned()];
        let left = quotas
            .exhausted_any(&uids, "m")
            .unwrap_or_else(|| panic!("both full"));
        assert_eq!(left.as_secs(), 300);
    }

    #[test]
    fn a_note_without_an_account_a_model_or_a_number_is_ignored() {
        let quotas = Quotas::default();
        quotas.note("", "m", 50.0, 0);
        quotas.note("u1", "", 50.0, 0);
        quotas.note("u1", "m", f64::NAN, 0);
        assert_eq!(quotas.snapshot().len(), 0);
    }

    #[test]
    fn the_snapshot_names_the_share_and_the_reset() {
        let quotas = Quotas::default();
        quotas.note("u1", "glm-5.3", 42.5, 1_799_275_234);
        let rows = quotas.snapshot();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["uid"], "u1");
        assert_eq!(rows[0]["model"], "glm-5.3");
        assert_eq!(rows[0]["percent"], 42.5);
        assert_eq!(rows[0]["resetAt"], 1_799_275_234);
        assert_eq!(rows[0]["full"], false);
        assert!(rows[0]["resetIso"].is_string());
    }

    #[test]
    fn a_percent_over_a_hundred_is_clamped() {
        let quotas = Quotas::default();
        quotas.note("u1", "m", 140.0, 1_799_275_234);
        let rows = quotas.snapshot();
        assert_eq!(rows[0]["percent"], 100.0);
        assert_eq!(rows[0]["full"], true);
    }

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

    #[test]
    fn an_expired_quota_window_is_dropped_instead_of_kept_forever() {
        let quotas = Quotas::default();
        quotas.note("u1", "model", 100.0, now_secs() - 1);
        assert_eq!(quotas.snapshot().len(), 0);
        assert_eq!(quotas.lock().len(), 0);
    }

    #[test]
    fn a_millisecond_or_far_future_quota_reset_is_normalised_and_bounded() {
        let quotas = Quotas::default();
        let now = now_secs();
        quotas.note("u1", "model", 100.0, (now + 300) * 1000);
        let wait = quotas
            .exhausted("u1", "model")
            .unwrap_or_else(|| panic!("the full window blocks"));
        assert!(wait.as_secs() <= 300, "{wait:?}");
        assert!(wait.as_secs() >= 298, "{wait:?}");

        quotas.note("u2", "model", 100.0, now + 10 * 365 * 86_400);
        let wait = quotas
            .exhausted("u2", "model")
            .unwrap_or_else(|| panic!("the bounded window blocks"));
        assert!(wait.as_secs() <= u64::try_from(MAX_QUOTA_RESET_SECS).unwrap_or(0));
    }

    #[test]
    fn an_expired_throttle_is_dropped_instead_of_kept_forever() {
        let throttles = Throttles::default();
        {
            let mut guard = throttles
                .until
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.insert(
                ("u1".to_owned(), "model".to_owned()),
                Instant::now()
                    .checked_sub(Duration::from_secs(1))
                    .unwrap_or_else(Instant::now),
            );
        }
        assert_eq!(throttles.snapshot().len(), 0);
        assert_eq!(
            throttles
                .until
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len(),
            0
        );
    }
}
