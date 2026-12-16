//! The account pool: selection, cooldowns and in-flight slots.
//!
//! Dispatch picks one account per request. The rules are deliberately simple:
//! filter to the accounts that can serve this realm, group them by
//! [`Account::priority`], and round-robin inside the highest group that still
//! has a free slot, skipping anything cooling down or already in flight. A
//! request that fails moves to the next account, so one throttled credential
//! never fails a whole turn.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::account::Account;
use crate::error::{Error, Result};
use crate::realm::Realm;
use crate::store::AccountStore;

/// How many requests one account may have in flight.
const MAX_IN_FLIGHT_PER_ACCOUNT: usize = 2;

/// How long a conversation keeps its account binding.
const AFFINITY_TTL: Duration = Duration::from_hours(2);

/// How many accounts one conversation remembers, most recent first.
const AFFINITY_HISTORY: usize = 3;

/// How many conversations may hold a binding at once.
const AFFINITY_MAX_SESSIONS: usize = 5_000;

/// How long after an account-level restriction another restricted account
/// counts as the same wave.
const RESTRICTION_WAVE_WINDOW: Duration = Duration::from_mins(15);

/// How many distinct restricted accounts in that window pause the whole pool.
const RESTRICTION_WAVE_MIN: usize = 2;

/// How long the whole pool stays paused after a restriction wave.
const RESTRICTION_HOLD: Duration = Duration::from_mins(30);

/// One account selected for a request, holding its in-flight slot.
///
/// Dropping the guard releases the slot, so a request that panics or returns
/// early cannot leak capacity.
#[derive(Debug)]
pub struct AccountLease {
    /// The uid of the leased account.
    uid: String,
    /// The pool the lease belongs to.
    pool: std::sync::Arc<AccountPool>,
}

impl AccountLease {
    /// The leased account's uid.
    #[must_use]
    pub fn uid(&self) -> &str {
        &self.uid
    }
}

impl Drop for AccountLease {
    fn drop(&mut self) {
        self.pool.release(&self.uid);
    }
}

/// One account a conversation has recently used.
#[derive(Debug, Clone)]
struct AffinityEntry {
    /// The account that served the conversation.
    uid: String,
    /// When this entry stops being worth preferring.
    expires_at: Instant,
}

/// One conversation's most-recently-used accounts.
#[derive(Debug, Clone)]
struct SessionBinding {
    /// The accounts, most recent first.
    entries: Vec<AffinityEntry>,
    /// When this conversation last used an account.
    touched: Instant,
}

/// The conversations that are pinned to an account.
#[derive(Debug, Default)]
struct SessionAffinity {
    /// Conversation key to its recent accounts.
    bindings: HashMap<String, SessionBinding>,
}

impl SessionAffinity {
    /// The unexpired accounts of one conversation, most recent first.
    fn recent(&mut self, key: &str, now: Instant) -> Vec<String> {
        let Some(binding) = self.bindings.get_mut(key) else {
            return Vec::new();
        };
        binding.entries.retain(|entry| entry.expires_at > now);
        if binding.entries.is_empty() {
            self.bindings.remove(key);
            return Vec::new();
        }
        binding.touched = now;
        binding
            .entries
            .iter()
            .map(|entry| entry.uid.clone())
            .collect()
    }

    /// Makes `uid` the front entry of `key`, keeping at most the history cap.
    fn bind(&mut self, key: &str, uid: &str, now: Instant) {
        if key.is_empty() || uid.is_empty() {
            return;
        }
        if !self.bindings.contains_key(key) && self.bindings.len() >= AFFINITY_MAX_SESSIONS {
            self.bindings.retain(|_, binding| {
                binding.entries.retain(|entry| entry.expires_at > now);
                !binding.entries.is_empty()
            });
            if self.bindings.len() >= AFFINITY_MAX_SESSIONS
                && let Some(oldest) = self
                    .bindings
                    .iter()
                    .min_by_key(|(_, binding)| binding.touched)
                    .map(|(key, _)| key.clone())
            {
                self.bindings.remove(&oldest);
            }
        }
        let binding = self
            .bindings
            .entry(key.to_owned())
            .or_insert_with(|| SessionBinding {
                entries: Vec::new(),
                touched: now,
            });
        binding.entries.retain(|entry| entry.uid != uid);
        binding.entries.insert(
            0,
            AffinityEntry {
                uid: uid.to_owned(),
                expires_at: now + AFFINITY_TTL,
            },
        );
        binding.entries.truncate(AFFINITY_HISTORY);
        binding.touched = now;
    }

    /// Drops one account (or the front entry) from a conversation's history.
    fn demote(&mut self, key: &str, uid: Option<&str>, now: Instant) {
        if key.is_empty() {
            return;
        }
        let Some(binding) = self.bindings.get_mut(key) else {
            return;
        };
        match uid {
            Some(uid) => binding.entries.retain(|entry| entry.uid != uid),
            None => {
                if !binding.entries.is_empty() {
                    binding.entries.remove(0);
                }
            }
        }
        binding.entries.retain(|entry| entry.expires_at > now);
        if binding.entries.is_empty() {
            self.bindings.remove(key);
        } else {
            binding.touched = now;
        }
    }
}

/// The outcome of one non-blocking lease attempt.
#[derive(Debug)]
enum TryLease {
    /// An account was leased.
    Leased(AccountLease),
    /// Every candidate is at its in-flight limit.
    Busy,
}

/// The mutable selection state.
#[derive(Debug, Default)]
struct PoolState {
    /// How many requests each uid has in flight.
    in_flight: HashMap<String, usize>,
    /// The round-robin cursor, advanced on every pick.
    cursor: usize,
    /// The per-conversation account history.
    affinity: SessionAffinity,
    /// Accounts restricted by the upstream within the wave window.
    restriction_events: HashMap<String, Instant>,
    /// When the whole pool becomes dispatchable again after a wave.
    restriction_hold_until: Option<Instant>,
}

/// The account pool.
#[derive(Debug)]
pub struct AccountPool {
    /// The store the pool reads from.
    store: Mutex<AccountStore>,
    /// The selection state.
    state: Mutex<PoolState>,
}

impl AccountPool {
    /// Builds a pool over an already-loaded store.
    #[must_use]
    pub fn new(store: AccountStore) -> Self {
        Self {
            store: Mutex::new(store),
            state: Mutex::new(PoolState::default()),
        }
    }

    /// Reads the store.
    ///
    /// # Errors
    ///
    /// Returns an error when the store lock is poisoned.
    pub fn store(&self) -> Result<std::sync::MutexGuard<'_, AccountStore>> {
        self.store
            .lock()
            .map_err(|_| Error::Store("the account store lock is poisoned".to_owned()))
    }

    /// How many accounts can serve one region right now.
    ///
    /// # Errors
    ///
    /// Returns an error when the store lock is poisoned.
    pub fn count_ready(&self, realm: Realm) -> Result<usize> {
        Ok(self.store()?.usable(realm).len())
    }

    /// The accounts that can serve one region, for a caller that has to ask a
    /// question about all of them before choosing.
    ///
    /// The channel uses this to ask whether *every* account is cooling one
    /// model, which is the question that decides between rotating and answering
    /// a rate limit outright.
    ///
    /// # Errors
    ///
    /// Returns an error when the store lock is poisoned.
    pub fn candidates(&self, realm: Realm) -> Result<Vec<Account>> {
        Ok(self.store()?.usable(realm).into_iter().cloned().collect())
    }

    /// Every account, for the CLI listing.
    ///
    /// # Errors
    ///
    /// Returns an error when the store lock is poisoned.
    pub fn list(&self) -> Result<Vec<Account>> {
        Ok(self.store()?.accounts().to_vec())
    }

    /// Adds or replaces one account.
    ///
    /// # Errors
    ///
    /// Returns an error when the credential file cannot be written.
    pub fn upsert(&self, account: Account) -> Result<()> {
        self.store()?.upsert(account)
    }

    /// Applies a mutation to one account and persists it.
    ///
    /// # Errors
    ///
    /// Returns an error when the uid is unknown or the write fails.
    pub fn update(&self, uid: &str, mutate: impl FnOnce(&mut Account)) -> Result<()> {
        self.store()?.update(uid, mutate)
    }

    /// Removes one account and deletes its file.
    ///
    /// The in-flight count of a removed account is dropped with it, so a request
    /// that still holds a lease releases into a pool that no longer tracks it.
    ///
    /// # Errors
    ///
    /// Returns an error when the uid is unknown or the file cannot be deleted.
    pub fn remove(&self, uid: &str) -> Result<()> {
        self.store()?.remove(uid)?;
        if let Ok(mut state) = self.lock_state() {
            state.in_flight.remove(uid);
        }
        Ok(())
    }

    /// Leases the next usable account for one region.
    ///
    /// The lease holds an in-flight slot until it is dropped. When every
    /// candidate is busy the call waits up to the configured slot timeout before
    /// giving up, because a busy pool is a transient state rather than a
    /// configuration error.
    ///
    /// Selection is priority-first: the usable accounts are grouped by
    /// [`Account::priority`], the highest group round-robins among itself, and a
    /// lower group is only reached when every account above it is busy. That is
    /// what makes a priority meaningful — a plain sort would still hand a third
    /// of the traffic to the lowest account while the high ones sat idle.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoAccount`] when no account can serve the realm.
    pub fn lease(
        self: &std::sync::Arc<Self>,
        realm: Realm,
        slot_wait: std::time::Duration,
    ) -> Result<AccountLease> {
        self.lease_where(realm, slot_wait, |_| true)
    }

    /// Leases the next usable account the caller has not ruled out.
    ///
    /// The predicate is what lets a caller skip an account without spending a
    /// request to find out why: the channel uses it to step over an account the
    /// upstream has already rate-limited for this model, so the request goes to
    /// an account that can serve it instead of failing first and rotating
    /// afterwards. A ruled-out account is not parked — it stays in the rotation
    /// for every other model, and for this one as soon as its window lapses.
    ///
    /// This synchronous form is kept for tests and small callers. The async
    /// request path uses [`AccountPool::lease_for_session`], which waits on a
    /// Tokio timer instead of blocking a worker thread.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoAccount`] when no account can serve the realm, or when
    /// every account that can is either busy or ruled out.
    pub fn lease_where(
        self: &std::sync::Arc<Self>,
        realm: Realm,
        slot_wait: std::time::Duration,
        allow: impl Fn(&Account) -> bool,
    ) -> Result<AccountLease> {
        self.lease_sync(realm, slot_wait, "", &allow)
    }

    /// Leases the next usable account for one conversation.
    ///
    /// When the conversation has a binding and that account is usable, free and
    /// inside the highest priority band that has room, it is chosen again; this
    /// is what keeps the upstream's prompt cache warm across turns. Otherwise
    /// the pool's normal priority/round-robin choice applies, and the chosen
    /// account becomes the conversation's new front entry. The wait is
    /// asynchronous, so a busy pool cannot block a runtime worker.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoAccount`] when no account can serve the realm, or when
    /// every account that can is either busy or ruled out.
    pub async fn lease_for_session(
        self: &std::sync::Arc<Self>,
        realm: Realm,
        slot_wait: std::time::Duration,
        session_key: &str,
        allow: impl Fn(&Account) -> bool,
    ) -> Result<AccountLease> {
        let deadline = tokio::time::Instant::now() + slot_wait;
        loop {
            match self.try_lease(realm, &allow, session_key)? {
                TryLease::Leased(lease) => return Ok(lease),
                TryLease::Busy => {
                    if tokio::time::Instant::now() >= deadline {
                        return Err(Self::busy_error(realm));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                }
            }
        }
    }

    /// Drops one account from a conversation's affinity history.
    ///
    /// A failed attempt calls this so the next attempt tries another account;
    /// the accounts that served earlier turns remain in the history as warm
    /// fallbacks. Passing `None` drops the front entry.
    pub fn demote_session(&self, session_key: &str, uid: Option<&str>) {
        if let Ok(mut state) = self.lock_state() {
            state.affinity.demote(session_key, uid, Instant::now());
        }
    }

    /// Records one account restricted by the upstream (`403 / 11140`).
    ///
    /// When two distinct accounts are restricted inside the wave window, the
    /// whole pool pauses for [`RESTRICTION_HOLD`]. Each new account is one more
    /// credential the same device has lost; continuing to dispatch would hand the
    /// remaining accounts the same treatment. Returns the remaining hold, if any.
    #[must_use]
    pub fn note_account_restriction(&self, uid: &str) -> Option<Duration> {
        let mut state = self.lock_state().ok()?;
        let now = Instant::now();
        state
            .restriction_events
            .retain(|_, at| now.saturating_duration_since(*at) <= RESTRICTION_WAVE_WINDOW);
        if !uid.is_empty() {
            state.restriction_events.insert(uid.to_owned(), now);
        }
        if state.restriction_events.len() >= RESTRICTION_WAVE_MIN {
            let until = now + RESTRICTION_HOLD;
            state.restriction_hold_until = Some(
                state
                    .restriction_hold_until
                    .map_or(until, |existing| existing.max(until)),
            );
        }
        state
            .restriction_hold_until
            .and_then(|until| until.checked_duration_since(now))
    }

    /// How much longer the whole pool is paused after a restriction wave.
    #[must_use]
    pub fn restriction_hold_remaining(&self) -> Option<Duration> {
        let mut state = self.lock_state().ok()?;
        let now = Instant::now();
        match state.restriction_hold_until {
            Some(until) if until > now => Some(until - now),
            Some(_) => {
                state.restriction_hold_until = None;
                None
            }
            None => None,
        }
    }

    /// Lifts a restriction hold immediately.
    ///
    /// The escape hatch for an operator who has resolved the upstream block.
    /// Account-level `restrictedUntil` windows are separate and stay in place.
    pub fn clear_restriction_hold(&self) -> bool {
        let Ok(mut state) = self.lock_state() else {
            return false;
        };
        let active = state
            .restriction_hold_until
            .is_some_and(|until| until > Instant::now());
        state.restriction_hold_until = None;
        active
    }

    /// The synchronous wait loop behind [`AccountPool::lease_where`].
    fn lease_sync(
        self: &std::sync::Arc<Self>,
        realm: Realm,
        slot_wait: std::time::Duration,
        session_key: &str,
        allow: &impl Fn(&Account) -> bool,
    ) -> Result<AccountLease> {
        let deadline = Instant::now() + slot_wait;
        loop {
            match self.try_lease(realm, allow, session_key)? {
                TryLease::Leased(lease) => return Ok(lease),
                TryLease::Busy => {
                    if Instant::now() >= deadline {
                        return Err(Self::busy_error(realm));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
            }
        }
    }

    /// One attempt to lease an account without waiting.
    fn try_lease(
        self: &std::sync::Arc<Self>,
        realm: Realm,
        allow: &impl Fn(&Account) -> bool,
        session_key: &str,
    ) -> Result<TryLease> {
        let store = self.store()?;
        let mut state = self.lock_state()?;
        let now = Instant::now();
        if let Some(until) = state.restriction_hold_until {
            if until > now {
                let wait = until - now;
                let seconds = wait.as_secs().max(1);
                return Err(Error::RateLimited {
                    wait: seconds,
                    message: format!(
                        "upstream account restriction in effect; dispatch is paused for {seconds}s to avoid cross-account bans"
                    ),
                });
            }
            state.restriction_hold_until = None;
        }
        let usable: Vec<&Account> = store.usable(realm);
        if usable.is_empty() {
            return Err(Self::no_account(realm, &store));
        }
        let mut candidates: Vec<&Account> = usable
            .into_iter()
            .filter(|account| allow(account))
            .collect();
        if candidates.is_empty() {
            // The realm has accounts and the caller ruled all of them out.
            // Reporting that as "no usable account" would send an operator
            // looking for a login that is not needed, so the two cases are
            // named apart.
            return Err(Error::NoAccount(format!(
                "every {realm} account is excluded for this request"
            )));
        }
        // Highest priority first, then by uid so the order is stable across
        // calls: a rotating order would make the round-robin cursor skip
        // accounts at random.
        candidates.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.uid.cmp(&b.uid)));
        let preferred = if session_key.is_empty() {
            Vec::new()
        } else {
            state.affinity.recent(session_key, now)
        };
        let Some(uid) = Self::pick(&candidates, &state, &preferred) else {
            return Ok(TryLease::Busy);
        };
        state.cursor = state.cursor.wrapping_add(1);
        *state.in_flight.entry(uid.clone()).or_insert(0) += 1;
        if !session_key.is_empty() {
            state.affinity.bind(session_key, &uid, now);
        }
        Ok(TryLease::Leased(AccountLease {
            uid,
            pool: std::sync::Arc::clone(self),
        }))
    }

    /// The error a full pool reports.
    fn busy_error(realm: Realm) -> Error {
        Error::NoAccount(format!(
            "every {realm} account is busy ({MAX_IN_FLIGHT_PER_ACCOUNT} in flight)"
        ))
    }

    /// Picks the next account, honouring priority bands.
    ///
    /// The cursor walks the highest band that still has a free account, so a
    /// lower band is used only when every account above it is at its in-flight
    /// limit. Within a band a conversation's preferred account wins; otherwise
    /// the rotation is round-robin.
    fn pick(candidates: &[&Account], state: &PoolState, preferred: &[String]) -> Option<String> {
        let mut index = 0;
        while index < candidates.len() {
            let priority = candidates[index].priority;
            let mut end = index;
            while end < candidates.len() && candidates[end].priority == priority {
                end += 1;
            }
            let band = &candidates[index..end];
            let free: Vec<&&Account> = band
                .iter()
                .filter(|account| {
                    state.in_flight.get(&account.uid).copied().unwrap_or(0)
                        < MAX_IN_FLIGHT_PER_ACCOUNT
                })
                .collect();
            if !free.is_empty() {
                for uid in preferred {
                    if let Some(account) = free.iter().find(|account| &account.uid == uid) {
                        return Some(account.uid.clone());
                    }
                }
                let start = state.cursor % band.len();
                for step in 0..band.len() {
                    let account = band[(start + step) % band.len()];
                    let used = state.in_flight.get(&account.uid).copied().unwrap_or(0);
                    if used < MAX_IN_FLIGHT_PER_ACCOUNT {
                        return Some(account.uid.clone());
                    }
                }
            }
            index = end;
        }
        None
    }

    /// Builds the "nothing to serve" error with the store's own explanation.
    fn no_account(realm: Realm, store: &AccountStore) -> Error {
        let total = store.accounts().len();
        if total == 0 {
            return Error::NoAccount(
                "no accounts configured — sign in with POST /admin/login first".to_owned(),
            );
        }
        let reasons: Vec<String> = store
            .accounts()
            .iter()
            .filter(|account| account.realm_enum() == realm)
            .map(|account| {
                format!(
                    "{}: {}",
                    &account.uid[..account.uid.len().min(8)],
                    account.unavailable_reason()
                )
            })
            .collect();
        if reasons.is_empty() {
            return Error::NoAccount(format!(
                "no {realm} accounts configured — sign in with POST /admin/login"
            ));
        }
        Error::NoAccount(format!(
            "no usable {realm} account ({} of {} loaded): {}",
            reasons.len(),
            total,
            reasons.join("; ")
        ))
    }

    /// Releases the in-flight slot of one account.
    fn release(&self, uid: &str) {
        if let Ok(mut state) = self.lock_state()
            && let Some(count) = state.in_flight.get_mut(uid)
        {
            *count = count.saturating_sub(1);
            if *count == 0 {
                state.in_flight.remove(uid);
            }
        }
    }

    /// Locks the selection state.
    fn lock_state(&self) -> Result<std::sync::MutexGuard<'_, PoolState>> {
        self.state
            .lock()
            .map_err(|_| Error::Store("the pool state lock is poisoned".to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn pool_with(accounts: &[Account]) -> Arc<AccountPool> {
        // A unique directory per call: tests run in parallel and share the
        // process, so a fixed path would let one test delete another's accounts.
        let dir =
            std::env::temp_dir().join(format!("wb2api-pool-{}-{}", std::process::id(), next_id()));
        let mut store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        for account in accounts {
            let _ = store.upsert(account.clone());
        }
        Arc::new(AccountPool::new(store))
    }

    /// A process-unique counter for test directories.
    fn next_id() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        COUNTER.fetch_add(1, Ordering::Relaxed)
    }

    fn account(uid: &str, realm: &str) -> Account {
        Account::from_json(&serde_json::json!({
            "uid": uid,
            "realm": realm,
            "accessToken": format!("tok-{uid}"),
        }))
    }

    #[test]
    fn a_lease_round_robins_over_the_realm() {
        let pool = pool_with(&[account("a", "cn"), account("b", "cn")]);
        let wait = std::time::Duration::from_millis(50);
        let first = pool
            .lease(Realm::Cn, wait)
            .unwrap_or_else(|e| panic!("{e}"));
        let second = pool
            .lease(Realm::Cn, wait)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_ne!(first.uid(), second.uid());
        drop(first);
        drop(second);
    }

    #[test]
    fn a_ruled_out_account_is_skipped_without_being_parked() {
        // The predicate is what lets a caller step over an account without
        // spending a request: the account stays in the rotation for everything
        // else, which is the whole point of a model-scoped cooldown.
        let pool = pool_with(&[account("a", "cn"), account("b", "cn")]);
        let wait = std::time::Duration::from_millis(50);
        let first = pool
            .lease_where(Realm::Cn, wait, |account| account.uid != "a")
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(first.uid(), "b", "the ruled-out account was leased");
        drop(first);

        // And it is still there for a caller that has not ruled it out.
        let second = pool
            .lease(Realm::Cn, wait)
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(
            second.uid() == "a" || second.uid() == "b",
            "the skipped account is still in the rotation"
        );
    }

    #[test]
    fn a_pool_where_every_account_is_ruled_out_says_so() {
        let pool = pool_with(&[account("a", "cn")]);
        let err = pool
            .lease_where(Realm::Cn, std::time::Duration::from_millis(10), |_| false)
            .err();
        let message = err.map_or_else(String::new, |e| e.to_string());
        assert!(
            message.contains("excluded"),
            "a pool with nothing admissible must not look like a busy one: {message}"
        );
        assert!(
            !message.contains("busy"),
            "the accounts are free, they are ruled out: {message}"
        );
    }

    #[test]
    fn candidates_include_every_enabled_account() {
        let pool = pool_with(&[account("cn1", "cn"), account("cn2", "cn")]);
        let cn = pool.candidates(Realm::Cn).unwrap_or_default();
        assert_eq!(cn.len(), 2);
    }

    #[test]
    fn an_empty_pool_reports_how_to_fix_it() {
        let pool = pool_with(&[]);
        let err = pool
            .lease(Realm::Cn, std::time::Duration::from_millis(10))
            .err();
        assert!(err.is_some_and(|e| e.to_string().contains("POST /admin/login")));
    }

    #[test]
    fn a_busy_pool_reports_busy_not_empty() {
        let pool = pool_with(&[account("only", "cn")]);
        let wait = std::time::Duration::from_millis(80);
        let mut held: Vec<AccountLease> = Vec::new();
        for _ in 0..MAX_IN_FLIGHT_PER_ACCOUNT {
            held.push(
                pool.lease(Realm::Cn, wait)
                    .unwrap_or_else(|e| panic!("{e}")),
            );
        }
        let err = pool.lease(Realm::Cn, wait).err();
        assert!(err.is_some_and(|e| e.to_string().contains("busy")));
        drop(held);
        // Capacity comes back once the leases are dropped.
        let again = pool.lease(Realm::Cn, wait);
        assert!(again.is_ok());
    }

    #[test]
    fn count_ready_ignores_disabled_accounts() {
        let mut off = account("off", "cn");
        off.enabled = false;
        let pool = pool_with(&[account("on", "cn"), off]);
        let count = pool
            .count_ready(Realm::Cn)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(count, 1);
    }

    #[test]
    fn a_removed_account_leaves_the_pool() {
        let pool = pool_with(&[account("a", "cn"), account("b", "cn")]);
        pool.remove("a").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(pool.list().unwrap_or_default().len(), 1);
        // A lease held before the removal still releases cleanly.
        let held = pool
            .lease(Realm::Cn, std::time::Duration::from_millis(50))
            .unwrap_or_else(|e| panic!("{e}"));
        pool.remove(held.uid()).unwrap_or_else(|e| panic!("{e}"));
        drop(held);
        assert!(pool.list().unwrap_or_default().is_empty());
    }
}

#[cfg(test)]
mod priority_tests {
    use super::*;
    use std::sync::Arc;

    fn pool_with(accounts: &[Account]) -> Arc<AccountPool> {
        let dir =
            std::env::temp_dir().join(format!("wb2api-prio-{}-{}", std::process::id(), next_id()));
        let mut store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        for account in accounts {
            let _ = store.upsert(account.clone());
        }
        Arc::new(AccountPool::new(store))
    }

    /// A process-unique counter for test directories.
    fn next_id() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        COUNTER.fetch_add(1, Ordering::Relaxed)
    }

    fn account(uid: &str, priority: i32) -> Account {
        Account::from_json(&serde_json::json!({
            "uid": uid,
            "realm": "cn",
            "priority": priority,
            "accessToken": format!("tok-{uid}"),
        }))
    }

    #[test]
    fn the_highest_priority_band_is_used_first() {
        let pool = pool_with(&[
            account("low", 0),
            account("high-a", 10),
            account("high-b", 10),
        ]);
        let wait = std::time::Duration::from_millis(50);
        let mut seen = Vec::new();
        for _ in 0..4 {
            let lease = pool
                .lease(Realm::Cn, wait)
                .unwrap_or_else(|e| panic!("{e}"));
            seen.push(lease.uid().to_owned());
            drop(lease);
        }
        // The two high-priority accounts alternate; the low one is never reached.
        assert!(seen.iter().all(|uid| uid.starts_with("high")), "{seen:?}");
        assert_ne!(seen[0], seen[1], "the band still round-robins");
    }

    #[test]
    fn a_lower_band_is_used_only_when_the_higher_one_is_busy() {
        let pool = pool_with(&[account("high", 10), account("low", 0)]);
        let wait = std::time::Duration::from_millis(50);
        let mut held = Vec::new();
        for _ in 0..MAX_IN_FLIGHT_PER_ACCOUNT {
            held.push(
                pool.lease(Realm::Cn, wait)
                    .unwrap_or_else(|e| panic!("{e}")),
            );
        }
        let spill = pool
            .lease(Realm::Cn, wait)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(spill.uid(), "low", "the spare capacity is the low account");
        drop(held);
        drop(spill);
        let again = pool
            .lease(Realm::Cn, wait)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(again.uid(), "high", "capacity returns to the high account");
    }

    #[test]
    fn a_negative_priority_sorts_below_the_default() {
        let pool = pool_with(&[account("default", 0), account("spare", -5)]);
        let wait = std::time::Duration::from_millis(50);
        let first = pool
            .lease(Realm::Cn, wait)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(first.uid(), "default");
        drop(first);
    }

    #[test]
    fn equal_priorities_keep_round_robining() {
        let pool = pool_with(&[account("a", 0), account("b", 0)]);
        let wait = std::time::Duration::from_millis(50);
        let first = pool
            .lease(Realm::Cn, wait)
            .unwrap_or_else(|e| panic!("{e}"));
        let second = pool
            .lease(Realm::Cn, wait)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_ne!(first.uid(), second.uid());
    }

    #[tokio::test]
    async fn a_conversation_sticks_to_its_account() {
        let pool = pool_with(&[account("a", 0), account("b", 0)]);
        let wait = std::time::Duration::from_millis(50);
        let mut seen = Vec::new();
        for _ in 0..4 {
            let lease = pool
                .lease_for_session(Realm::Cn, wait, "session-1", |_| true)
                .await
                .unwrap_or_else(|e| panic!("{e}"));
            seen.push(lease.uid().to_owned());
            drop(lease);
        }
        assert_eq!(seen, vec!["a", "a", "a", "a"], "{seen:?}");
    }

    #[tokio::test]
    async fn a_demoted_account_moves_the_conversation() {
        let pool = pool_with(&[account("a", 0), account("b", 0)]);
        let wait = std::time::Duration::from_millis(50);
        let first = pool
            .lease_for_session(Realm::Cn, wait, "session-1", |_| true)
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        let first_uid = first.uid().to_owned();
        drop(first);
        pool.demote_session("session-1", Some(&first_uid));
        let second = pool
            .lease_for_session(Realm::Cn, wait, "session-1", |_| true)
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        assert_ne!(second.uid(), first_uid, "the demoted account was reused");
    }

    #[tokio::test]
    async fn a_warm_history_account_beats_a_cold_round_robin_pick() {
        let pool = pool_with(&[account("a", 0), account("b", 0), account("c", 0)]);
        let wait = std::time::Duration::from_millis(50);
        {
            let mut state = pool
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let now = std::time::Instant::now();
            state.affinity.bind("session-1", "a", now);
            state.affinity.bind("session-1", "b", now);
            state.cursor = 1;
        }
        // The front account is disabled, so the round-robin would take `c`.
        pool.update("a", |account| account.enabled = false)
            .unwrap_or_else(|e| panic!("{e}"));
        let lease = pool
            .lease_for_session(Realm::Cn, wait, "session-1", |_| true)
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            lease.uid(),
            "b",
            "the warm account should win over a cold one"
        );
    }

    #[tokio::test]
    async fn priority_beats_an_old_binding() {
        let pool = pool_with(&[account("low", 0), account("high", 0)]);
        let wait = std::time::Duration::from_millis(50);
        // Give the high account a higher priority and bind the conversation to
        // the low one directly.
        pool.update("high", |account| account.priority = 10)
            .unwrap_or_else(|e| panic!("{e}"));
        {
            let mut state = pool
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state
                .affinity
                .bind("session-1", "low", std::time::Instant::now());
        }
        let lease = pool
            .lease_for_session(Realm::Cn, wait, "session-1", |_| true)
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(lease.uid(), "high", "the priority band still decides");
    }

    #[test]
    fn the_affinity_history_is_bounded() {
        let mut affinity = SessionAffinity::default();
        let now = Instant::now();
        for uid in ["a", "b", "c", "d"] {
            affinity.bind("s", uid, now);
        }
        assert_eq!(affinity.recent("s", now), vec!["d", "c", "b"]);
        affinity.demote("s", Some("c"), now);
        assert_eq!(affinity.recent("s", now), vec!["d", "b"]);
        affinity.demote("s", None, now);
        assert_eq!(affinity.recent("s", now), vec!["b"]);
        affinity.demote("s", Some("b"), now);
        assert_eq!(affinity.recent("s", now), [] as [String; 0]);
    }

    #[test]
    fn expired_affinity_entries_drop_out() {
        let mut affinity = SessionAffinity::default();
        let now = Instant::now();
        affinity.bind("s", "old", now);
        affinity.bind("s", "new", now + AFFINITY_TTL + Duration::from_secs(1));
        assert_eq!(
            affinity.recent("s", now + AFFINITY_TTL + Duration::from_secs(1)),
            vec!["new"]
        );
    }
}
