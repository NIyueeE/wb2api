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
                if matches!(
                    path.file_name().and_then(|n| n.to_str()),
                    Some("config.json" | "auth.json")
                ) {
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
        accounts.sort_by(|a, b| a.uid.cmp(&b.uid));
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
        mutate(&mut self.accounts[position]);
        let account = self.accounts[position].clone();
        crate::account::save_to(&mut self.accounts[position], &self.dir).map_err(Error::from)?;
        let _ = account;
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
        let account = self.accounts.remove(position);
        if let Some(path) = account.path
            && path.exists()
        {
            std::fs::remove_file(path)?;
        }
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
    fn usable_filters_by_realm_and_readiness() {
        let dir = unique_dir("usable");
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = AccountStore::open(&dir).unwrap_or_else(|e| panic!("open: {e}"));
        store
            .upsert(account("cn1"))
            .unwrap_or_else(|e| panic!("{e}"));
        store
            .upsert(Account::from_json(&serde_json::json!({
                "uid": "intl1", "realm": "intl", "accessToken": "t",
            })))
            .unwrap_or_else(|e| panic!("{e}"));
        let mut parked = account("cn2");
        parked.enabled = false;
        store.upsert(parked).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(store.usable(crate::realm::Realm::Cn).len(), 1);
        assert_eq!(store.usable(crate::realm::Realm::Intl).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
