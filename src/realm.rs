//! The two upstream regions and the endpoints each one answers on.

use std::sync::OnceLock;

/// A workbuddy region.
///
/// The two regions share the protocol but not the hosts, the outbound identity
/// or the welfare surface, so almost every decision downstream starts here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Realm {
    /// The China region (`workbuddy.cn` / `copilot.tencent.com`).
    #[default]
    Cn,
    /// The international region (`workbuddy.ai`).
    Intl,
}

impl Realm {
    /// All regions, in the order the gateway prefers them.
    pub const ALL: [Self; 2] = [Self::Cn, Self::Intl];

    /// The wire name of this region.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cn => "cn",
            Self::Intl => "intl",
        }
    }

    /// Parses a wire name; anything unknown reads as the international region.
    #[must_use]
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "cn" | "china" | "国内" => Self::Cn,
            _ => Self::Intl,
        }
    }

    /// Whether this region runs the daily check-in programme.
    #[must_use]
    pub fn has_checkin(self) -> bool {
        matches!(self, Self::Cn)
    }

    /// Whether this region has the personal growth (welfare) system.
    #[must_use]
    pub fn has_growth(self) -> bool {
        true
    }

    /// The base URL for conversation traffic.
    #[must_use]
    pub fn chat_upstream(self) -> &'static str {
        match self {
            Self::Intl => "https://www.workbuddy.ai",
            // The China desktop build rides `copilot.tencent.com`, which resets
            // the TLS handshake from some non-mainland exits; `www.workbuddy.cn`
            // serves the same API and stays reachable. An operator who needs the
            // original host can pin it once at startup.
            Self::Cn => cn_chat_base(),
        }
    }

    /// The base URL for billing traffic.
    ///
    /// The China host is pinnable for the same reason the conversation host is:
    /// an operator running a stub, or a mirror, needs every command that talks
    /// to the upstream to land on the same machine. It is pinned once at
    /// startup, so a login cannot land on one host and a balance on another.
    #[must_use]
    pub fn billing_upstream(self) -> &'static str {
        match self {
            Self::Intl => "https://www.workbuddy.ai",
            Self::Cn => cn_billing_base(),
        }
    }

    /// The web origin used for browser-shaped calls (and the claim fallback).
    #[must_use]
    pub fn web_origin(self) -> &'static str {
        match self {
            Self::Intl => "https://www.workbuddy.ai",
            Self::Cn => "https://www.workbuddy.cn",
        }
    }

    /// The `Origin` / `Referer` value for browser-shaped calls.
    #[must_use]
    pub fn origin(self) -> &'static str {
        match self {
            Self::Intl => "https://www.workbuddy.ai",
            Self::Cn => "https://www.codebuddy.cn",
        }
    }

    /// The `X-Domain` value.
    #[must_use]
    pub fn domain(self) -> &'static str {
        match self {
            Self::Intl => "www.workbuddy.ai",
            Self::Cn => "copilot.tencent.com",
        }
    }

    /// The `Accept-Language` value.
    #[must_use]
    pub fn accept_language(self) -> &'static str {
        match self {
            Self::Intl => "en-US",
            Self::Cn => "zh-CN",
        }
    }

    /// The `X-Auth-Refresh-Source` value.
    #[must_use]
    pub fn refresh_source(self) -> &'static str {
        match self {
            Self::Intl => "plugin",
            Self::Cn => "workbuddy",
        }
    }
}

impl std::fmt::Display for Realm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The built-in China conversation base.
const CN_CHAT_BASE_DEFAULT: &str = "https://copilot.tencent.com";
/// The built-in China billing base.
const CN_BILLING_BASE_DEFAULT: &str = "https://www.codebuddy.cn";

/// The China conversation base, pinned once at startup.
static CN_CHAT_BASE: OnceLock<&'static str> = OnceLock::new();
/// The China billing base, pinned once at startup.
static CN_BILLING_BASE: OnceLock<&'static str> = OnceLock::new();

/// Validates a China conversation base override.
///
/// Returns `None` when the value is not usable, so the caller keeps the default
/// instead of building requests that cannot resolve.
fn normalize_cn_chat_base(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return None;
    }
    // Leaked once per process: this runs at startup, never per request.
    Some(Box::leak(trimmed.to_owned().into_boxed_str()))
}

/// Pins the China billing base. The first call wins, for the same reason.
pub fn set_cn_billing_base(base: &str) {
    if let Some(normalized) = normalize_cn_chat_base(base) {
        let _ = CN_BILLING_BASE.set(normalized);
    }
}

/// The China billing base in effect.
fn cn_billing_base() -> &'static str {
    CN_BILLING_BASE
        .get()
        .copied()
        .unwrap_or(CN_BILLING_BASE_DEFAULT)
}

/// Pins the China conversation base. The first call wins; later calls are
/// ignored, so a config reload cannot split the pool across two hosts.
pub fn set_cn_chat_base(base: &str) {
    if let Some(normalized) = normalize_cn_chat_base(base) {
        let _ = CN_CHAT_BASE.set(normalized);
    }
}

/// The China conversation base in effect.
fn cn_chat_base() -> &'static str {
    CN_CHAT_BASE.get().copied().unwrap_or(CN_CHAT_BASE_DEFAULT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_names_round_trip() {
        for realm in Realm::ALL {
            assert_eq!(Realm::parse(realm.as_str()), realm);
        }
    }

    #[test]
    fn unknown_names_fall_back_to_intl() {
        assert_eq!(Realm::parse("codearts"), Realm::Intl);
        assert_eq!(Realm::parse(""), Realm::Intl);
    }

    #[test]
    fn only_china_runs_checkin() {
        assert!(Realm::Cn.has_checkin());
        assert!(!Realm::Intl.has_checkin());
    }

    #[test]
    fn endpoints_are_region_specific() {
        assert_eq!(Realm::Intl.chat_upstream(), "https://www.workbuddy.ai");
        assert_eq!(Realm::Intl.billing_upstream(), "https://www.workbuddy.ai");
        assert_eq!(Realm::Intl.domain(), "www.workbuddy.ai");
        assert_eq!(Realm::Cn.billing_upstream(), "https://www.codebuddy.cn");
        assert_eq!(Realm::Cn.web_origin(), "https://www.workbuddy.cn");
        assert_eq!(Realm::Cn.domain(), "copilot.tencent.com");
    }

    #[test]
    fn china_base_defaults_to_the_desktop_host() {
        assert_eq!(Realm::Cn.chat_upstream(), CN_CHAT_BASE_DEFAULT);
    }

    #[test]
    fn override_normalisation_accepts_only_absolute_urls() {
        assert_eq!(
            normalize_cn_chat_base(" https://www.workbuddy.cn/ "),
            Some("https://www.workbuddy.cn")
        );
        assert_eq!(
            normalize_cn_chat_base("http://127.0.0.1:8788"),
            Some("http://127.0.0.1:8788")
        );
        assert!(normalize_cn_chat_base("www.workbuddy.cn").is_none());
        assert!(normalize_cn_chat_base("  ").is_none());
    }
}
