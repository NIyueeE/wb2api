//! Runtime settings, resolved from the environment.
//!
//! Every setting has a `WB_`-prefixed environment variable and a default, so a
//! bare `wb2api serve` works with no configuration file at all. An optional
//! `config.json` inside the accounts directory is read first and the environment
//! wins on top, which keeps secrets in the environment and preferences in the
//! file.

use std::path::PathBuf;
use std::time::Duration;

use crate::pool::PoolMode;

/// The background welfare loop's hour windows.
///
/// Each field lists the local hours (0–23) at which the matching routine may
/// run. An empty list means "never on its own"; the operator still triggers the
/// routine by hand with `wb2api welfare`.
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
    /// How many chat requests may be in flight at once.
    pub max_concurrent_chat: usize,
    /// The largest JSON request body the API will read, in bytes.
    pub max_payload_bytes: usize,
    /// How long a request waits for a free per-account slot.
    pub account_slot_wait: Duration,
    /// The pause between two welfare calls, the upstream's anti-bot floor.
    pub welfare_gap: Duration,
    /// How long a fetched model catalogue stays fresh.
    pub models_cache_ttl: Duration,
    /// How the pool orders accounts for new conversations.
    pub pool_mode: PoolMode,
    /// How often auto mode refreshes stale credit snapshots; zero disables the
    /// background sweep.
    pub credits_refresh: Duration,
    /// How long an admin session lives once a password login mints it.
    pub session_ttl: Duration,
    /// Whether the background welfare loop runs at all.
    pub welfare_enabled: bool,
    /// The hour windows of the welfare loop.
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
            welfare_enabled: true,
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
        settings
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
        if let Some(value) = env_usize("WB_MAX_PAYLOAD_BYTES") {
            self.max_payload_bytes = value;
        }
        if let Some(value) = env_u64("WB_ACCOUNT_SLOT_WAIT_SECS") {
            self.account_slot_wait = Duration::from_secs(value);
        }
        if let Some(value) = env_f64("WB_WELFARE_GAP_SECS") {
            self.welfare_gap = Duration::from_secs_f64(value);
        }
        if let Some(value) = env_u64("WB_MODELS_CACHE_TTL_SECS") {
            self.models_cache_ttl = Duration::from_secs(value);
        }
        if let Some(value) = env_string("WB_POOL_MODE") {
            if let Some(mode) = PoolMode::parse(&value) {
                self.pool_mode = mode;
            } else {
                tracing::warn!("ignoring unknown WB_POOL_MODE {value:?}: expected manual or auto");
            }
        }
        if let Some(value) = env_u64("WB_CREDITS_REFRESH_SECS") {
            self.credits_refresh = Duration::from_secs(value);
        }
        if let Some(value) = env_u64("WB_ADMIN_SESSION_TTL_SECS") {
            self.session_ttl = Duration::from_secs(value);
        }
        if let Some(value) = env_bool("WB_WELFARE_ENABLED") {
            self.welfare_enabled = value;
        }
        self.scheduler.checkin_hours =
            env_hours("WB_CHECKIN_HOURS").unwrap_or(self.scheduler.checkin_hours.clone());
        self.scheduler.travel_hours =
            env_hours("WB_TRAVEL_HOURS").unwrap_or(self.scheduler.travel_hours.clone());
        self.scheduler.keepalive_hours =
            env_hours("WB_KEEPALIVE_HOURS").unwrap_or(self.scheduler.keepalive_hours.clone());
        self.scheduler.cat_hours =
            env_hours("WB_CAT_HOURS").unwrap_or(self.scheduler.cat_hours.clone());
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
            "advertised_models" => {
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
            "max_payload_bytes" => {
                if let Some(count) = value.as_u64() {
                    self.max_payload_bytes =
                        usize::try_from(count).unwrap_or(self.max_payload_bytes);
                }
            }
            "models_cache_ttl_secs" => {
                if let Some(secs) = value.as_u64() {
                    self.models_cache_ttl = Duration::from_secs(secs);
                }
            }
            "pool_mode" => {
                if let Some(mode) = value.as_str().and_then(PoolMode::parse) {
                    self.pool_mode = mode;
                } else if let Some(text) = value.as_str() {
                    tracing::warn!("ignoring unknown pool_mode {text:?}: expected manual or auto");
                }
            }
            "credits_refresh_secs" => {
                if let Some(secs) = value.as_u64() {
                    self.credits_refresh = Duration::from_secs(secs);
                }
            }
            "session_ttl_secs" => {
                if let Some(secs) = value.as_u64() {
                    self.session_ttl = Duration::from_secs(secs);
                }
            }
            "welfare_gap_secs" => {
                if let Some(secs) = value.as_f64() {
                    self.welfare_gap = Duration::from_secs_f64(secs);
                }
            }
            "welfare_enabled" => {
                if let Some(flag) = value.as_bool() {
                    self.welfare_enabled = flag;
                }
            }
            "checkin_hours" => self.scheduler.checkin_hours = hours(value).unwrap_or_default(),
            "travel_hours" => self.scheduler.travel_hours = hours(value).unwrap_or_default(),
            "keepalive_hours" => self.scheduler.keepalive_hours = hours(value).unwrap_or_default(),
            "cat_hours" => self.scheduler.cat_hours = hours(value).unwrap_or_default(),
            _ => {}
        }
    }
}

/// Reads a JSON array of hours.
fn hours(value: &serde_json::Value) -> Option<Vec<u32>> {
    value.as_array().map(|list| {
        list.iter()
            .filter_map(serde_json::Value::as_u64)
            .filter_map(|hour| u32::try_from(hour).ok())
            .collect()
    })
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
fn env_u64(name: &str) -> Option<u64> {
    env_string(name).and_then(|value| value.trim().parse().ok())
}

/// Reads a `WB_`-prefixed integer variable, ignoring unparsable values.
fn env_usize(name: &str) -> Option<usize> {
    env_string(name).and_then(|value| value.trim().parse().ok())
}

/// Reads a `WB_`-prefixed float variable, ignoring unparsable values.
fn env_f64(name: &str) -> Option<f64> {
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

/// Reads a comma-separated list of hours.
fn env_hours(name: &str) -> Option<Vec<u32>> {
    env_string(name).map(|value| {
        value
            .split(',')
            .filter_map(|hour| hour.trim().parse::<u32>().ok())
            .collect()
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
        assert!(settings.welfare_enabled);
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
        settings.set("checkin_hours", &serde_json::json!([3, 21]));
        assert_eq!(settings.port, 9000);
        assert_eq!(settings.host, "0.0.0.0");
        assert!(!settings.welfare_enabled);
        assert_eq!(settings.api_keys, vec!["k1".to_owned(), "k2".to_owned()]);
        assert_eq!(settings.scheduler.checkin_hours, vec![3, 21]);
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
    fn the_session_ttl_is_configurable() {
        let mut settings = Settings::default();
        settings.set("session_ttl_secs", &serde_json::json!(90));
        settings.set("models_cache_ttl_secs", &serde_json::json!(30));
        assert_eq!(settings.session_ttl, Duration::from_secs(90));
        assert_eq!(settings.models_cache_ttl, Duration::from_secs(30));
    }

    #[test]
    fn the_pool_mode_and_credit_refresh_are_configurable() {
        let mut settings = Settings::default();
        settings.set("pool_mode", &serde_json::json!("manual"));
        settings.set("credits_refresh_secs", &serde_json::json!(1800));
        assert_eq!(settings.pool_mode, PoolMode::Manual);
        assert_eq!(settings.credits_refresh, Duration::from_mins(30));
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
        std::fs::write(dir.join("config.json"), r#"{"session_ttl_secs":12345}"#)
            .unwrap_or_else(|err| panic!("{err}"));
        let settings = Settings::from_env_with_accounts_dir(dir.clone());
        assert_eq!(settings.session_ttl, Duration::from_secs(12345));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hour_lists_skip_junk() {
        assert_eq!(hours(&serde_json::json!([1, "x", 30])), Some(vec![1, 30]));
        assert_eq!(hours(&serde_json::json!("nope")), None);
    }
}
