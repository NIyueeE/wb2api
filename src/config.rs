//! Runtime settings, resolved from the environment.
//!
//! The operator-facing surface is intentionally small: where to bind, the two
//! key sets, browser origins, the advertised model list, the pool mode, whether
//! automation runs, and the run-wide chat cap. Everything else in [`Settings`]
//! is an internal constant carried as a field so tests can exercise limits
//! without a network or a huge body; those internal fields have no environment
//! variable or `config.json` key and are deliberately not reported as knobs.
//!
//! Environment variables win over an optional `config.json` inside the accounts
//! directory, so secrets can stay in the environment while preferences live in
//! the file.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::pool::PoolMode;

/// The background welfare loop's fixed hour windows.
///
/// Each field lists the local hours (0–23) at which the matching routine may
/// run. These are internal defaults, not operator configuration: the operator
/// pauses the routines with `WB_WELFARE_ENABLED=false`, lets auto mode's credit
/// sweep follow `WB_POOL_MODE`, or triggers a cycle by hand with
/// `POST /admin/welfare`.
#[derive(Debug, Clone)]
pub struct SchedulerSettings {
    /// Hours at which the daily check-in and activity report may run.
    pub checkin_hours: Vec<u32>,
    /// Hours at which the cat travel and buddy box may run.
    pub travel_hours: Vec<u32>,
    /// Hours at which token keep-alive may run.
    pub keepalive_hours: Vec<u32>,
    /// Hours at which the night-owl growth task may run.
    pub cat_hours: Vec<u32>,
}

impl Default for SchedulerSettings {
    fn default() -> Self {
        Self {
            checkin_hours: vec![0, 8],
            travel_hours: vec![1, 9],
            keepalive_hours: vec![2],
            cat_hours: vec![1],
        }
    }
}

/// Everything the gateway needs to run.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The interface the HTTP server binds.
    pub host: String,
    /// The port the HTTP server binds.
    pub port: u16,
    /// The directory holding credential files and `config.json`.
    pub accounts_dir: PathBuf,
    /// Accepted bearer tokens; empty means "no key required".
    pub api_keys: Vec<String>,
    /// Accepted bearer tokens on the admin routes; empty means only a session
    /// can open them.
    pub admin_keys: Vec<String>,
    /// The origins a browser page may call the gateway from; empty means "same
    /// origin only", which is what a gateway with no panel is.
    pub cors_origins: Vec<String>,
    /// The models the public route advertises; empty means "all of them".
    ///
    /// This is a display list, not an access rule: a model that is not
    /// advertised still works when a client calls it by id.
    pub advertised_models: Vec<String>,
    /// How many chat requests may be in flight at once (`WB_MAX_CONCURRENT_CHAT`).
    /// Zero disables the global cap; per-account slots still apply.
    pub max_concurrent_chat: usize,
    /// Internal: the largest JSON request body the API will read, in bytes
    /// (16 MiB). There is no configuration key; an operator needing a huge
    /// body uses a streaming/compact flow instead.
    pub max_payload_bytes: usize,
    /// Internal: how long a request waits for a free per-account slot (20s).
    pub account_slot_wait: Duration,
    /// Internal: the pause between two upstream calls (1s anti-bot floor).
    pub welfare_gap: Duration,
    /// Internal: how long a fetched model catalogue stays fresh (5 minutes).
    pub models_cache_ttl: Duration,
    /// How the pool orders accounts for new conversations (`WB_POOL_MODE`).
    pub pool_mode: PoolMode,
    /// Internal: how often auto mode checks credit snapshots (12 hours).
    pub credits_refresh: Duration,
    /// Internal: how long an admin session lives after a password login (12h).
    pub session_ttl: Duration,
    /// Shared welfare switch; read with [`Settings::welfare_enabled`] and
    /// written with [`Settings::set_welfare_enabled`]. Public only because
    /// `Settings` uses struct-update construction in tests; use the methods.
    pub welfare_switch: Arc<AtomicBool>,
    /// Internal: the fixed hour windows of the welfare loop.
    pub scheduler: SchedulerSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_owned(),
            port: 8788,
            accounts_dir: PathBuf::from("accounts"),
            api_keys: Vec::new(),
            admin_keys: Vec::new(),
            cors_origins: Vec::new(),
            advertised_models: Vec::new(),
            max_concurrent_chat: 8,
            max_payload_bytes: 16 * 1024 * 1024,
            account_slot_wait: Duration::from_secs(20),
            welfare_gap: Duration::from_millis(1000),
            models_cache_ttl: Duration::from_secs(300),
            pool_mode: PoolMode::Auto,
            credits_refresh: Duration::from_hours(12),
            session_ttl: crate::session::DEFAULT_SESSION_TTL,
            welfare_switch: Arc::new(AtomicBool::new(true)),
            scheduler: SchedulerSettings::default(),
        }
    }
}

impl Settings {
    /// Reads the environment on top of the defaults.
    ///
    /// `accounts_dir` is resolved first because `config.json` lives inside it.
    #[must_use]
    pub fn from_env() -> Self {
        let accounts_dir = std::env::var_os("WB_ACCOUNTS_DIR")
            .map_or_else(|| PathBuf::from("accounts"), PathBuf::from);
        Self::from_env_with_accounts_dir(accounts_dir)
    }

    /// Reads the environment and the `config.json` from an explicit directory.
    ///
    /// The command line can choose the accounts directory before this runs, so
    /// the file that is loaded and the directory that later stores credentials
    /// are always the same one.
    #[must_use]
    pub fn from_env_with_accounts_dir(accounts_dir: PathBuf) -> Self {
        let mut settings = Self {
            accounts_dir,
            ..Self::default()
        };
        settings.apply_config_file();
        settings.apply_env();
        // Panel-saved preferences are the primary configuration entry for the
        // fields the panel manages; environment/config seeded them first.
        crate::panel::apply_saved_settings(&mut settings);
        settings
    }

    /// Whether the daily welfare routines are enabled right now.
    #[must_use]
    pub fn welfare_enabled(&self) -> bool {
        self.welfare_switch.load(Ordering::Relaxed)
    }

    /// Enables or pauses the daily welfare routines immediately.
    pub fn set_welfare_enabled(&self, enabled: bool) {
        self.welfare_switch.store(enabled, Ordering::Relaxed);
    }

    /// The socket address the server binds.
    #[must_use]
    pub fn bind_address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// The path of the optional JSON configuration file.
    #[must_use]
    pub fn config_path(&self) -> PathBuf {
        self.accounts_dir.join("config.json")
    }

    /// Layers a `config.json` on top of the defaults.
    fn apply_config_file(&mut self) {
        let path = self.config_path();
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(value) => {
                if let Some(object) = value.as_object() {
                    for (key, value) in object {
                        self.set(key, value);
                    }
                }
            }
            Err(err) => {
                tracing::warn!("ignoring malformed {}: {err}", path.display());
            }
        }
    }

    /// Layers the environment on top of the file.
    fn apply_env(&mut self) {
        if let Some(value) = env_string("WB_HOST") {
            self.host = value;
        }
        if let Some(value) = env_u16("WB_PORT") {
            self.port = value;
        }
        if let Some(value) = env_string("WB_API_KEYS") {
            self.api_keys = value
                .split(',')
                .map(|key| key.trim().to_owned())
                .filter(|key| !key.is_empty())
                .collect();
        }
        if let Some(value) = env_string("WB_ADMIN_KEYS") {
            self.admin_keys = value
                .split(',')
                .map(|key| key.trim().to_owned())
                .filter(|key| !key.is_empty())
                .collect();
        }
        if let Some(value) = env_string("WB_MODELS") {
            self.advertised_models = value
                .split(',')
                .map(|model| model.trim().to_owned())
                .filter(|model| !model.is_empty())
                .collect();
        }
        if let Some(value) = env_string("WB_CORS_ORIGINS") {
            self.cors_origins = value
                .split(',')
                .map(|origin| origin.trim().to_owned())
                .filter(|origin| !origin.is_empty())
                .collect();
        }
        if let Some(value) = env_usize("WB_MAX_CONCURRENT_CHAT") {
            self.max_concurrent_chat = value;
        }
        if let Some(value) = env_string("WB_POOL_MODE") {
            if let Some(mode) = PoolMode::parse(&value) {
                self.pool_mode = mode;
            } else {
                tracing::warn!("ignoring unknown WB_POOL_MODE {value:?}: expected manual or auto");
            }
        }
        if let Some(value) = env_bool("WB_WELFARE_ENABLED") {
            self.set_welfare_enabled(value);
        }
    }

    /// Applies one key from `config.json`; unknown keys are ignored so an older
    /// file keeps working against a newer binary.
    fn set(&mut self, key: &str, value: &serde_json::Value) {
        match key {
            "host" => {
                if let Some(text) = value.as_str() {
                    text.clone_into(&mut self.host);
                }
            }
            "port" => {
                if let Some(port) = value.as_u64() {
                    self.port = u16::try_from(port).unwrap_or(self.port);
                }
            }
            "api_keys" => {
                if let Some(list) = value.as_array() {
                    self.api_keys = list
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect();
                }
            }
            "admin_keys" => {
                if let Some(list) = value.as_array() {
                    self.admin_keys = list
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect();
                }
            }
            "models" | "advertised_models" => {
                if let Some(list) = value.as_array() {
                    self.advertised_models = list
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect();
                }
            }
            "cors_origins" => {
                if let Some(list) = value.as_array() {
                    self.cors_origins = list
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect();
                }
            }
            "max_concurrent_chat" => {
                if let Some(count) = value.as_u64() {
                    self.max_concurrent_chat =
                        usize::try_from(count).unwrap_or(self.max_concurrent_chat);
                }
            }
            "pool_mode" => {
                if let Some(mode) = value.as_str().and_then(PoolMode::parse) {
                    self.pool_mode = mode;
                } else if let Some(text) = value.as_str() {
                    tracing::warn!("ignoring unknown pool_mode {text:?}: expected manual or auto");
                }
            }
            "welfare_enabled" => {
                if let Some(flag) = value.as_bool() {
                    self.set_welfare_enabled(flag);
                }
            }
            _ => {}
        }
    }
}

/// Reads a `WB_`-prefixed string variable.
fn env_string(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// Reads a `WB_`-prefixed integer variable, ignoring unparsable values.
fn env_u16(name: &str) -> Option<u16> {
    env_string(name).and_then(|value| value.trim().parse().ok())
}

/// Reads a `WB_`-prefixed integer variable, ignoring unparsable values.
fn env_usize(name: &str) -> Option<usize> {
    env_string(name).and_then(|value| value.trim().parse().ok())
}

/// Reads a `WB_`-prefixed boolean variable.
fn env_bool(name: &str) -> Option<bool> {
    env_string(name).map(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_bind_the_documented_address() {
        let settings = Settings::default();
        assert_eq!(settings.bind_address(), "127.0.0.1:8788");
        assert_eq!(settings.accounts_dir, PathBuf::from("accounts"));
        assert!(settings.welfare_enabled());
        assert_eq!(settings.max_concurrent_chat, 8);
        assert_eq!(settings.pool_mode, PoolMode::Auto);
        assert_eq!(settings.credits_refresh, Duration::from_hours(12));
    }

    #[test]
    fn unknown_config_keys_are_ignored() {
        let mut settings = Settings::default();
        settings.set("something_from_the_future", &serde_json::json!(42));
        assert_eq!(settings.port, 8788);
    }

    #[test]
    fn config_values_are_typed() {
        let mut settings = Settings::default();
        settings.set("port", &serde_json::json!(9000));
        settings.set("host", &serde_json::json!("0.0.0.0"));
        settings.set("welfare_enabled", &serde_json::json!(false));
        settings.set("api_keys", &serde_json::json!(["k1", "k2"]));
        settings.set("models", &serde_json::json!(["hy3", "glm-5*"]));
        settings.set("max_concurrent_chat", &serde_json::json!(16));
        assert_eq!(settings.port, 9000);
        assert_eq!(settings.host, "0.0.0.0");
        assert!(!settings.welfare_enabled());
        assert_eq!(settings.api_keys, vec!["k1".to_owned(), "k2".to_owned()]);
        assert_eq!(
            settings.advertised_models,
            vec!["hy3".to_owned(), "glm-5*".to_owned()]
        );
        assert_eq!(settings.max_concurrent_chat, 16);
    }

    #[test]
    fn a_wrong_type_leaves_the_default() {
        let mut settings = Settings::default();
        settings.set("port", &serde_json::json!("not-a-number"));
        assert_eq!(settings.port, 8788);
    }

    #[test]
    fn the_admin_keys_are_their_own_set() {
        // Deliberately no fallback to the API keys: a key that spends a chat is
        // not a key that imports and retires accounts.
        let mut settings = Settings::default();
        assert_eq!(settings.admin_keys.len(), 0);
        settings.api_keys = vec!["chat-key".to_owned()];
        assert!(
            settings.admin_keys.is_empty(),
            "an API key is not an admin key"
        );
        settings.admin_keys = vec!["admin-only".to_owned()];
        assert_eq!(settings.admin_keys, ["admin-only".to_owned()]);
    }

    #[test]
    fn the_session_ttl_has_a_bounded_default() {
        let settings = Settings::default();
        assert_eq!(settings.session_ttl, crate::session::DEFAULT_SESSION_TTL);
        assert!(settings.session_ttl.as_secs() >= 60);
        assert!(settings.session_ttl.as_secs() <= 7 * 24 * 3600);
    }

    #[test]
    fn internal_tunables_have_no_config_key() {
        let mut settings = Settings::default();
        let before = settings.clone();
        for (key, value) in [
            ("max_payload_bytes", serde_json::json!(1)),
            ("models_cache_ttl_secs", serde_json::json!(1)),
            ("session_ttl_secs", serde_json::json!(1)),
            ("welfare_gap_secs", serde_json::json!(0.0)),
            ("credits_refresh_secs", serde_json::json!(1)),
            ("checkin_hours", serde_json::json!([3])),
            ("travel_hours", serde_json::json!([3])),
            ("keepalive_hours", serde_json::json!([3])),
            ("cat_hours", serde_json::json!([3])),
        ] {
            settings.set(key, &value);
        }
        assert_eq!(settings.max_payload_bytes, before.max_payload_bytes);
        assert_eq!(settings.models_cache_ttl, before.models_cache_ttl);
        assert_eq!(settings.session_ttl, before.session_ttl);
        assert_eq!(settings.welfare_gap, before.welfare_gap);
        assert_eq!(settings.credits_refresh, before.credits_refresh);
        assert_eq!(
            settings.scheduler.checkin_hours,
            before.scheduler.checkin_hours
        );
        assert_eq!(
            settings.scheduler.travel_hours,
            before.scheduler.travel_hours
        );
        assert_eq!(
            settings.scheduler.keepalive_hours,
            before.scheduler.keepalive_hours
        );
        assert_eq!(settings.scheduler.cat_hours, before.scheduler.cat_hours);
    }

    #[test]
    fn the_pool_mode_and_model_list_are_configurable() {
        let mut settings = Settings::default();
        settings.set("pool_mode", &serde_json::json!("manual"));
        settings.set("advertised_models", &serde_json::json!(["hy3"]));
        assert_eq!(settings.pool_mode, PoolMode::Manual);
        assert_eq!(settings.advertised_models, vec!["hy3".to_owned()]);
        settings.set("pool_mode", &serde_json::json!("not-a-mode"));
        assert_eq!(
            settings.pool_mode,
            PoolMode::Manual,
            "an invalid value is ignored"
        );
        assert_eq!(PoolMode::parse(" MANUAL "), Some(PoolMode::Manual));
        assert_eq!(PoolMode::parse("auto"), Some(PoolMode::Auto));
        assert_eq!(PoolMode::parse("automatic"), Some(PoolMode::Auto));
        assert_eq!(PoolMode::parse("none"), None);
    }

    #[test]
    fn admin_keys_come_from_the_environment() {
        let mut settings = Settings::default();
        settings.apply_env();
        // `WB_ADMIN_KEYS` is not set in the test environment, so the fallback
        // holds: an unset variable must not look like an empty key list.
        assert_eq!(settings.admin_keys.len(), 0);
    }

    #[test]
    fn an_explicit_accounts_dir_reads_its_config_file() {
        let dir = std::env::temp_dir().join(format!("wb2api-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("{err}"));
        std::fs::write(
            dir.join("config.json"),
            r#"{"pool_mode":"manual","models":["hy3"],"session_ttl_secs":12345}"#,
        )
        .unwrap_or_else(|err| panic!("{err}"));
        let settings = Settings::from_env_with_accounts_dir(dir.clone());
        assert_eq!(settings.pool_mode, PoolMode::Manual);
        assert_eq!(settings.advertised_models, vec!["hy3".to_owned()]);
        assert_eq!(
            settings.session_ttl,
            crate::session::DEFAULT_SESSION_TTL,
            "an internal field has no config key"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
