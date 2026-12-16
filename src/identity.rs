//! Outbound client identities.
//!
//! `WorkBuddy` answers on several hosts with several header families; a request
//! that does not look like one of the official clients is rejected with
//! `code 11-128` (`conversation id missing` / unapproved channel). This module
//! builds the header family for each supported identity so the rest of the
//! gateway never deals with raw header names.
//!
//! Every value below was read off the official clients (desktop builds, the
//! `Tencent-Cloud.coding-copilot` `VSCode` extension, and the
//! `@tencent-ai/codebuddy-code` `CLI` package); see `HANDOFF.md` for provenance.

use crate::realm::Realm;

/// Which official client this request impersonates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Product {
    /// The `WorkBuddy` desktop application.
    #[default]
    Desktop,
    /// The official `VSCode` extension.
    Vscode,
    /// The official `CodeBuddy` `CLI`.
    Cli,
}

impl Product {
    /// All products, in preference order.
    pub const ALL: [Self; 3] = [Self::Desktop, Self::Vscode, Self::Cli];

    /// The wire name of this product.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "workbuddy",
            Self::Vscode => "vscode",
            Self::Cli => "cli",
        }
    }

    /// Parses a wire name; anything unknown reads as the desktop client.
    #[must_use]
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "vscode" | "vsc" | "ide" => Self::Vscode,
            "cli" | "codebuddy" => Self::Cli,
            _ => Self::Desktop,
        }
    }
}

impl std::fmt::Display for Product {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The base URL and `X-Domain` value one (realm, product) pair answers on.
///
/// `chat` is where conversation traffic goes; `domain` is the value the
/// upstream uses for channel validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Endpoint {
    /// The base URL for conversation traffic.
    pub chat: &'static str,
    /// The `X-Domain` value.
    pub domain: &'static str,
}

/// The endpoint table. The China desktop and `CLI` identities ride
/// `copilot.tencent.com`; the `VSCode` identity rides `www.workbuddy.cn` because
/// that is where the extension points.
const ENDPOINTS: [(Realm, Product, Endpoint); 6] = [
    (
        Realm::Intl,
        Product::Desktop,
        Endpoint {
            chat: "https://www.workbuddy.ai",
            domain: "www.workbuddy.ai",
        },
    ),
    (
        Realm::Intl,
        Product::Vscode,
        Endpoint {
            chat: "https://www.workbuddy.ai",
            domain: "www.workbuddy.ai",
        },
    ),
    (
        Realm::Intl,
        Product::Cli,
        Endpoint {
            chat: "https://www.workbuddy.ai",
            domain: "www.workbuddy.ai",
        },
    ),
    (
        Realm::Cn,
        Product::Desktop,
        Endpoint {
            chat: "https://copilot.tencent.com",
            domain: "copilot.tencent.com",
        },
    ),
    (
        Realm::Cn,
        Product::Vscode,
        Endpoint {
            chat: "https://www.workbuddy.cn",
            domain: "www.workbuddy.cn",
        },
    ),
    (
        Realm::Cn,
        Product::Cli,
        Endpoint {
            chat: "https://copilot.tencent.com",
            domain: "copilot.tencent.com",
        },
    ),
];

/// Resolves the endpoint for one (realm, product) pair.
///
/// The China desktop and `CLI` rows read the pinned base at call time, so an
/// operator override moves them without a code change.
#[must_use]
pub fn endpoint_for(realm: Realm, product: Product) -> Endpoint {
    let found = ENDPOINTS
        .iter()
        .find(|(r, p, _)| *r == realm && *p == product)
        .or_else(|| {
            ENDPOINTS
                .iter()
                .find(|(r, p, _)| *r == realm && *p == Product::Desktop)
        });
    let mut endpoint = found.map_or(
        Endpoint {
            chat: "https://www.workbuddy.ai",
            domain: "www.workbuddy.ai",
        },
        |(_, _, e)| *e,
    );
    if realm == Realm::Cn && matches!(product, Product::Desktop | Product::Cli) {
        endpoint.chat = realm.chat_upstream();
    }
    endpoint
}

/// The desktop client version for one region.
#[must_use]
pub fn desktop_version(realm: Realm) -> &'static str {
    match realm {
        Realm::Cn => "5.8.3",
        Realm::Intl => "5.9.4",
    }
}

/// The desktop client user agent for one region.
///
/// The three segments are the desktop build, the embedded product name and the
/// bundled `CLI` version, exactly as the client's `buildUserAgent` composes them.
#[must_use]
pub fn desktop_ua(realm: Realm) -> String {
    let version = desktop_version(realm);
    match realm {
        Realm::Cn => format!("WorkBuddy/{version} WorkBuddy/{version} CLI/2.161.0"),
        Realm::Intl => format!("WorkBuddy/{version} workbuddy-ai/{version} CLI/2.165.0"),
    }
}

/// The `VSCode` extension version.
const VSCODE_PRODUCT_VERSION: &str = "4.12.39997873";
/// The host `VSCode` version the extension reports.
const VSCODE_IDE_VERSION: &str = "1.119.0";

/// The `VSCode` extension user agent.
#[must_use]
pub fn vscode_ua() -> String {
    format!("VSCode/{VSCODE_IDE_VERSION} CodeBuddy/{VSCODE_PRODUCT_VERSION}")
}

/// The `CodeBuddy` `CLI` version.
const CLI_VERSION: &str = "2.168.2";

/// The `CodeBuddy` `CLI` user agent.
#[must_use]
pub fn cli_ua() -> String {
    format!("CLI/{CLI_VERSION} CodeBuddy/{CLI_VERSION}")
}

/// A deterministic 64-bit FNV-1a hash.
///
/// Used to derive a stable conversation id per (account, session). FNV is not
/// cryptographic and is not meant to be: the id only has to be stable inside one
/// process and distinct across accounts, never secret.
fn fnv1a(input: &str, seed: u64) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325 ^ seed;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// A 32-hex-character request or message id, shaped like the client's `UUIDv7`
/// output with the hyphens removed.
#[must_use]
pub fn new_message_id() -> String {
    uuid::Uuid::now_v7().simple().to_string()
}

/// A hyphenated conversation id, one per session.
///
/// The upstream does not validate the version bits; it only needs a
/// hyphenated UUID shape, so the version and variant nibbles are set to keep
/// the string well-formed.
#[must_use]
pub fn new_conversation_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// Derives the conversation id of one (account, session) pair.
///
/// The official client reuses one `X-Conversation-ID` for the whole session, so
/// a gateway that mints a fresh one per request looks like a thousand
/// one-shot sessions. Returns an empty string when no session key is known.
#[must_use]
pub fn conversation_id_for(uid: &str, session_key: &str) -> String {
    let key = session_key.trim();
    if key.is_empty() {
        return String::new();
    }
    let hi = fnv1a(&format!("{uid}|{key}"), 0);
    let lo = fnv1a(&format!("{key}|{uid}"), 0x9e37_79b9_7f4a_7c15);
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&hi.to_be_bytes());
    bytes[8..].copy_from_slice(&lo.to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // UUID version 4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    uuid::Uuid::from_bytes(bytes).to_string()
}

/// The inputs of [`build_identity_headers`].
///
/// Only the fields the upstream actually reads are present; everything else the
/// gateway knows stays out of the outbound request.
#[derive(Debug, Clone, Default)]
pub struct IdentityRequest<'a> {
    /// The account's stable id.
    pub uid: &'a str,
    /// The account's access token.
    pub token: &'a str,
    /// The region the account belongs to.
    pub realm: Realm,
    /// The client identity to impersonate.
    pub product: Product,
    /// An explicit conversation id; when empty one is derived or minted.
    pub conversation_id: &'a str,
    /// The client-supplied session key, used to derive a stable conversation id.
    pub session_key: &'a str,
    /// The request id of the current user turn, reused across retries.
    pub turn_request_id: &'a str,
    /// The model id, sent only by the `VSCode` identity.
    pub model: &'a str,
    /// The enterprise id, when the account is an enterprise account.
    pub enterprise_id: &'a str,
    /// The tenant id; defaults to the enterprise id.
    pub tenant_id: &'a str,
    /// The department header value.
    pub department: &'a str,
    /// An explicit `X-Private-Data` override (`"true"` or `"false"`).
    pub private_data: Option<&'a str>,
}

/// Builds the outbound header family for one request.
///
/// Returns header name/value pairs in a stable order; the caller turns them into
/// whatever header representation its HTTP client wants.
#[must_use]
pub fn build_identity_headers(request: &IdentityRequest<'_>) -> Vec<(String, String)> {
    let product = request.product;
    let endpoint = endpoint_for(request.realm, product);

    let explicit = request.conversation_id.trim();
    let conversation_id = if !explicit.is_empty() {
        explicit.to_owned()
    } else if product == Product::Cli {
        let derived = conversation_id_for(request.uid, request.session_key);
        if derived.is_empty() {
            new_conversation_id()
        } else {
            derived
        }
    } else if product == Product::Vscode {
        new_message_id()
    } else {
        new_conversation_id()
    };
    let message_id = new_message_id();
    let conversation_request_id = if request.turn_request_id.trim().is_empty() {
        new_message_id()
    } else {
        request.turn_request_id.trim().to_owned()
    };
    let domain = endpoint.domain.to_owned();

    let mut headers = Vec::new();
    match product {
        Product::Desktop => desktop_headers(
            request,
            &domain,
            &conversation_id,
            &conversation_request_id,
            &message_id,
            &mut headers,
        ),
        Product::Vscode => vscode_headers(
            request,
            &domain,
            &conversation_id,
            &conversation_request_id,
            &message_id,
            &mut headers,
        ),
        Product::Cli => cli_headers(
            request,
            &domain,
            &conversation_id,
            &conversation_request_id,
            &message_id,
            &mut headers,
        ),
    }
    append_shared_headers(request, &mut headers);
    headers
}

/// A header writer that replaces rather than appends.
///
/// An operator override such as `X-Private-Data` must win over the
/// per-identity default, and a repeated header is not the same thing as an
/// overridden one.
struct HeaderWriter {
    headers: Vec<(String, String)>,
}

impl HeaderWriter {
    /// Sets one header, replacing any earlier value.
    fn set(&mut self, name: &str, value: String) {
        self.headers.retain(|(existing, _)| existing != name);
        self.headers.push((name.to_owned(), value));
    }

    /// Sets several headers at once.
    fn set_all(&mut self, entries: Vec<(&'static str, String)>) {
        for (name, value) in entries {
            self.set(name, value);
        }
    }

    /// Takes the accumulated headers back out.
    fn into_vec(self) -> Vec<(String, String)> {
        self.headers
    }
}

/// Builds a writer over a header vector, so a helper can add to it in place.
fn writer_over(headers: &mut Vec<(String, String)>) -> HeaderWriter {
    HeaderWriter {
        headers: std::mem::take(headers),
    }
}

/// The desktop client's header family.
fn desktop_headers(
    request: &IdentityRequest<'_>,
    domain: &str,
    conversation_id: &str,
    conversation_request_id: &str,
    message_id: &str,
    out: &mut Vec<(String, String)>,
) {
    let mut writer = writer_over(out);
    let version = desktop_version(request.realm);
    writer.set("X-Agent-Intent", "craft".to_owned());
    writer.set("X-Agent-Purpose", "conversation".to_owned());
    writer.set("X-Agent-Type", "main".to_owned());
    writer.set("X-IDE-Name", "WorkBuddy".to_owned());
    writer.set("X-IDE-Type", "WorkBuddy".to_owned());
    writer.set("X-IDE-Version", version.to_owned());
    writer.set("X-Private-Data", "true".to_owned());
    writer.set("X-Product", "SaaS".to_owned());
    writer.set("X-Domain", domain.to_owned());
    writer.set("User-Agent", desktop_ua(request.realm));
    if !request.uid.is_empty() {
        writer.set("X-User-Id", request.uid.to_owned());
    }
    writer.set("Authorization", format!("Bearer {}", request.token));
    writer.set("X-Conversation-ID", conversation_id.to_owned());
    writer.set(
        "X-Conversation-Request-ID",
        conversation_request_id.to_owned(),
    );
    writer.set("X-Root-Request-ID", conversation_request_id.to_owned());
    writer.set("X-Conversation-Message-ID", message_id.to_owned());
    writer.set("X-Request-ID", message_id.to_owned());
    writer.set_all(trace_headers(false));
    *out = writer.into_vec();
}

/// The `VSCode` extension's header family.
fn vscode_headers(
    request: &IdentityRequest<'_>,
    domain: &str,
    conversation_id: &str,
    conversation_request_id: &str,
    message_id: &str,
    out: &mut Vec<(String, String)>,
) {
    let mut writer = writer_over(out);
    writer.set("X-Agent-Intent", "craft".to_owned());
    writer.set("X-Agent-Type", "main".to_owned());
    writer.set("X-IDE-Type", "VSCode".to_owned());
    writer.set("X-IDE-Name", "VSCode".to_owned());
    writer.set("X-IDE-Version", VSCODE_IDE_VERSION.to_owned());
    writer.set("X-Product-Version", VSCODE_PRODUCT_VERSION.to_owned());
    writer.set("X-Env-ID", "production".to_owned());
    writer.set("X-Product", "SaaS".to_owned());
    writer.set("X-Domain", domain.to_owned());
    writer.set("User-Agent", vscode_ua());
    if !request.uid.is_empty() {
        writer.set("X-User-Id", request.uid.to_owned());
    }
    writer.set("Authorization", format!("Bearer {}", request.token));
    writer.set("X-Request-Trace-Id", uuid::Uuid::new_v4().to_string());
    writer.set("X-Conversation-ID", conversation_id.to_owned());
    writer.set(
        "X-Conversation-Request-ID",
        conversation_request_id.to_owned(),
    );
    writer.set("X-Conversation-Message-ID", message_id.to_owned());
    writer.set("X-Request-ID", conversation_request_id.to_owned());
    if !request.model.is_empty() {
        writer.set("X-Model-ID", request.model.to_owned());
        let now = now_millis().to_string();
        writer.set("monitor_promptPrepareStartTime", now.clone());
        writer.set("monitor_httpSendTime", now);
    }
    // Only the international endpoint sends `X-Private-Data`; the China
    // endpoint does not, and the extension omits it there.
    if request.realm != Realm::Cn {
        writer.set("X-Private-Data", "true".to_owned());
    }
    writer.set_all(vscode_trace_headers());
    *out = writer.into_vec();
}

/// The `CodeBuddy` `CLI`'s header family.
fn cli_headers(
    request: &IdentityRequest<'_>,
    domain: &str,
    conversation_id: &str,
    conversation_request_id: &str,
    message_id: &str,
    out: &mut Vec<(String, String)>,
) {
    let mut writer = writer_over(out);
    writer.set("X-Agent-Intent", "craft".to_owned());
    writer.set("X-Agent-Purpose", "conversation".to_owned());
    writer.set("X-Agent-Runtime", "other".to_owned());
    writer.set("X-Agent-Type", "main".to_owned());
    writer.set("X-IDE-Type", "CLI".to_owned());
    writer.set("X-IDE-Name", "CLI".to_owned());
    writer.set("X-IDE-Version", CLI_VERSION.to_owned());
    writer.set("X-Product", "SaaS".to_owned());
    writer.set("X-Domain", domain.to_owned());
    writer.set("User-Agent", cli_ua());
    if !request.uid.is_empty() {
        writer.set("X-User-Id", request.uid.to_owned());
    }
    writer.set("Authorization", format!("Bearer {}", request.token));
    writer.set("X-Conversation-ID", conversation_id.to_owned());
    writer.set(
        "X-Conversation-Request-ID",
        conversation_request_id.to_owned(),
    );
    writer.set("X-Root-Request-ID", conversation_request_id.to_owned());
    writer.set("X-Conversation-Message-ID", message_id.to_owned());
    writer.set("X-Request-ID", message_id.to_owned());
    // The CLI sends `true` for enterprise accounts and `false` otherwise.
    let private = if request.enterprise_id.is_empty() {
        "false"
    } else {
        "true"
    };
    writer.set("X-Private-Data", private.to_owned());
    writer.set_all(cli_stainless_headers());
    writer.set_all(trace_headers(true));
    *out = writer.into_vec();
}

/// The headers every identity shares.
fn append_shared_headers(request: &IdentityRequest<'_>, out: &mut Vec<(String, String)>) {
    let mut writer = writer_over(out);
    if request.uid.is_empty() {
        writer.set("X-No-User-Id", "1".to_owned());
    } else {
        writer.set("X-User-Id", request.uid.to_owned());
    }
    // A static platform key (`ck_` / `pt_`) authenticates through either header;
    // the CLI sends both, and the catalogue endpoint returns four fewer models
    // when only `Authorization` is present.
    if crate::credits::is_api_key(request.token) {
        writer.set("X-API-Key", request.token.to_owned());
    }
    if request.enterprise_id.is_empty() {
        writer.set("X-No-Enterprise-Id", "1".to_owned());
    } else {
        writer.set("X-Enterprise-Id", request.enterprise_id.to_owned());
        let tenant = if request.tenant_id.is_empty() {
            request.enterprise_id
        } else {
            request.tenant_id
        };
        writer.set("X-Tenant-Id", tenant.to_owned());
    }
    if request.department.is_empty() {
        writer.set("X-No-Department-Info", "1".to_owned());
    } else {
        writer.set("X-Department-Info", request.department.to_owned());
    }
    if let Some(value) = request
        .private_data
        .filter(|v| *v == "true" || *v == "false")
    {
        writer.set("X-Private-Data", value.to_owned());
    }
    *out = writer.into_vec();
}

/// Current time in milliseconds since the Unix epoch.
fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The `B3` / W3C trace family the desktop and `CLI` identities send.
fn trace_headers(with_parent: bool) -> Vec<(&'static str, String)> {
    let trace = new_message_id();
    let span = hex8();
    let mut headers = vec![
        ("X-Trace-ID", trace.clone()),
        ("traceparent", format!("00-{trace}-{span}-01")),
        ("b3", format!("{trace}-{span}-1")),
        ("X-B3-TraceId", trace.clone()),
        ("X-B3-SpanId", span.clone()),
        ("X-B3-Sampled", "1".to_owned()),
    ];
    if with_parent {
        let parent = hex8();
        headers.push(("X-B3-ParentSpanId", parent.clone()));
        headers.push(("b3", format!("{trace}-{span}-1-{parent}")));
    }
    headers
}

/// The `VSCode` extension's trace family: `B3` only, with a synthetic parent span.
fn vscode_trace_headers() -> Vec<(&'static str, String)> {
    let trace = new_message_id();
    let span = hex8();
    let parent = hex8();
    vec![
        ("X-Trace-ID", trace.clone()),
        ("b3", format!("{trace}-{span}-1-{parent}")),
        ("X-B3-TraceId", trace),
        ("X-B3-ParentSpanId", parent),
        ("X-B3-SpanId", span),
        ("X-B3-Sampled", "1".to_owned()),
    ]
}

/// The `x-stainless-*` fingerprint family of the `OpenAI` Node SDK the `CLI` uses.
fn cli_stainless_headers() -> Vec<(&'static str, String)> {
    vec![
        ("x-stainless-lang", "js".to_owned()),
        ("x-stainless-package-version", "6.25.0".to_owned()),
        ("x-stainless-os", std::env::consts::OS.to_owned()),
        ("x-stainless-arch", std::env::consts::ARCH.to_owned()),
        ("x-stainless-runtime", "node".to_owned()),
        ("x-stainless-runtime-version", "v22.21.1".to_owned()),
        ("x-stainless-retry-count", "0".to_owned()),
        ("x-stainless-timeout", "1200".to_owned()),
    ]
}

/// Eight random hex characters, the shape of a span id.
fn hex8() -> String {
    let bytes = *uuid::Uuid::new_v4().as_bytes();
    let mut out = String::with_capacity(8);
    for byte in &bytes[..4] {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_request(product: Product) -> IdentityRequest<'static> {
        IdentityRequest {
            uid: "uid-1234",
            token: "token-abcdef",
            realm: Realm::Cn,
            product,
            ..IdentityRequest::default()
        }
    }

    fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
        headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn products_and_realms_round_trip() {
        for product in Product::ALL {
            assert_eq!(Product::parse(product.as_str()), product);
        }
        for realm in Realm::ALL {
            assert_eq!(Realm::parse(realm.as_str()), realm);
        }
    }

    #[test]
    fn endpoints_follow_the_official_clients() {
        assert_eq!(
            endpoint_for(Realm::Cn, Product::Vscode).chat,
            "https://www.workbuddy.cn"
        );
        assert_eq!(
            endpoint_for(Realm::Cn, Product::Desktop).domain,
            "copilot.tencent.com"
        );
        assert_eq!(
            endpoint_for(Realm::Intl, Product::Cli).chat,
            "https://www.workbuddy.ai"
        );
    }

    #[test]
    fn desktop_headers_carry_the_conversation_family() {
        let headers = build_identity_headers(&base_request(Product::Desktop));
        assert_eq!(header(&headers, "X-Agent-Intent"), Some("craft"));
        assert_eq!(header(&headers, "X-Product"), Some("SaaS"));
        assert_eq!(header(&headers, "X-Domain"), Some("copilot.tencent.com"));
        assert_eq!(
            header(&headers, "Authorization"),
            Some("Bearer token-abcdef")
        );
        assert_eq!(header(&headers, "X-User-Id"), Some("uid-1234"));
        assert_eq!(header(&headers, "X-No-Enterprise-Id"), Some("1"));
        assert_eq!(header(&headers, "X-No-Department-Info"), Some("1"));
        assert!(header(&headers, "X-Conversation-ID").is_some_and(|v| v.len() == 36));
        assert!(header(&headers, "X-Request-ID").is_some_and(|v| v.len() == 32));
        assert_eq!(header(&headers, "X-IDE-Version"), Some("5.8.3"));
        assert_eq!(
            header(&headers, "User-Agent"),
            Some("WorkBuddy/5.8.3 WorkBuddy/5.8.3 CLI/2.161.0")
        );
    }

    #[test]
    fn desktop_conversation_ids_differ_per_request_without_a_session() {
        let first = build_identity_headers(&base_request(Product::Desktop));
        let second = build_identity_headers(&base_request(Product::Desktop));
        assert_ne!(
            header(&first, "X-Conversation-ID"),
            header(&second, "X-Conversation-ID")
        );
    }

    #[test]
    fn cli_derives_a_stable_conversation_id_per_session() {
        let request = IdentityRequest {
            session_key: "session-1",
            ..base_request(Product::Cli)
        };
        let first = build_identity_headers(&request);
        let second = build_identity_headers(&request);
        assert_eq!(
            header(&first, "X-Conversation-ID"),
            header(&second, "X-Conversation-ID")
        );
        let other = build_identity_headers(&IdentityRequest {
            session_key: "session-2",
            ..base_request(Product::Cli)
        });
        assert_ne!(
            header(&first, "X-Conversation-ID"),
            header(&other, "X-Conversation-ID")
        );
    }

    #[test]
    fn an_explicit_conversation_id_wins() {
        let request = IdentityRequest {
            conversation_id: "11111111-2222-4333-8444-555555555555",
            ..base_request(Product::Desktop)
        };
        let headers = build_identity_headers(&request);
        assert_eq!(
            header(&headers, "X-Conversation-ID"),
            Some("11111111-2222-4333-8444-555555555555")
        );
    }

    #[test]
    fn vscode_sends_32_hex_ids_and_omits_private_data_on_cn() {
        let headers = build_identity_headers(&base_request(Product::Vscode));
        assert!(header(&headers, "X-Conversation-ID").is_some_and(|v| v.len() == 32));
        assert!(header(&headers, "X-Request-ID").is_some_and(|v| v.len() == 32));
        assert_eq!(header(&headers, "X-Private-Data"), None);
        assert!(header(&headers, "X-Request-Trace-Id").is_some());
        assert_eq!(header(&headers, "X-Env-ID"), Some("production"));
    }

    #[test]
    fn vscode_sends_private_data_on_intl_and_the_model_id_when_known() {
        let request = IdentityRequest {
            realm: Realm::Intl,
            model: "deepseek-v4-flash",
            ..base_request(Product::Vscode)
        };
        let headers = build_identity_headers(&request);
        assert_eq!(header(&headers, "X-Private-Data"), Some("true"));
        assert_eq!(header(&headers, "X-Model-ID"), Some("deepseek-v4-flash"));
    }

    #[test]
    fn cli_sends_the_stainless_family_and_a_four_segment_b3() {
        let headers = build_identity_headers(&base_request(Product::Cli));
        assert_eq!(header(&headers, "x-stainless-lang"), Some("js"));
        assert_eq!(header(&headers, "X-Private-Data"), Some("false"));
        let b3 = header(&headers, "b3").unwrap_or_default();
        assert_eq!(
            b3.split('-').count(),
            4,
            "b3 must carry a parent span: {b3}"
        );
    }

    #[test]
    fn enterprise_accounts_get_the_tenant_headers() {
        let request = IdentityRequest {
            enterprise_id: "ent-1",
            ..base_request(Product::Desktop)
        };
        let headers = build_identity_headers(&request);
        assert_eq!(header(&headers, "X-Enterprise-Id"), Some("ent-1"));
        assert_eq!(header(&headers, "X-Tenant-Id"), Some("ent-1"));
    }

    #[test]
    fn an_anonymous_identity_gets_the_no_headers_instead_of_empty_values() {
        let request = IdentityRequest {
            uid: "",
            ..base_request(Product::Desktop)
        };
        let headers = build_identity_headers(&request);
        assert_eq!(header(&headers, "X-User-Id"), None);
        assert_eq!(header(&headers, "X-No-User-Id"), Some("1"));
    }

    #[test]
    fn static_keys_send_both_auth_headers() {
        let request = IdentityRequest {
            token: "ck_abc.def",
            ..base_request(Product::Desktop)
        };
        let headers = build_identity_headers(&request);
        assert_eq!(header(&headers, "X-API-Key"), Some("ck_abc.def"));
        assert_eq!(header(&headers, "Authorization"), Some("Bearer ck_abc.def"));
    }

    #[test]
    fn a_private_data_override_wins() {
        let request = IdentityRequest {
            private_data: Some("false"),
            ..base_request(Product::Desktop)
        };
        let headers = build_identity_headers(&request);
        assert_eq!(header(&headers, "X-Private-Data"), Some("false"));
    }
}
