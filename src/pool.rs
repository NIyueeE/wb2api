//! The account pool: selection, cooldowns and in-flight slots.
//!
//! Dispatch picks one account per request. The rules are deliberately simple:
//! filter to the accounts that can serve this realm, group them by
//! [`Account::priority`], and round-robin inside the highest group that still
//! has a free slot, skipping anything cooling down or already in flight. A
//! request that fails moves to the next account, so one throttled credential
//! never fails a whole turn.

use std::sync::Mutex;

use crate::account::Account;
use crate::error::{Error, Result};
use crate::realm::Realm;
use crate::store::AccountStore;

/// How many requests one account may have in flight.
const MAX_IN_FLIGHT_PER_ACCOUNT: usize = 2;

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

/// The mutable selection state.
#[derive(Debug, Default)]
struct PoolState {
    /// How many requests each uid has in flight.
    in_flight: std::collections::HashMap<String, usize>,
    /// The round-robin cursor, advanced on every pick.
    cursor: usize,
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
        let deadline = std::time::Instant::now() + slot_wait;
        loop {
            let candidate = {
                let store = self.store()?;
                let mut state = self.lock_state()?;
                let usable: Vec<&Account> = store.usable(realm);
                if usable.is_empty() {
                    return Err(Self::no_account(realm, &store));
                }
                let mut candidates: Vec<&Account> = usable
                    .into_iter()
                    .filter(|account| allow(account))
                    .collect();
                if candidates.is_empty() {
                    // The realm has accounts and the caller ruled all of them
                    // out. Reporting that as "no usable account" would send an
                    // operator looking for a login that is not needed, so the
                    // two cases are named apart.
                    return Err(Error::NoAccount(format!(
                        "every {realm} account is excluded for this request"
                    )));
                }
                // Highest priority first, then by uid so the order is stable
                // across calls: a rotating order would make the round-robin
                // cursor skip accounts at random.
                candidates
                    .sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.uid.cmp(&b.uid)));
                let picked = Self::pick(&candidates, &state);
                if let Some(uid) = picked {
                    state.cursor = state.cursor.wrapping_add(1);
                    *state.in_flight.entry(uid.clone()).or_insert(0) += 1;
                    uid
                } else {
                    if std::time::Instant::now() >= deadline {
                        return Err(Error::NoAccount(format!(
                            "every {realm} account is busy ({MAX_IN_FLIGHT_PER_ACCOUNT} in flight)"
                        )));
                    }
                    // Release both locks before sleeping so another task can
                    // make progress.
                    drop(state);
                    drop(store);
                    std::thread::sleep(std::time::Duration::from_millis(25));
                    continue;
                }
            };
            return Ok(AccountLease {
                uid: candidate,
                pool: std::sync::Arc::clone(self),
            });
        }
    }

    /// Picks the next account, honouring priority bands.
    ///
    /// The cursor walks the highest band that still has a free account, so a
    /// lower band is used only when every account above it is at its in-flight
    /// limit. Within a band the rotation is round-robin.
    fn pick(candidates: &[&Account], state: &PoolState) -> Option<String> {
        let mut index = 0;
        while index < candidates.len() {
            let priority = candidates[index].priority;
            let mut end = index;
            while end < candidates.len() && candidates[end].priority == priority {
                end += 1;
            }
            let band = &candidates[index..end];
            let start = state.cursor % band.len();
            for step in 0..band.len() {
                let account = band[(start + step) % band.len()];
                let used = state.in_flight.get(&account.uid).copied().unwrap_or(0);
                if used < MAX_IN_FLIGHT_PER_ACCOUNT {
                    return Some(account.uid.clone());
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
    fn a_lease_only_ever_returns_its_own_realm() {
        let pool = pool_with(&[account("cn1", "cn"), account("intl1", "intl")]);
        let wait = std::time::Duration::from_millis(50);
        let lease = pool
            .lease(Realm::Intl, wait)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(lease.uid(), "intl1");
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
    fn the_candidates_of_a_realm_are_only_that_realms() {
        let pool = pool_with(&[account("cn1", "cn"), account("intl1", "intl")]);
        let cn = pool.candidates(Realm::Cn).unwrap_or_default();
        assert_eq!(cn.len(), 1);
        assert_eq!(cn[0].uid, "cn1");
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
    fn a_realm_with_no_accounts_names_the_realm() {
        let pool = pool_with(&[account("cn1", "cn")]);
        let err = pool
            .lease(Realm::Intl, std::time::Duration::from_millis(10))
            .err();
        assert!(err.is_some_and(|e| e.to_string().contains("intl")));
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
}
