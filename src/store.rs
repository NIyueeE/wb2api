//! The on-disk account store.
//!
//! One JSON file per account under the accounts directory. A file per account
//! keeps a single corrupt credential from taking the whole pool down, and makes
//! `wb2api accounts` a directory listing rather than a database query.

use std::path::{Path, PathBuf};

use crate::account::Account;
use crate::error::{Error, Result};

/// The accounts on disk.
#[derive(Debug, Clone, Default)]
pub struct AccountStore {
    /// The directory the files live in.
    dir: PathBuf,
    /// The loaded accounts, keyed by uid.
    accounts: Vec<Account>,
}

impl AccountStore {
    /// Opens a store on `dir`, loading every `*.json` file it finds.
    ///
    /// A missing directory is not an error: a fresh install has no accounts yet.
    /// A file that cannot be parsed is reported and skipped, so one bad
    /// credential cannot stop the gateway from starting.
    ///
    /// # Errors
    ///
    /// Returns an error only when the directory exists but cannot be read.
    pub fn open(dir: &Path) -> Result<Self> {
        let mut accounts = Vec::new();
        if dir.exists() {
            let entries = std::fs::read_dir(dir)?;
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                // `config.json` holds preferences and `auth.json` the admin
                // password digest; neither is a credential file.
                if path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.eq_ignore_ascii_case("config.json")
                            || name.eq_ignore_ascii_case("auth.json")
                    })
                {
                    continue;
                }
                match std::fs::read_to_string(&path) {
                    Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
                        Ok(value) => {
                            let mut account = Account::from_json(&value);
                            account.path = Some(path.clone());
                            accounts.push(account);
                        }
                        Err(err) => {
                            tracing::warn!(
                                "skipping malformed credential {}: {err}",
                                path.display()
                            );
                        }
                    },
                    Err(err) => {
                        tracing::warn!("skipping unreadable credential {}: {err}", path.display());
                    }
                }
            }
        }
        accounts.retain(|account| {
            if account.uid.is_empty() {
                tracing::warn!(
                    "skipping credential {}: it has no uid and no access token to read one from",
                    account
                        .path
                        .as_deref()
                        .map_or_else(|| "<unknown>".to_owned(), |path| path.display().to_string())
                );
                false
            } else {
                true
            }
        });
        accounts.sort_by(|a, b| a.uid.cmp(&b.uid));
        accounts.dedup_by(|later, earlier| {
            if later.uid == earlier.uid {
                // Two files claiming the same uid are ambiguous. Keep the one
                // with the newer file mtime so a freshly exported credential
                // is not shadowed by an older file in readdir order.
                let modified = |account: &Account| {
                    account
                        .path
                        .as_ref()
                        .and_then(|path| std::fs::metadata(path).ok())
                        .and_then(|metadata| metadata.modified().ok())
                };
                if let (Some(newer), Some(older)) = (modified(later), modified(earlier))
                    && newer > older
                {
                    std::mem::swap(later, earlier);
                }
                tracing::warn!(
                    "ignoring duplicate credential {} for {}; keeping {}",
                    later
                        .path
                        .as_deref()
                        .map_or_else(|| "<unknown>".to_owned(), |path| path.display().to_string()),
                    later.uid,
                    earlier
                        .path
                        .as_deref()
                        .map_or_else(|| "<unknown>".to_owned(), |path| path.display().to_string())
                );
                true
            } else {
                false
            }
        });
        Ok(Self {
            dir: dir.to_path_buf(),
            accounts,
        })
    }

    /// The directory the store reads and writes.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Every account, in a stable order.
    #[must_use]
    pub fn accounts(&self) -> &[Account] {
        &self.accounts
    }

    /// The accounts that may serve traffic for one region.
    #[must_use]
    pub fn usable(&self, realm: crate::realm::Realm) -> Vec<&Account> {
        self.accounts
            .iter()
            .filter(|account| account.realm_enum() == realm && account.is_ready())
            .collect()
    }

    /// The accounts the welfare cycle may touch.
    #[must_use]
    pub fn task_accounts(&self) -> Vec<&Account> {
        self.accounts
            .iter()
            .filter(|account| account.tasks_enabled && !account.access_token.is_empty())
            .collect()
    }

    /// Looks one account up by uid.
    #[must_use]
    pub fn get(&self, uid: &str) -> Option<&Account> {
        self.accounts.iter().find(|account| account.uid == uid)
    }

    /// Adds or replaces one account, writing it to disk.
    ///
    /// # Errors
    ///
    /// Returns an error when the credential file cannot be written.
    pub fn upsert(&mut self, account: Account) -> Result<()> {
        let mut stored = account;
        if let Some(existing) = self
            .accounts
            .iter()
            .find(|existing| existing.uid == stored.uid)
            .cloned()
        {
            // A re-login or re-import replaces the credential, not the
            // operator's decisions about the account. Preserve the switches,
            // preference, restriction window and history so a fresh token does
            // not silently re-enable a disabled account or erase a restriction.
            stored.enabled = existing.enabled;
            stored.tasks_enabled = existing.tasks_enabled;
            stored.priority = existing.priority;
            stored.restricted_until = existing.restricted_until;
            stored.restricted_set_at = existing.restricted_set_at;
            stored.added_at = existing.added_at;
            stored.last_checkin = existing.last_checkin;
            stored.last_activity_report = existing.last_activity_report;
            stored.welfare = existing.welfare;
            // Keep the file the credential was loaded from; otherwise a
            // re-login writes a second `<uid>.json` and the old file can win
            // the readdir race on the next start.
            stored.path = existing.path;
            if stored.credits.is_none() {
                stored.credits = existing.credits;
            }
            if stored.device_token.is_empty() {
                stored.device_token = existing.device_token;
            }
            if stored.nickname.is_empty() {
                stored.nickname = existing.nickname;
            }
        }
        crate::account::save_to(&mut stored, &self.dir).map_err(Error::from)?;
        match self
            .accounts
            .iter_mut()
            .find(|existing| existing.uid == stored.uid)
        {
            Some(existing) => *existing = stored,
            None => self.accounts.push(stored),
        }
        self.accounts.sort_by(|a, b| a.uid.cmp(&b.uid));
        Ok(())
    }

    /// Adds or replaces one account, but only when it already exists.
    ///
    /// A targeted re-login must not resurrect an account the operator removed
    /// while the browser prompt was open. The existence check and the write
    /// share the store lock, so a concurrent removal cannot slip between them.
    ///
    /// # Errors
    ///
    /// Returns an error when the credential file cannot be written.
    pub fn upsert_existing(&mut self, account: Account) -> Result<bool> {
        if !self
            .accounts
            .iter()
            .any(|existing| existing.uid == account.uid)
        {
            return Ok(false);
        }
        self.upsert(account)?;
        Ok(true)
    }

    /// Rewrites an account that is already in the store.
    ///
    /// # Errors
    ///
    /// Returns an error when the uid is unknown or the write fails.
    pub fn update(&mut self, uid: &str, mutate: impl FnOnce(&mut Account)) -> Result<()> {
        let position = self
            .accounts
            .iter()
            .position(|account| account.uid == uid)
            .ok_or_else(|| Error::Store(format!("no account with uid {uid}")))?;
        let original = self.accounts[position].clone();
        mutate(&mut self.accounts[position]);
        // A writeback that changed nothing must not pay for a serialisation,
        // temp file and fsync. The common healthy `note_success` leaves every
        // field as it was; skipping the save keeps the store lock short and
        // keeps the chat's time-to-first-byte off the disk.
        if self.accounts[position] == original && self.accounts[position].path.is_some() {
            return Ok(());
        }
        if let Err(err) = crate::account::save_to(&mut self.accounts[position], &self.dir) {
            // A failed write must not leave the in-memory store ahead of disk.
            self.accounts[position] = original;
            return Err(Error::from(err));
        }
        Ok(())
    }

    /// Removes one account and deletes its file.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be deleted.
    pub fn remove(&mut self, uid: &str) -> Result<()> {
        let position = self
            .accounts
            .iter()
            .position(|account| account.uid == uid)
            .ok_or_else(|| Error::Store(format!("no account with uid {uid}")))?;
        if let Some(path) = self.accounts[position].path.clone()
            && path.exists()
        {
            // Delete before mutating memory: a failed unlink must not make the
            // account disappear from dispatch while its file stays on disk.
            std::fs::remove_file(path)?;
        }
        self.accounts.remove(position);
        Ok(())
    }

    /// How many accounts are loaded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.accounts.len()
    }

    /// Whether the store holds no accounts.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.accounts.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("wb2api-store-{tag}-{}", std::process::id()))
    }

    fn account(uid: &str) -> Account {
        Account::from_json(&serde_json::json!({
            "uid": uid,
            "realm": "cn",
            "accessToken": format!("tok-{uid}"),
            "refreshToken": format!("ref-{uid}"),
        }))
    }

    #[test]
    fn a_missing_directory_is_an_empty_store() {
        let dir = unique_dir("missing").join("nope");
        let store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open failed: {e}"));
        assert!(store.is_empty());
        assert_eq!(store.len(), 0);
    }

    #[test]
    fn accounts_survive_a_round_trip() {
        let dir = unique_dir("roundtrip");
        let _ = std::fs::remove_dir_all(&dir);
        {
            let mut store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
            store
                .upsert(account("a1"))
                .unwrap_or_else(|e| panic!("upsert: {e}"));
            store
                .upsert(account("b2"))
                .unwrap_or_else(|e| panic!("upsert: {e}"));
        }
        let reopened = AccountStore::open(&dir).unwrap_or_else(|e| panic!("reopen: {e}"));
        assert_eq!(reopened.len(), 2);
        assert_eq!(reopened.get("a1").map(|a| a.uid.as_str()), Some("a1"));
        assert_eq!(reopened.get("b2").map(|a| a.uid.as_str()), Some("b2"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upsert_replaces_rather_than_duplicates() {
        let dir = unique_dir("replace");
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        store
            .upsert(account("a1"))
            .unwrap_or_else(|e| panic!("{e}"));
        let mut changed = account("a1");
        changed.nickname = "renamed".to_owned();
        store.upsert(changed).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(store.len(), 1);
        assert_eq!(
            store.get("a1").map(|a| a.nickname.as_str()),
            Some("renamed")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_mutates_in_place() {
        let dir = unique_dir("update");
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        store
            .upsert(account("a1"))
            .unwrap_or_else(|e| panic!("{e}"));
        store
            .update("a1", |account| account.nickname = "touched".to_owned())
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            store.get("a1").map(|a| a.nickname.as_str()),
            Some("touched")
        );
        let on_disk = AccountStore::open(&dir).unwrap_or_else(|e| panic!("reopen: {e}"));
        assert_eq!(
            on_disk.get("a1").map(|a| a.nickname.as_str()),
            Some("touched")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn updating_an_unknown_uid_is_an_error() {
        let dir = unique_dir("unknown");
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        assert!(store.update("ghost", |_| {}).is_err());
    }

    #[test]
    fn remove_deletes_the_file() {
        let dir = unique_dir("remove");
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        store
            .upsert(account("a1"))
            .unwrap_or_else(|e| panic!("{e}"));
        store.remove("a1").unwrap_or_else(|e| panic!("{e}"));
        assert!(store.is_empty());
        assert!(!dir.join("a1.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_unlink_leaves_the_account_loaded() {
        let dir = unique_dir("remove-fail");
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        store
            .upsert(account("a1"))
            .unwrap_or_else(|e| panic!("{e}"));
        store.accounts[0].path = Some(dir.clone());
        assert!(store.remove("a1").is_err());
        assert!(store.get("a1").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_config_file_is_not_an_account() {
        let dir = unique_dir("config");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(dir.join("config.json"), r#"{"port":9000}"#)
            .unwrap_or_else(|e| panic!("{e}"));
        let store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        assert!(store.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_password_file_is_not_an_account() {
        let dir = unique_dir("auth");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(
            dir.join("auth.json"),
            r#"{"passwordHash":"ab","passwordSalt":"cd","passwordRounds":1000}"#,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        assert!(store.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_malformed_credential_is_skipped_not_fatal() {
        let dir = unique_dir("malformed");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(dir.join("broken.json"), "{not json").unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(
            dir.join("good.json"),
            r#"{"uid":"g1","realm":"cn","accessToken":"t"}"#,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        assert_eq!(store.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn usable_filters_by_readiness() {
        let dir = unique_dir("usable");
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        store
            .upsert(account("cn1"))
            .unwrap_or_else(|e| panic!("{e}"));
        let mut parked = account("cn2");
        parked.enabled = false;
        store.upsert(parked).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(store.usable(crate::realm::Realm::Cn).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_relogin_keeps_the_operators_decisions() {
        let dir = unique_dir("merge");
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        store
            .upsert(account("a1"))
            .unwrap_or_else(|e| panic!("{e}"));
        store
            .update("a1", |stored| {
                stored.enabled = false;
                stored.tasks_enabled = false;
                stored.priority = 7;
                stored.restricted_until = 4_000_000_000.0;
                stored.last_checkin = "2026-01-01".to_owned();
                stored.welfare.day = "2026-12-17".to_owned();
                stored.welfare.done.push("checkin".to_owned());
            })
            .unwrap_or_else(|e| panic!("{e}"));
        let mut fresh = account("a1");
        fresh.access_token = "new-token".to_owned();
        store.upsert(fresh).unwrap_or_else(|e| panic!("{e}"));
        let stored = store.get("a1");
        assert!(stored.is_some_and(|a| !a.enabled && !a.tasks_enabled));
        assert_eq!(stored.map(|a| a.priority), Some(7));
        assert_eq!(stored.map(|a| a.access_token.as_str()), Some("new-token"));
        assert_eq!(
            stored.map(|a| a.restricted_until),
            Some(4_000_000_000.0),
            "a fresh login must not erase an upstream restriction"
        );
        assert_eq!(stored.map(|a| a.last_checkin.as_str()), Some("2026-01-01"));
        assert_eq!(
            stored.map(|a| a.welfare.day.as_str()),
            Some("2026-12-17"),
            "a fresh login must not erase the day's welfare progress"
        );
        assert!(
            stored.is_some_and(|a| a.welfare.done.iter().any(|name| name == "checkin")),
            "welfare successes must survive a re-login"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_credential_keeps_the_file_name_it_was_loaded_from() {
        let dir = unique_dir("seeded");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        let seeded = dir.join("seeded.json");
        let value = account("a1").to_json();
        std::fs::write(
            &seeded,
            serde_json::to_string_pretty(&value).unwrap_or_default(),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let mut store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        store
            .update("a1", |stored| stored.nickname = "renamed".to_owned())
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(seeded.exists(), "the original file must still exist");
        assert!(
            !dir.join("a1.json").exists(),
            "a second file for the same uid must not be created"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_existing_only_upsert_does_not_resurrect_a_removed_account() {
        let dir = unique_dir("upsert-existing");
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        store
            .upsert(account("a1"))
            .unwrap_or_else(|e| panic!("{e}"));
        let mut fresh = account("a1");
        fresh.access_token = "new-token".to_owned();
        assert!(
            store
                .upsert_existing(fresh)
                .unwrap_or_else(|e| panic!("{e}")),
            "an existing account is replaced"
        );
        assert_eq!(
            store.get("a1").map(|a| a.access_token.as_str()),
            Some("new-token")
        );

        // The operator removes it while a browser prompt is still open.
        store.remove("a1").unwrap_or_else(|e| panic!("{e}"));
        let mut late = account("a1");
        late.access_token = "late-token".to_owned();
        assert!(
            !store
                .upsert_existing(late)
                .unwrap_or_else(|e| panic!("{e}")),
            "a removed account is not re-added"
        );
        assert!(store.get("a1").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_relogin_keeps_the_loaded_file_and_replaces_its_contents() {
        let dir = unique_dir("seeded-upsert");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        let seeded = dir.join("seeded.json");
        std::fs::write(
            &seeded,
            serde_json::to_string(&account("a1").to_json()).unwrap_or_default(),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let mut store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        let mut fresh = account("a1");
        fresh.access_token = "new-token".to_owned();
        store.upsert(fresh).unwrap_or_else(|e| panic!("{e}"));

        let files: Vec<String> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{e}"))
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files, vec!["seeded.json".to_owned()]);

        let reopened = AccountStore::open(&dir).unwrap_or_else(|e| panic!("reopen: {e}"));
        assert_eq!(
            reopened.get("a1").map(|entry| entry.access_token.as_str()),
            Some("new-token")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn junk_and_duplicate_credentials_are_skipped() {
        let dir = unique_dir("junk");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(dir.join("junk.json"), "{}").unwrap_or_else(|e| panic!("{e}"));
        let one = account("same");
        std::fs::write(
            dir.join("one.json"),
            serde_json::to_string(&one.to_json()).unwrap_or_default(),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(
            dir.join("two.json"),
            serde_json::to_string(&one.to_json()).unwrap_or_default(),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        assert_eq!(store.len(), 1, "one account for the shared uid");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
