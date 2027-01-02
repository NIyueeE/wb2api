//! State owned by the control panel: managed API keys and saved preferences.
//!
//! A first start needs no configuration file. The operator logs in with the
//! one-time password, and whatever the panel saves lives in
//! `accounts/panel/settings.json`, written atomically with owner-only
//! permissions. The optional `config.json` and environment remain bootstrap
//! and deployment settings; for the three panel-managed preferences
//! (`models`, `pool_mode`, `welfare_enabled`) a saved panel value wins over
//! those seeds.
//!
//! API keys created here are additive with the static `WB_API_KEYS` /
//! `config.json` keys. Only the key's creation response carries the complete
//! value; listings return a short preview, and revocation is by stable id.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::config::Settings;
use crate::error::{Error, Result};
use crate::pool::PoolMode;

/// The directory under the accounts directory that holds panel state.
const PANEL_DIR: &str = "panel";
/// The file name inside [`PANEL_DIR`].
const SETTINGS_FILE: &str = "settings.json";
/// Longest API-key label kept; a longer name is truncated.
const MAX_KEY_NAME_CHARS: usize = 64;
/// How many leading characters of a key a listing shows.
const PREVIEW_HEAD: usize = 7;
/// How many trailing characters of a key a listing shows.
const PREVIEW_TAIL: usize = 4;

/// The path of the panel-managed settings file inside an accounts directory.
#[must_use]
pub fn settings_path(accounts_dir: &Path) -> PathBuf {
    accounts_dir.join(PANEL_DIR).join(SETTINGS_FILE)
}

/// One API key created through the panel.
///
/// `key` is the complete secret and is only returned by the creation call;
/// listings expose [`ManagedApiKey::preview`] instead.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedApiKey {
    /// Stable id used to revoke the key.
    pub id: String,
    /// Operator-facing label.
    pub name: String,
    /// Complete bearer token, persisted in the owner-only settings file.
    pub key: String,
    /// Unix seconds when the key was created.
    pub created_at: i64,
}

impl ManagedApiKey {
    /// A short form safe for a listing.
    #[must_use]
    pub fn preview(&self) -> String {
        let chars: Vec<char> = self.key.chars().collect();
        if chars.len() <= PREVIEW_HEAD + PREVIEW_TAIL + 1 {
            return "…".to_owned();
        }
        let head: String = chars.iter().take(PREVIEW_HEAD).collect();
        let tail: String = chars.iter().skip(chars.len() - PREVIEW_TAIL).collect();
        format!("{head}…{tail}")
    }

    /// The listing view, without the secret.
    #[must_use]
    pub fn public_view(&self) -> ApiKeyView {
        ApiKeyView {
            id: self.id.clone(),
            name: self.name.clone(),
            preview: self.preview(),
            created_at: self.created_at,
        }
    }
}

/// The panel-facing view of one managed API key.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiKeyView {
    /// Stable id used to revoke the key.
    pub id: String,
    /// Operator-facing label.
    pub name: String,
    /// Masked preview; never the complete secret.
    pub preview: String,
    /// Unix seconds when the key was created.
    pub created_at: i64,
}

/// Everything the panel has saved.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PanelState {
    /// Keys created through the panel. `None` means the panel has never
    /// managed API keys (so an empty static set leaves the API open); `Some`
    /// records that key checking is in force, even if every key is later
    /// revoked.
    pub api_keys: Option<Vec<ManagedApiKey>>,
    /// Saved advertised-model list; `Some([])` means advertise everything.
    pub models: Option<Vec<String>>,
    /// Saved selection mode.
    pub pool_mode: Option<PoolMode>,
    /// Saved welfare switch.
    pub welfare_enabled: Option<bool>,
}

/// The panel state file and its live in-memory copy.
#[derive(Debug)]
pub struct PanelStore {
    path: PathBuf,
    state: Mutex<PanelState>,
    /// Whether the state file existed but could not be read or parsed at load
    /// time. A corrupt state must fail closed for API auth rather than look
    /// like a fresh install with no managed keys; the bad file is preserved as
    /// `<name>.corrupt` before the first recovery write.
    corrupt: AtomicBool,
}

impl PanelStore {
    /// Loads panel state from an accounts directory.
    ///
    /// A missing file is a fresh install. A malformed or unreadable file is
    /// reported and left untouched until the next successful save, but the
    /// store fails closed for API-key checking: an operator who relied on
    /// panel-managed keys must not find the API open merely because the file
    /// could not be read.
    #[must_use]
    pub fn open(accounts_dir: &Path) -> Self {
        let path = settings_path(accounts_dir);
        let mut corrupt = false;
        let state = match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<PanelState>(&text) {
                Ok(state) => state,
                Err(err) => {
                    tracing::warn!("ignoring malformed panel state {}: {err}", path.display());
                    corrupt = true;
                    PanelState::default()
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => PanelState::default(),
            Err(err) => {
                tracing::warn!("cannot read panel state {}: {err}", path.display());
                corrupt = true;
                PanelState::default()
            }
        };
        Self {
            path,
            state: Mutex::new(state),
            corrupt: AtomicBool::new(corrupt),
        }
    }

    /// The path this store persists to.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A copy of the current panel state.
    ///
    /// # Errors
    ///
    /// Returns an error when the state lock is poisoned.
    pub fn snapshot(&self) -> Result<PanelState> {
        self.state
            .lock()
            .map(|state| state.clone())
            .map_err(|_| Error::Store("the panel settings lock is poisoned".to_owned()))
    }

    /// Applies the saved panel preferences over resolved bootstrap settings.
    pub fn apply_to(&self, settings: &mut Settings) {
        let Ok(state) = self.snapshot() else {
            return;
        };
        if let Some(models) = state.models {
            settings.advertised_models = models;
        }
        if let Some(mode) = state.pool_mode {
            settings.pool_mode = mode;
        }
        if let Some(enabled) = state.welfare_enabled {
            settings.set_welfare_enabled(enabled);
        }
    }

    /// Saves any of the three panel-managed preferences in one atomic write.
    ///
    /// `None` leaves a field untouched; `Some` records the panel as its
    /// authority from the next start on.
    ///
    /// # Errors
    ///
    /// Returns an error when the state lock is poisoned or the file cannot be
    /// written. The in-memory state is left unchanged on a failed write.
    pub fn set_preferences(
        &self,
        models: Option<Vec<String>>,
        pool_mode: Option<PoolMode>,
        welfare_enabled: Option<bool>,
    ) -> Result<()> {
        if models.is_none() && pool_mode.is_none() && welfare_enabled.is_none() {
            return Ok(());
        }
        self.update(|state| {
            if let Some(models) = models {
                state.models = Some(models);
            }
            if let Some(mode) = pool_mode {
                state.pool_mode = Some(mode);
            }
            if let Some(enabled) = welfare_enabled {
                state.welfare_enabled = Some(enabled);
            }
            Ok(())
        })
    }

    /// Saves one advertised-model list.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`PanelStore::set_preferences`].
    pub fn set_models(&self, models: Vec<String>) -> Result<()> {
        self.set_preferences(Some(models), None, None)
    }

    /// Saves one pool mode.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`PanelStore::set_preferences`].
    pub fn set_pool_mode(&self, mode: PoolMode) -> Result<()> {
        self.set_preferences(None, Some(mode), None)
    }

    /// Saves the welfare switch.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`PanelStore::set_preferences`].
    pub fn set_welfare_enabled(&self, enabled: bool) -> Result<()> {
        self.set_preferences(None, None, Some(enabled))
    }

    /// Whether the panel has taken over API-key checking.
    ///
    /// True after the first key is created and stays true if the last key is
    /// later revoked: revoking every key closes the API rather than silently
    /// reopening it.
    #[must_use]
    pub fn api_keys_managed(&self) -> bool {
        self.corrupt.load(Ordering::Relaxed)
            || self
                .state
                .lock()
                .map_or(true, |state| state.api_keys.is_some())
    }

    /// How many managed API keys exist.
    #[must_use]
    pub fn managed_key_count(&self) -> usize {
        self.state
            .lock()
            .map_or(0, |state| state.api_keys.as_ref().map_or(0, Vec::len))
    }

    /// Whether a presented key matches one managed key, in constant time.
    #[must_use]
    pub fn api_key_valid(&self, supplied: &str) -> bool {
        if supplied.is_empty() {
            return false;
        }
        self.state.lock().is_ok_and(|state| {
            state.api_keys.as_ref().is_some_and(|keys| {
                keys.iter().any(|entry| {
                    crate::password::constant_time_eq(supplied.as_bytes(), entry.key.as_bytes())
                })
            })
        })
    }

    /// All managed keys in masked listing form.
    ///
    /// # Errors
    ///
    /// Returns an error when the state lock is poisoned.
    pub fn api_key_views(&self) -> Result<Vec<ApiKeyView>> {
        self.state
            .lock()
            .map(|state| {
                state
                    .api_keys
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .map(ManagedApiKey::public_view)
                    .collect()
            })
            .map_err(|_| Error::Store("the panel settings lock is poisoned".to_owned()))
    }

    /// Creates a managed API key and returns its complete value once.
    ///
    /// # Errors
    ///
    /// Returns an error when the state cannot be persisted.
    pub fn create_api_key(&self, name: Option<&str>) -> Result<ManagedApiKey> {
        let name = clean_key_name(name);
        self.update(|state| {
            let (id, key) = loop {
                let id = format!(
                    "key_{}",
                    Uuid::new_v4()
                        .simple()
                        .to_string()
                        .chars()
                        .take(12)
                        .collect::<String>()
                );
                let key = format!("wb_{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
                if !state
                    .api_keys
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .any(|entry| entry.id == id || entry.key == key)
                {
                    break (id, key);
                }
            };
            let entry = ManagedApiKey {
                id,
                name: name.clone(),
                key,
                created_at: crate::throttle::now_secs(),
            };
            state
                .api_keys
                .get_or_insert_with(Vec::new)
                .push(entry.clone());
            Ok(entry)
        })
    }

    /// Revokes one managed key by id; returns whether it existed.
    ///
    /// # Errors
    ///
    /// Returns an error when the state cannot be persisted.
    pub fn revoke_api_key(&self, id: &str) -> Result<bool> {
        let exists = self.state.lock().is_ok_and(|state| {
            state
                .api_keys
                .as_deref()
                .is_some_and(|keys| keys.iter().any(|entry| entry.id == id))
        });
        if !exists {
            return Ok(false);
        }
        self.update(|state| {
            let Some(keys) = state.api_keys.as_mut() else {
                return Ok(false);
            };
            let before = keys.len();
            keys.retain(|entry| entry.id != id);
            Ok(keys.len() != before)
        })
    }

    /// Mutates a copy, persists it, and only then swaps it into memory.
    fn update<T>(&self, change: impl FnOnce(&mut PanelState) -> Result<T>) -> Result<T> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| Error::Store("the panel settings lock is poisoned".to_owned()))?;
        let mut next = guard.clone();
        let outcome = change(&mut next)?;
        let bytes = serde_json::to_vec_pretty(&next)?;
        // Recovering from a corrupt state: keep the unreadable file beside the
        // new one instead of silently overwriting the only copy of what the
        // operator had (including any managed keys it still held).
        if self.corrupt.load(Ordering::Relaxed) && self.path.exists() {
            let backup = self.path.with_extension("json.corrupt");
            std::fs::rename(&self.path, &backup).map_err(|err| {
                Error::Io(std::io::Error::other(format!(
                    "cannot preserve the corrupt panel state as {}: {err}",
                    backup.display()
                )))
            })?;
        }
        crate::storage::write_atomic(&self.path, &bytes)?;
        *guard = next;
        self.corrupt.store(false, Ordering::Relaxed);
        Ok(outcome)
    }
}

/// Applies panel-saved preferences over already-resolved bootstrap settings.
///
/// Called at the end of settings resolution so a value saved by the panel
/// survives a restart and wins over environment/`config.json` seeds for the
/// three panel-managed fields.
pub fn apply_saved_settings(settings: &mut Settings) {
    PanelStore::open(&settings.accounts_dir).apply_to(settings);
}

/// Cleans one operator-supplied key label.
fn clean_key_name(raw: Option<&str>) -> String {
    let name = raw.unwrap_or_default().trim();
    if name.is_empty() {
        return "API key".to_owned();
    }
    name.chars().take(MAX_KEY_NAME_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "wb2api-panel-{tag}-{}-{}",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn created_keys_are_listed_masked_and_validated() {
        let dir = temp_dir("keys");
        let store = PanelStore::open(&dir);
        assert!(!store.api_keys_managed());
        let created = store
            .create_api_key(Some("  laptop  "))
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(created.name, "laptop");
        assert!(created.key.starts_with("wb_"));
        assert!(store.api_keys_managed());
        assert!(store.api_key_valid(&created.key));
        assert!(!store.api_key_valid("wb_wrong"));
        let views = store.api_key_views().unwrap_or_default();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].id, created.id);
        assert_eq!(views[0].name, "laptop");
        assert!(views[0].preview.contains('…'));
        assert_ne!(views[0].preview, created.key);
        assert!(
            !serde_json::to_string(&views)
                .unwrap_or_default()
                .contains(&created.key)
        );

        // Reopening reloads the key from disk and validates it.
        let reopened = PanelStore::open(&dir);
        assert!(reopened.api_key_valid(&created.key));
        assert_eq!(reopened.managed_key_count(), 1);
        assert!(
            reopened
                .revoke_api_key(&created.id)
                .unwrap_or_else(|err| panic!("{err}"))
        );
        assert!(
            reopened.api_keys_managed(),
            "revoking every key stays closed"
        );
        assert!(!reopened.api_key_valid(&created.key));
        assert!(!reopened.revoke_api_key("missing").unwrap_or(true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn the_panel_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = temp_dir("mode");
        let store = PanelStore::open(&dir);
        store
            .set_preferences(Some(vec!["hy3".to_owned()]), None, None)
            .unwrap_or_else(|err| panic!("{err}"));
        let mode = std::fs::metadata(store.path())
            .unwrap_or_else(|err| panic!("{err}"))
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_panel_state_overrides_config_and_environment_seeds() {
        let dir = temp_dir("override");
        std::fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("{err}"));
        std::fs::write(
            dir.join("config.json"),
            r#"{"models":["seed-model"],"pool_mode":"auto","welfare_enabled":true}"#,
        )
        .unwrap_or_else(|err| panic!("{err}"));
        let store = PanelStore::open(&dir);
        store
            .set_preferences(
                Some(vec!["glm-5*".to_owned()]),
                Some(PoolMode::Manual),
                Some(false),
            )
            .unwrap_or_else(|err| panic!("{err}"));

        let settings = Settings::from_env_with_accounts_dir(dir.clone());
        assert_eq!(settings.advertised_models, vec!["glm-5*".to_owned()]);
        assert_eq!(settings.pool_mode, PoolMode::Manual);
        assert!(!settings.welfare_enabled());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_state_is_ignored_instead_of_preventing_startup() {
        let dir = temp_dir("malformed");
        let path = settings_path(&dir);
        std::fs::create_dir_all(path.parent().unwrap_or(&dir))
            .unwrap_or_else(|err| panic!("{err}"));
        std::fs::write(&path, "{not json").unwrap_or_else(|err| panic!("{err}"));
        let store = PanelStore::open(&dir);
        assert!(
            store.api_keys_managed(),
            "a corrupt state must fail closed, not look like a fresh install"
        );
        assert_eq!(store.managed_key_count(), 0);
        // The first successful write recovers, preserving the bad file.
        store
            .set_preferences(Some(vec!["glm-5*".to_owned()]), None, None)
            .unwrap_or_else(|err| panic!("{err}"));
        assert!(path.with_extension("json.corrupt").exists());
        let reopened = PanelStore::open(&dir);
        assert!(!reopened.api_keys_managed());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
