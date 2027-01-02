//! The credential model: one workbuddy account, its on-disk shape and the
//! outbound header sets it produces.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};

use crate::identity::{self, IdentityRequest, Product};
use crate::realm::Realm;
use crate::welfare::WelfareProgress;

/// Which upstream an outbound call is aimed at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderPurpose {
    /// Conversation traffic: full client identity.
    Chat,
    /// Billing and welfare traffic: lightweight web identity.
    Billing,
    /// Event reporting: the web identity the desktop client uses.
    Report,
}

/// One stored account.
///
/// The on-disk shape is camelCase, matching the credential files the official
/// desktop client and the reference implementation write: an operator can drop a
/// credential exported from either straight into `accounts/`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    /// The account's stable id, taken from the token's `sub` claim.
    #[serde(default)]
    pub uid: String,
    /// The display name; empty when the upstream never supplied one.
    #[serde(default)]
    pub nickname: String,
    /// The region this account belongs to.
    #[serde(default)]
    pub realm: String,
    /// The client identity this account impersonates.
    #[serde(default)]
    pub product: String,
    /// The `X-Domain` value recorded at login.
    #[serde(default)]
    pub domain: String,
    /// The access token.
    #[serde(default)]
    pub access_token: String,
    /// The refresh token, rotated by every successful refresh.
    #[serde(default)]
    pub refresh_token: String,
    /// The optional device token the China client reports.
    #[serde(default)]
    pub device_token: String,
    /// Unix seconds at which the access token expires; `0` means "no expiry".
    #[serde(default)]
    pub expires_at: i64,
    /// The enterprise id, when this is an enterprise account.
    #[serde(default)]
    pub enterprise_id: String,
    /// Where the credential came from (`oauth`, `import`, …).
    #[serde(default)]
    pub source: String,
    /// Whether API dispatch may use this account.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Whether the welfare cycle may touch this account.
    #[serde(default = "default_true")]
    pub tasks_enabled: bool,
    /// Manual-mode dispatch preference: a higher number is preferred for a new
    /// conversation. In auto mode it only breaks ties between accounts with
    /// the same credit urgency; an existing conversation keeps its bound
    /// account while that account is usable and has a free slot.
    #[serde(default)]
    pub priority: i32,
    /// Unix seconds at which the account was added.
    #[serde(default)]
    pub added_at: f64,
    /// Beijing date of the last successful check-in (`YYYY-MM-DD`).
    #[serde(default)]
    pub last_checkin: String,
    /// Beijing date of the last successful activity report (`YYYY-MM-DD`).
    #[serde(default)]
    pub last_activity_report: String,
    /// Internal daily welfare progress: finished routines and retry backoff
    /// for the current Beijing day. Absent on old files and fresh accounts.
    #[serde(default, skip_serializing_if = "WelfareProgress::is_empty")]
    pub welfare: WelfareProgress,
    /// The last upstream error, for the CLI listing.
    #[serde(default)]
    pub last_error: String,
    /// Unix seconds until which this account is parked after failures.
    #[serde(default)]
    pub cooldown_until: f64,
    /// Unix seconds when the current failure cooldown was installed.
    #[serde(default)]
    pub cooldown_set_at: f64,
    /// Unix seconds until which the upstream has restricted this account
    /// (`403 / 11140`). This is an upstream fact, persisted across restarts and
    /// refreshes; only a real success or expiry clears it.
    #[serde(default)]
    pub restricted_until: f64,
    /// Unix seconds when the current restriction window was installed.
    #[serde(default)]
    pub restricted_set_at: f64,
    /// Whether the last refresh said the credential is dead.
    ///
    /// Set only when the upstream refuses the credential itself (a JSON 401 on
    /// refresh, or a refresh answer without a token) or the account has no
    /// refresh token. A transient network or proxy failure never sets it. The
    /// account stays out of dispatch and welfare until a fresh login replaces
    /// the credential.
    #[serde(default)]
    pub token_expired: bool,
    /// The last credit snapshot, when one has been taken.
    #[serde(default)]
    pub credits: Option<crate::credits::Credits>,
    /// The file this account was loaded from; `None` until it is saved.
    #[serde(skip)]
    pub path: Option<PathBuf>,
}

/// `serde`'s default for a flag that reads as on when absent.
fn default_true() -> bool {
    true
}

impl Account {
    /// Builds an account from its stored shape, filling in the derived fields.
    #[must_use]
    pub fn from_json(value: &serde_json::Value) -> Self {
        let has_tasks_switch = value.get("tasksEnabled").is_some();
        let mut account: Self = serde_json::from_value(value.clone())
            .or_else(|_| serde_json::from_value(coerce_account_value(value)))
            .unwrap_or_else(|_| Self {
                uid: String::new(),
                nickname: String::new(),
                realm: String::new(),
                product: String::new(),
                domain: String::new(),
                access_token: String::new(),
                refresh_token: String::new(),
                device_token: String::new(),
                expires_at: 0,
                enterprise_id: String::new(),
                source: String::new(),
                enabled: true,
                tasks_enabled: true,
                priority: 0,
                added_at: 0.0,
                last_checkin: String::new(),
                last_activity_report: String::new(),
                welfare: WelfareProgress::default(),
                last_error: String::new(),
                cooldown_until: 0.0,
                cooldown_set_at: 0.0,
                restricted_until: 0.0,
                restricted_set_at: 0.0,
                token_expired: false,
                credits: None,
                path: None,
            });
        if !has_tasks_switch {
            account.tasks_enabled = account.enabled;
        }
        account.realm = Realm::parse(&account.realm).to_string();
        account.product = Product::parse(&account.product).to_string();
        if account.domain.is_empty() {
            account
                .realm_enum()
                .domain()
                .clone_into(&mut account.domain);
        }
        if account.source.is_empty() {
            "oauth".clone_into(&mut account.source);
        }
        if account.uid.is_empty() {
            account.uid = jwt_uid(&account.access_token).unwrap_or_default();
        }
        if account.enterprise_id.is_empty() {
            account.enterprise_id = jwt_enterprise_id(&account.access_token).unwrap_or_default();
        }
        account.expires_at = normalize_expires_at(account.expires_at);
        if account.expires_at == 0 {
            account.expires_at = jwt_exp(&account.access_token).unwrap_or(0);
        }
        account
    }

    /// The stored shape, ready to be written to disk.
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }

    /// The region as a typed value.
    #[must_use]
    pub fn realm_enum(&self) -> Realm {
        Realm::parse(&self.realm)
    }

    /// The client identity as a typed value.
    #[must_use]
    pub fn product_enum(&self) -> Product {
        Product::parse(&self.product)
    }

    /// The base URL this account's conversation traffic goes to.
    #[must_use]
    pub fn chat_base_url(&self) -> String {
        identity::endpoint_for(self.realm_enum(), self.product_enum())
            .chat
            .to_owned()
    }

    /// Whether the access token has passed its expiry.
    #[must_use]
    pub fn is_expired(&self) -> bool {
        self.expires_at > 0 && now_secs_i64() >= self.expires_at
    }

    /// Whether the token is close enough to expiry to be worth refreshing.
    #[must_use]
    pub fn needs_refresh(&self) -> bool {
        self.expires_at > 0 && now_secs_i64() >= self.expires_at - REFRESH_MARGIN_SECS
    }

    /// Whether an explicit "refresh tokens" request should include this account.
    ///
    /// A token inside the renew window is refreshed proactively, and a
    /// credential the upstream refused is re-validated: an operator asking to
    /// refresh should be able to recover a false refusal without a re-login.
    #[must_use]
    pub fn refresh_due_for_operator(&self) -> bool {
        !self.refresh_token.is_empty()
            && (self.needs_refresh() || self.token_expired || self.expires_at == 0)
    }

    /// Whether an upstream restriction window is still active.
    #[must_use]
    pub fn restriction_active(&self) -> bool {
        now_secs() < self.restricted_until
    }

    /// Whether a short failure cooldown is still active.
    #[must_use]
    pub fn cooldown_active(&self) -> bool {
        now_secs() < self.cooldown_until
    }

    /// Whether this account can serve traffic right now.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.enabled
            && !self.token_expired
            && !self.is_expired()
            && now_secs() >= self.cooldown_until
            && now_secs() >= self.restricted_until
            && !self.access_token.is_empty()
            && !crate::credits::is_api_key(&self.access_token)
    }

    /// Whether the account has a personal (not enterprise / API-key) welfare
    /// system at all.
    ///
    /// The growth centre, check-in and buddy features belong to personal
    /// accounts. Enterprise accounts answer on different billing paths and a
    /// static `ck_` / `pt_` key has no personal identity, so no routine should
    /// send them a request.
    #[must_use]
    pub fn has_personal_welfare(&self) -> bool {
        self.realm_enum() == Realm::Cn
            && self.enterprise_id.is_empty()
            && !crate::credits::is_api_key(&self.access_token)
    }

    /// Whether the welfare cycle may touch this account right now.
    ///
    /// The `enabled` flag controls API dispatch only; `tasksEnabled` is the
    /// welfare switch. A task-disabled account is skipped even if dispatch
    /// still uses it, and a dispatch-disabled account may still run its daily
    /// welfare when tasks are enabled.
    #[must_use]
    pub fn task_ready(&self) -> bool {
        self.has_personal_welfare()
            && self.tasks_enabled
            && !self.token_expired
            && !self.is_expired()
            && !self.access_token.is_empty()
            && now_secs() >= self.cooldown_until
            && now_secs() >= self.restricted_until
    }

    /// Whether a manual welfare run should consider this account.
    ///
    /// A token that is merely expired still has a refresh token, so it stays
    /// eligible for the refresh-before-welfare step; a refused, restricted or
    /// cooling credential is not, and a manual run must not spend requests on a
    /// credential the scheduler would skip.
    #[must_use]
    pub fn welfare_run_candidate(&self) -> bool {
        self.has_personal_welfare()
            && self.tasks_enabled
            && !self.token_expired
            && !self.access_token.is_empty()
            && !self.restriction_active()
            && !self.cooldown_active()
            && (!self.is_expired() || !self.refresh_token.is_empty())
    }

    /// A human-readable reason this account cannot serve traffic.
    #[must_use]
    pub fn unavailable_reason(&self) -> String {
        if !self.enabled {
            return "disabled".to_owned();
        }
        if self.access_token.is_empty() {
            return "no access token".to_owned();
        }
        if crate::credits::is_api_key(&self.access_token) {
            return "static API keys (ck_/pt_) are not supported; sign in with the device-code flow"
                .to_owned();
        }
        if self.token_expired {
            return "login expired — sign in again with POST /admin/login".to_owned();
        }
        if self.is_expired() {
            return "access token expired".to_owned();
        }
        if now_secs() < self.restricted_until {
            let left = self.restricted_until - now_secs();
            return format!("restricted by upstream for {:.0}s", left.max(0.0));
        }
        if now_secs() < self.cooldown_until {
            let left = self.cooldown_until - now_secs();
            return format!("cooling down for {:.0}s", left.max(0.0));
        }
        String::new()
    }

    /// The outbound header set for one purpose.
    #[must_use]
    pub fn headers(&self, purpose: HeaderPurpose) -> Vec<(String, String)> {
        let realm = self.realm_enum();
        match purpose {
            HeaderPurpose::Chat => self.chat_headers(realm),
            HeaderPurpose::Billing => self.billing_headers(realm),
            HeaderPurpose::Report => self.report_headers(realm),
        }
    }

    /// The full client identity, used for conversation traffic.
    fn chat_headers(&self, realm: Realm) -> Vec<(String, String)> {
        let identity = identity::build_identity_headers(&IdentityRequest {
            uid: &self.uid,
            token: &self.access_token,
            realm,
            product: self.product_enum(),
            enterprise_id: &self.enterprise_id,
            tenant_id: &self.enterprise_id,
            ..IdentityRequest::default()
        });
        let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
        if self.product_enum() == Product::Cli {
            // The CLI's requests come from the OpenAI Node SDK, which sends no
            // browser headers at all.
            headers.push(("Accept".to_owned(), "application/json".to_owned()));
        } else {
            headers.push((
                "Accept".to_owned(),
                "application/json, text/plain, */*".to_owned(),
            ));
            headers.push(("X-Requested-With".to_owned(), "XMLHttpRequest".to_owned()));
            headers.push(("Origin".to_owned(), realm.origin().to_owned()));
            headers.push(("Referer".to_owned(), format!("{}/", realm.origin())));
            headers.push(("X-CodeBuddy-Request".to_owned(), "1".to_owned()));
            headers.push((
                "Accept-Language".to_owned(),
                realm.accept_language().to_owned(),
            ));
        }
        headers.extend(identity);
        // The China desktop client sends its real device token. The official
        // VSCode extension on a non-enterprise account always sends either a
        // token or the SDK failure marker, never neither; this gateway has no
        // local QIMEI/TuringShield SDK, so it uses the failure marker unless the
        // operator supplied a real token. The CLI has no device-token logic.
        if self.realm_enum() == Realm::Cn && self.product_enum() != Product::Cli {
            if !self.device_token.is_empty() {
                headers.push(("X-Device-Token".to_owned(), self.device_token.clone()));
            } else if self.product_enum() == Product::Vscode && self.enterprise_id.is_empty() {
                headers.push((
                    "X-Device-Token-Error".to_owned(),
                    "sdk_not_initialized".to_owned(),
                ));
            }
        }
        headers
    }

    /// The lightweight web identity, used for billing and welfare endpoints.
    fn billing_headers(&self, realm: Realm) -> Vec<(String, String)> {
        let mut headers = vec![
            ("Content-Type".to_owned(), "application/json".to_owned()),
            (
                "Accept".to_owned(),
                "application/json, text/plain, */*".to_owned(),
            ),
            ("X-Requested-With".to_owned(), "XMLHttpRequest".to_owned()),
            ("User-Agent".to_owned(), desktop_ua(realm)),
            ("Origin".to_owned(), realm.origin().to_owned()),
            ("Referer".to_owned(), format!("{}/", realm.origin())),
            (
                "Authorization".to_owned(),
                format!("Bearer {}", self.access_token),
            ),
            ("X-User-Id".to_owned(), self.uid.clone()),
            ("X-Domain".to_owned(), self.domain.clone()),
            ("X-CodeBuddy-Request".to_owned(), "1".to_owned()),
            (
                "Accept-Language".to_owned(),
                realm.accept_language().to_owned(),
            ),
            ("X-Request-ID".to_owned(), identity::new_message_id()),
            ("X-Machine-ID".to_owned(), derived_id(&self.uid, "machine")),
            ("X-Session-ID".to_owned(), derived_id(&self.uid, "session")),
        ];
        if self.enterprise_id.is_empty() {
            headers.push(("X-No-Enterprise-Id".to_owned(), "1".to_owned()));
        } else {
            headers.push(("X-Enterprise-Id".to_owned(), self.enterprise_id.clone()));
            headers.push(("X-Tenant-Id".to_owned(), self.enterprise_id.clone()));
        }
        headers.push(("X-Product".to_owned(), "SaaS".to_owned()));
        if !self.device_token.is_empty() {
            headers.push(("X-Device-Token".to_owned(), self.device_token.clone()));
        }
        headers
    }

    /// The identity event reporting uses: the billing shape plus a client
    /// platform marker.
    fn report_headers(&self, realm: Realm) -> Vec<(String, String)> {
        let mut headers = self.billing_headers(realm);
        headers.push(("X-Client-Platform".to_owned(), "web".to_owned()));
        headers
    }

    /// Whether the daily check-in has not run today.
    #[must_use]
    pub fn can_checkin(&self) -> bool {
        !Self::today(&self.last_checkin)
    }

    /// Whether the activity report has not run today.
    #[must_use]
    pub fn can_report_activity(&self) -> bool {
        !Self::today(&self.last_activity_report)
    }

    /// Whether a timestamp is missing or not from today (Beijing date).
    fn today(stamp: &str) -> bool {
        !stamp.is_empty() && stamp.starts_with(&crate::clock::beijing_today())
    }

    /// Marks a failure: records the reason and parks the account for `cooldown`.
    pub fn note_failure(&mut self, message: &str, cooldown: std::time::Duration) {
        let now = now_secs();
        // A refused credential's own reason is the useful diagnosis; a later
        // failure from an already dead credential must not replace it with a
        // generic upstream page. An empty reason is still filled in.
        if !self.token_expired || self.last_error.is_empty() {
            self.last_error = message.chars().take(200).collect();
        }
        self.cooldown_until = now + cooldown.as_secs_f64();
        self.cooldown_set_at = now;
    }

    /// Clears the failure state after a successful request.
    ///
    /// `started_at` is when the successful attempt began. A restriction or
    /// cooldown installed after that instant belongs to another request and must
    /// survive this delayed success. A credential already proven dead by a
    /// refresh is not revived here: only a refresh, a re-login or an import
    /// clears that state.
    pub fn note_success(&mut self, started_at: f64) {
        let clears_cooldown = started_at >= self.cooldown_set_at;
        let clears_restriction = started_at >= self.restricted_set_at;
        if clears_cooldown {
            self.cooldown_until = 0.0;
            self.cooldown_set_at = 0.0;
        }
        if clears_restriction {
            self.restricted_until = 0.0;
            self.restricted_set_at = 0.0;
        }
        if clears_cooldown && clears_restriction {
            self.last_error.clear();
        }
    }

    /// Records an upstream account restriction (`403 / 11140`).
    ///
    /// The first detection starts the clock; repeated detections while the
    /// window is active do not extend it. Only a real success or the end of the
    /// window returns the account to service. A refresh deliberately does not
    /// clear this field: rotating a token does not lift an upstream restriction.
    pub fn note_restricted(&mut self, detail: &str, cooldown: std::time::Duration) {
        let now = now_secs();
        "HTTP 403 (account restricted)".clone_into(&mut self.last_error);
        if self.restricted_until <= now {
            self.restricted_until = now + cooldown.as_secs_f64();
            self.restricted_set_at = now;
        }
        let _ = detail;
    }

    /// Copies the fields a token refresh changed from another snapshot.
    ///
    /// Operator-controlled fields (`enabled`, `tasksEnabled`, `priority`), the
    /// welfare timestamps, the credit snapshot and a long `restrictedUntil`
    /// window are deliberately not touched: a refresh is not a reason to undo
    /// them.
    ///
    /// `refresh_started` is when the refresh that produced `source` began. A
    /// failure recorded after that instant belongs to another request and must
    /// survive this write: the pre-refresh snapshot would otherwise erase the
    /// cooldown (and its reason) the account just received.
    pub fn copy_refreshed_state(&mut self, source: &Account, refresh_started: f64) {
        self.access_token.clone_from(&source.access_token);
        self.refresh_token.clone_from(&source.refresh_token);
        self.expires_at = source.expires_at;
        self.token_expired = source.token_expired;
        if self.cooldown_set_at <= refresh_started {
            self.cooldown_until = source.cooldown_until;
            self.cooldown_set_at = source.cooldown_set_at;
            self.last_error.clone_from(&source.last_error);
        }
    }

    /// Clears the transient token and cooldown state after a successful refresh.
    ///
    /// A refreshed token clears an auth failure or a short cooldown, but it must
    /// not lift an upstream restriction.
    pub fn note_refreshed(&mut self) {
        self.last_error.clear();
        self.cooldown_until = 0.0;
        self.cooldown_set_at = 0.0;
        self.token_expired = false;
    }

    /// Marks the credential as dead: only a fresh login recovers it.
    ///
    /// The reason is kept in `last_error` so the listing explains why the
    /// account stopped instead of showing an older, unrelated failure. A
    /// transient refresh failure (a proxy's HTML 401, a timeout) never reaches
    /// here; it leaves the account in service until the access token expires.
    pub fn note_login_expired(&mut self, reason: &str) {
        self.token_expired = true;
        self.last_error = reason.chars().take(200).collect();
    }

    /// A redacted view for the CLI listing.
    #[must_use]
    pub fn public(&self) -> serde_json::Value {
        serde_json::json!({
            "uid": self.uid,
            "nickname": self.nickname,
            "realm": self.realm,
            "product": self.product,
            "enabled": self.enabled,
            "tasksEnabled": self.tasks_enabled,
            "expiresAt": self.expires_at,
            "lastCheckin": self.last_checkin,
            "last_activity_report": self.last_activity_report,
            "last_error": self.last_error,
            "ready": self.is_ready(),
            "unavailable_reason": self.unavailable_reason(),
        })
    }
}

/// Coerces scalar fields that a hand-edited or legacy credential spelled with
/// the wrong JSON type, so one bad field cannot discard the whole credential.
///
/// Non-scalar blocks that still cannot deserialize (`welfare`, `credits`) are
/// dropped independently instead of costing the account its uid and token.
fn coerce_account_value(value: &serde_json::Value) -> serde_json::Value {
    let Some(source) = value.as_object() else {
        return serde_json::Value::Object(serde_json::Map::new());
    };
    let mut map = source.clone();
    coerce_string_fields(&mut map);
    coerce_bool_fields(&mut map);
    coerce_numeric_fields(&mut map);
    coerce_complex_fields(&mut map);
    serde_json::Value::Object(map)
}

/// Coerces scalar string fields onto their string spelling.
fn coerce_string_fields(map: &mut serde_json::Map<String, serde_json::Value>) {
    for key in [
        "uid",
        "nickname",
        "realm",
        "product",
        "domain",
        "accessToken",
        "refreshToken",
        "deviceToken",
        "enterpriseId",
        "source",
        "lastCheckin",
        "lastActivityReport",
        "lastError",
    ] {
        let Some(field) = map.get(key) else {
            continue;
        };
        let coerced = match field {
            serde_json::Value::String(_) => None,
            serde_json::Value::Number(number) => Some(number.to_string()),
            serde_json::Value::Bool(flag) => Some(flag.to_string()),
            _ => {
                map.remove(key);
                continue;
            }
        };
        if let Some(text) = coerced {
            map.insert(key.to_owned(), serde_json::Value::String(text));
        }
    }
}

/// Coerces boolean switches from booleans, words or 0/1.
fn coerce_bool_fields(map: &mut serde_json::Map<String, serde_json::Value>) {
    for key in ["enabled", "tasksEnabled", "tokenExpired"] {
        let Some(field) = map.get(key) else {
            continue;
        };
        let coerced = match field {
            serde_json::Value::Bool(_) => continue,
            serde_json::Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => Some(true),
                "false" | "0" | "no" | "off" => Some(false),
                _ => None,
            },
            serde_json::Value::Number(number) => match number.as_i64() {
                Some(0) => Some(false),
                Some(1) => Some(true),
                _ => None,
            },
            _ => None,
        };
        match coerced {
            Some(flag) => {
                map.insert(key.to_owned(), serde_json::Value::Bool(flag));
            }
            None => {
                map.remove(key);
            }
        }
    }
}

/// Coerces numeric fields that may have arrived as strings or floats.
fn coerce_numeric_fields(map: &mut serde_json::Map<String, serde_json::Value>) {
    if let Some(field) = map.get("priority")
        && !field.is_i64()
        && !field.is_u64()
    {
        let parsed = field
            .as_str()
            .and_then(|text| text.trim().parse::<i32>().ok())
            .or_else(|| {
                field
                    .as_f64()
                    .filter(|v| v.is_finite() && v.fract() == 0.0)
                    .and_then(|v| format!("{v:.0}").parse::<i32>().ok())
            });
        if let Some(priority) = parsed {
            map.insert("priority".to_owned(), serde_json::Value::from(priority));
        } else if !field.is_null() {
            map.remove("priority");
        }
    }
    if let Some(field) = map.get("expiresAt")
        && !field.is_i64()
        && !field.is_u64()
    {
        let parsed = field
            .as_str()
            .and_then(|text| text.trim().parse::<i64>().ok())
            .or_else(|| {
                field
                    .as_f64()
                    .filter(|v| v.is_finite() && v.fract() == 0.0)
                    .and_then(|v| format!("{v:.0}").parse::<i64>().ok())
            });
        match parsed {
            Some(expires) => {
                map.insert("expiresAt".to_owned(), serde_json::Value::from(expires));
            }
            None => {
                map.remove("expiresAt");
            }
        }
    }
    for key in [
        "addedAt",
        "cooldownUntil",
        "cooldownSetAt",
        "restrictedUntil",
        "restrictedSetAt",
    ] {
        let Some(field) = map.get(key) else {
            continue;
        };
        let parsed = field.as_f64().or_else(|| {
            field
                .as_str()
                .and_then(|text| text.trim().parse::<f64>().ok())
                .filter(|value| value.is_finite())
        });
        match parsed {
            Some(number) => {
                map.insert(key.to_owned(), serde_json::Value::from(number));
            }
            None if !field.is_null() => {
                map.remove(key);
            }
            None => {}
        }
    }
}

/// Drops malformed non-scalar blocks without discarding the credential.
fn coerce_complex_fields(map: &mut serde_json::Map<String, serde_json::Value>) {
    if map
        .get("welfare")
        .is_some_and(|value| serde_json::from_value::<WelfareProgress>(value.clone()).is_err())
    {
        map.remove("welfare");
    }
    if map.get("credits").is_some_and(|value| {
        serde_json::from_value::<crate::credits::Credits>(value.clone()).is_err()
    }) {
        map.remove("credits");
    }
}

/// Normalises an upstream expiry onto Unix seconds.
///
/// The login and refresh answers carry `expiresAt` in milliseconds, while a
/// credential exported by an older client may carry seconds. A value above the
/// plausible-seconds ceiling is milliseconds; normalising here means every
/// later comparison stays in one unit.
pub(crate) fn normalize_expires_at(value: i64) -> i64 {
    if value > 100_000_000_000 {
        value / 1000
    } else {
        value
    }
}

/// How long before expiry a token is refreshed, in seconds.
///
/// A day, not minutes: the refresh token is a 30-day `Offline` token while the
/// access token lives 28 days, so a process that is down or failing to renew
/// when the old one-hour window opens only has about two days before the login
/// is permanently gone. Entering the window a day early both widens that
/// recovery window and surfaces a revoked refresh token while the access token
/// still serves traffic, instead of at the moment it starts refusing requests.
const REFRESH_MARGIN_SECS: i64 = 24 * 60 * 60;

/// The desktop user agent for one region, used by the billing header set.
fn desktop_ua(realm: Realm) -> String {
    identity::desktop_ua(realm)
}

/// A per-account derived id: the gateway runs one process for many accounts, so
/// a process-level value would tie them together.
fn derived_id(uid: &str, salt: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in format!("{salt}|{uid}").as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Current Unix time in whole seconds.
fn now_secs_i64() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Current Unix time in seconds.
fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// The claims of a JWT, decoded without verification.
///
/// The token arrives over TLS from the official endpoint, so the gateway only
/// needs to read it; verifying the signature would add a dependency without
/// adding a guarantee.
fn jwt_claims(token: &str) -> Option<serde_json::Value> {
    let payload = token.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload))
        .ok()?;
    serde_json::from_slice(&decoded).ok()
}

/// The `sub` claim, the account's stable id.
///
/// Public because the login flow reads it before an [`Account`] exists.
pub fn jwt_uid(token: &str) -> Option<String> {
    jwt_claims(token)?
        .get("sub")?
        .as_str()
        .map(str::to_owned)
        .filter(|uid| !uid.is_empty())
}

/// The `exp` claim, in Unix seconds.
#[must_use]
pub fn jwt_exp(token: &str) -> Option<i64> {
    jwt_claims(token)?.get("exp")?.as_i64()
}

/// The enterprise id the login wrote into the token, when there is one.
fn jwt_enterprise_id(token: &str) -> Option<String> {
    let claims = jwt_claims(token)?;
    for key in ["enterpriseId", "enterprise_id", "entId"] {
        if let Some(value) = claims.get(key).and_then(serde_json::Value::as_str)
            && !value.is_empty()
        {
            return Some(value.to_owned());
        }
    }
    None
}

/// Builds a JWT with the given claims, for tests.
#[cfg(test)]
fn make_jwt(claims: &serde_json::Value) -> String {
    let header =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"alg":"none","typ":"JWT"}"#);
    let payload =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string().as_bytes());
    format!("{header}.{payload}.")
}

/// Writes an account to `dir`, creating the directory when needed.
///
/// # Errors
///
/// Returns an error when the directory or the file cannot be written.
pub fn save_to(account: &mut Account, dir: &Path) -> Result<PathBuf, std::io::Error> {
    // A credential may have been dropped in under any file name. Updating it
    // writes back to that same regular file instead of creating a second
    // `<uid>.json`, which would load as a duplicate on the next start.
    let reusable = account.path.as_ref().filter(|path| {
        path.parent() == Some(dir)
            && path
                .symlink_metadata()
                .is_ok_and(|metadata| metadata.file_type().is_file())
            && !is_reserved_credential_file(path)
    });
    let path = reusable
        .cloned()
        .unwrap_or_else(|| dir.join(credential_file_name(&account.uid)));
    let text = serde_json::to_string_pretty(&account.to_json()).unwrap_or_default();
    crate::storage::write_atomic(&path, text.as_bytes())?;
    account.path = Some(path.clone());
    Ok(path)
}

/// Sanitises a uid so it can be a file name.
fn safe_name(uid: &str) -> String {
    uid.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Credential-file stems the rest of the state directory already owns.
const RESERVED_CREDENTIAL_STEMS: [&str; 2] = ["auth", "config"];

/// Whether a path is one of the state files an account must never overwrite.
fn is_reserved_credential_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            RESERVED_CREDENTIAL_STEMS
                .iter()
                .any(|stem| name.eq_ignore_ascii_case(&format!("{stem}.json")))
        })
}

/// The filename for a credential whose uid may not be filesystem-safe.
///
/// Ordinary ASCII uids keep the historical `<uid>.json` name. Reserved names
/// (`auth`, `config`), names that would need sanitising, and names too long for
/// a filesystem get a deterministic hash instead, so two accounts cannot share
/// a file and an account can never overwrite the password or configuration.
fn credential_file_name(uid: &str) -> String {
    let safe = safe_name(uid);
    let reserved = RESERVED_CREDENTIAL_STEMS
        .iter()
        .any(|stem| safe.eq_ignore_ascii_case(stem));
    if safe == uid && !safe.is_empty() && !reserved && safe.len() <= 200 {
        return format!("{safe}.json");
    }
    let digest = digest(&SHA256, uid.as_bytes());
    let mut hex = String::with_capacity(32);
    for byte in digest.as_ref().iter().take(16) {
        let _ = write!(hex, "{byte:02x}");
    }
    format!("acct-{hex}.json")
}

/// The short prefix of an account id that log fields use.
///
/// Accounts are user-supplied data (JWT `sub` or an imported credential), so
/// the prefix is taken by characters rather than by bytes; slicing a UTF-8
/// string at byte 8 would panic on a non-ASCII uid.
#[must_use]
pub fn short_uid(uid: &str) -> String {
    uid.chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account() -> Account {
        Account::from_json(&serde_json::json!({
            "uid": "u1",
            "nickname": "tester",
            "realm": "cn",
            "accessToken": "tok",
            "refreshToken": "ref",
        }))
    }

    #[test]
    fn stored_shape_is_round_tripped() {
        let original = account();
        let restored = Account::from_json(&original.to_json());
        assert_eq!(restored.uid, "u1");
        assert_eq!(restored.nickname, "tester");
        assert_eq!(restored.realm, "cn");
        assert_eq!(restored.product, "workbuddy");
        assert!(restored.enabled);
        assert!(restored.tasks_enabled);
    }

    #[test]
    fn personal_welfare_excludes_enterprise_and_static_key_accounts() {
        assert!(account().has_personal_welfare());
        for value in [
            serde_json::json!({"realm": "cn", "accessToken": "tok", "enterpriseId": "ent-1"}),
            serde_json::json!({"realm": "cn", "accessToken": "ck_static"}),
        ] {
            let candidate = Account::from_json(&value);
            assert!(!candidate.has_personal_welfare(), "{value}");
        }
    }

    #[test]
    fn welfare_progress_round_trips_and_old_files_default_empty() {
        let original = Account::from_json(&serde_json::json!({
            "uid": "u9",
            "realm": "cn",
            "accessToken": "tok",
            "welfare": {
                "day": "2026-12-17",
                "done": ["checkin"],
                "attempts": {"growth": {"lastAt": 1, "failures": 1, "nextAt": 2}}
            }
        }));
        assert_eq!(original.welfare.day, "2026-12-17");
        assert!(
            original
                .welfare
                .is_done("2026-12-17", crate::welfare::Routine::Checkin)
        );
        let restored = Account::from_json(&original.to_json());
        assert_eq!(restored.welfare.day, "2026-12-17");
        assert_eq!(
            restored
                .welfare
                .attempts
                .get("growth")
                .map(|attempt| attempt.failures),
            Some(1)
        );
        let old = Account::from_json(&serde_json::json!({
            "uid": "u10", "realm": "cn", "accessToken": "tok",
        }));
        assert!(old.welfare.is_empty());
    }

    #[test]
    fn a_missing_token_yields_an_empty_account() {
        let restored = Account::from_json(&serde_json::json!({"nonsense": true}));
        assert_eq!(restored.uid, "");
        assert_eq!(restored.realm, "cn");
    }

    #[test]
    fn the_chat_base_follows_the_identity() {
        assert_eq!(account().chat_base_url(), "https://copilot.tencent.com");
        let vscode = Account::from_json(&serde_json::json!({
            "uid": "u2", "realm": "cn", "product": "vscode", "accessToken": "t",
        }));
        assert_eq!(vscode.chat_base_url(), "https://www.workbuddy.cn");
    }

    #[test]
    fn chat_headers_carry_the_identity_and_the_browser_shape() {
        let headers = account().headers(HeaderPurpose::Chat);
        let get = |name: &str| {
            headers
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("Authorization"), Some("Bearer tok"));
        assert_eq!(get("X-User-Id"), Some("u1"));
        assert_eq!(get("Origin"), Some("https://www.codebuddy.cn"));
        assert_eq!(get("X-CodeBuddy-Request"), Some("1"));
    }

    #[test]
    fn cli_headers_drop_the_browser_shape() {
        let cli = Account::from_json(&serde_json::json!({
            "uid": "u3", "realm": "cn", "product": "cli", "accessToken": "t",
        }));
        let headers = cli.headers(HeaderPurpose::Chat);
        assert!(!headers.iter().any(|(k, _)| k == "Origin"));
        assert!(headers.iter().any(|(k, _)| k == "x-stainless-lang"));
    }

    #[test]
    fn billing_headers_are_per_account() {
        let headers = account().headers(HeaderPurpose::Billing);
        let get = |name: &str| {
            headers
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(
            get("X-Machine-ID"),
            Some(derived_id("u1", "machine").as_str())
        );
        assert_eq!(get("X-No-Enterprise-Id"), Some("1"));
    }

    #[test]
    fn machine_ids_differ_per_account() {
        assert_ne!(derived_id("u1", "machine"), derived_id("u2", "machine"));
    }

    #[test]
    fn an_expired_token_is_not_ready() {
        let mut expired = account();
        expired.expires_at = 1;
        assert!(expired.is_expired());
        assert!(!expired.is_ready());
        assert!(expired.unavailable_reason().contains("expired"));
    }

    #[test]
    fn a_token_without_expiry_never_expires() {
        let fresh = account();
        assert!(!fresh.is_expired());
        assert!(!fresh.needs_refresh());
        assert!(fresh.is_ready());
    }

    #[test]
    fn one_wrong_scalar_type_does_not_discard_the_credential() {
        let account = Account::from_json(&serde_json::json!({
            "uid": "u1",
            "realm": "cn",
            "accessToken": "tok",
            "expiresAt": "1800000000000",
            "enabled": "false",
            "priority": "7",
            "welfare": {"day": 5},
        }));
        assert_eq!(account.uid, "u1");
        assert_eq!(account.access_token, "tok");
        assert_eq!(account.expires_at, 1_800_000_000);
        assert!(!account.enabled);
        assert_eq!(account.priority, 7);
        assert!(account.welfare.is_empty(), "bad nested block is dropped");
    }

    #[test]
    fn a_millisecond_expiry_is_stored_as_seconds() {
        let account = Account::from_json(&serde_json::json!({
            "uid": "u1", "realm": "cn", "accessToken": "t",
            "expiresAt": 1_800_000_000_000i64,
        }));
        assert_eq!(account.expires_at, 1_800_000_000);
    }

    #[test]
    fn a_near_expiry_token_is_refreshed() {
        let mut near = account();
        near.expires_at = now_secs_i64() + 60;
        assert!(near.needs_refresh());
    }

    #[test]
    fn the_renew_window_opens_a_day_before_expiry() {
        let mut token = account();
        token.expires_at = now_secs_i64() + 12 * 60 * 60;
        assert!(token.needs_refresh(), "half a day before expiry is due");
        token.expires_at = now_secs_i64() + 2 * 24 * 60 * 60;
        assert!(!token.needs_refresh(), "two days before expiry is not due");
    }

    #[test]
    fn an_operator_refresh_covers_the_window_and_refused_credentials() {
        let mut token = account();
        token.expires_at = now_secs_i64() + 10 * 24 * 60 * 60;
        token.token_expired = true;
        assert!(
            token.refresh_due_for_operator(),
            "a refused credential is re-validated on an explicit refresh"
        );
        token.token_expired = false;
        assert!(
            !token.refresh_due_for_operator(),
            "a healthy far-from-expiry token is left alone"
        );
        token.refresh_token.clear();
        token.expires_at = now_secs_i64() + 60;
        assert!(
            !token.refresh_due_for_operator(),
            "a credential without a refresh token cannot be refreshed"
        );
        let mut opaque = account();
        opaque.expires_at = 0;
        assert!(
            opaque.refresh_due_for_operator(),
            "a token without a known expiry has no window to wait for"
        );
    }

    #[test]
    fn a_dead_credential_explains_itself_and_is_not_ready() {
        let mut dead = account();
        dead.note_login_expired("login expired (HTTP 401) — sign in again");
        assert!(dead.token_expired);
        assert!(!dead.is_ready());
        assert!(dead.unavailable_reason().contains("login expired"));
        assert_eq!(dead.last_error, "login expired (HTTP 401) — sign in again");
    }

    #[test]
    fn a_login_expired_reason_survives_a_later_failure() {
        let mut dead = account();
        dead.note_login_expired("login expired — refresh refused (HTTP 401): invalid_grant");
        dead.note_failure(
            "HTTP 502 (upstream failed)",
            std::time::Duration::from_secs(60),
        );
        assert!(dead.token_expired);
        assert!(
            dead.last_error.contains("invalid_grant"),
            "the refusal reason must stay readable: {}",
            dead.last_error
        );
        assert!(
            dead.unavailable_reason().contains("login expired"),
            "the account still explains why it cannot serve"
        );
    }

    #[test]
    fn a_success_does_not_revive_a_credential_proven_dead() {
        let mut dead = account();
        dead.note_login_expired("login expired (HTTP 401) — sign in again");
        dead.note_success(now_secs() + 1.0);
        assert!(
            dead.token_expired,
            "a late success from the same token must not revive a dead credential"
        );
        assert!(!dead.is_ready());
        dead.note_refreshed();
        assert!(!dead.token_expired);
        assert!(dead.is_ready());
    }

    #[test]
    fn a_manual_welfare_run_skips_parked_credentials() {
        let mut candidate = account();
        assert!(candidate.welfare_run_candidate());
        candidate.note_login_expired("login expired — refresh refused");
        assert!(
            !candidate.welfare_run_candidate(),
            "a refused login must not receive manual welfare requests"
        );
        let mut restricted = account();
        restricted.note_restricted("403", std::time::Duration::from_hours(2));
        assert!(!restricted.welfare_run_candidate());
        let mut cooling = account();
        cooling.note_failure("502", std::time::Duration::from_secs(60));
        assert!(!cooling.welfare_run_candidate());
        let mut expired = account();
        expired.expires_at = 1;
        assert!(
            expired.welfare_run_candidate(),
            "an expired token with a refresh token can be renewed first"
        );
        expired.refresh_token.clear();
        assert!(!expired.welfare_run_candidate());
    }

    #[test]
    fn failure_parks_the_account_and_success_clears_it() {
        let mut parked = account();
        parked.note_failure("429 rate limited", std::time::Duration::from_secs(60));
        assert!(!parked.is_ready());
        assert!(parked.unavailable_reason().contains("cooling down"));
        parked.note_success(now_secs() + 1.0);
        assert!(parked.is_ready());
        assert_eq!(parked.last_error, "");
    }

    #[test]
    fn a_refresh_does_not_erase_a_cooldown_recorded_while_it_ran() {
        let mut stored = account();
        stored.note_failure(
            "HTTP 502 (upstream failed)",
            std::time::Duration::from_secs(60),
        );
        let refresh_started = stored.cooldown_set_at - 1.0;
        let mut refreshed = account();
        refreshed.access_token = "new-token".to_owned();
        refreshed.note_refreshed();
        stored.copy_refreshed_state(&refreshed, refresh_started);
        assert!(!stored.is_ready());
        assert_eq!(stored.access_token, "new-token");
        assert_eq!(stored.last_error, "HTTP 502 (upstream failed)");
        assert!(stored.unavailable_reason().contains("cooling down"));
    }

    #[test]
    fn a_refresh_still_clears_a_cooldown_that_predates_it() {
        let mut stored = account();
        stored.note_failure("login expired", std::time::Duration::from_secs(60));
        let refresh_started = stored.cooldown_set_at + 1.0;
        let mut refreshed = account();
        refreshed.note_refreshed();
        stored.copy_refreshed_state(&refreshed, refresh_started);
        assert!(stored.is_ready());
        assert_eq!(stored.last_error, "");
    }

    #[test]
    fn a_disabled_account_is_not_ready() {
        let mut off = account();
        off.enabled = false;
        assert_eq!(off.unavailable_reason(), "disabled");
    }

    #[test]
    fn an_unknown_realm_is_normalised_to_china() {
        let cn = account();
        assert!(cn.can_checkin());
        let intl = Account::from_json(&serde_json::json!({
            "uid": "u4", "realm": "intl", "accessToken": "t",
        }));
        assert_eq!(intl.realm, "cn");
        assert!(intl.can_checkin());
    }

    #[test]
    fn checkin_is_skipped_after_it_ran_today() {
        let mut done = account();
        done.last_checkin = crate::clock::beijing_now()
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        assert!(!done.can_checkin());
    }

    #[test]
    fn jwt_claims_are_read_without_verification() {
        let token = make_jwt(&serde_json::json!({"sub": "uid-42", "exp": 4_102_444_800_i64}));
        assert_eq!(jwt_uid(&token).as_deref(), Some("uid-42"));
        assert_eq!(jwt_exp(&token), Some(4_102_444_800));
        assert_eq!(jwt_uid("not-a-jwt"), None);
        assert_eq!(jwt_uid("a.b.c"), None);
    }

    #[test]
    fn the_uid_falls_back_to_the_token_claims() {
        let token = make_jwt(&serde_json::json!({"sub": "from-token"}));
        let loaded = Account::from_json(&serde_json::json!({"accessToken": token}));
        assert_eq!(loaded.uid, "from-token");
    }

    #[test]
    fn file_names_are_sanitised() {
        assert_eq!(safe_name("abc-DEF_123"), "abc-DEF_123");
        assert_eq!(safe_name("../etc/passwd"), "___etc_passwd");
    }

    #[test]
    fn unsafe_or_reserved_uids_get_distinct_hashed_files() {
        assert_eq!(credential_file_name("abc-DEF_123"), "abc-DEF_123.json");
        assert!(credential_file_name("auth").starts_with("acct-"));
        assert!(credential_file_name("CONFIG").starts_with("acct-"));
        assert_ne!(credential_file_name("a/b"), credential_file_name("a_b"));
        assert!(credential_file_name("../etc/passwd").starts_with("acct-"));
        assert!(credential_file_name("账号账号账号").starts_with("acct-"));
        assert!(credential_file_name(&"x".repeat(201)).starts_with("acct-"));
    }

    #[test]
    fn saving_a_reserved_uid_does_not_overwrite_the_password_file() {
        let dir = std::env::temp_dir().join(format!(
            "wb2api-auth-file-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(dir.join("auth.json"), "password digest").unwrap_or_else(|e| panic!("{e}"));
        let mut stored = Account::from_json(&serde_json::json!({
            "uid": "auth",
            "accessToken": "tok",
        }));
        let path = save_to(&mut stored, &dir).unwrap_or_else(|e| panic!("{e}"));
        assert_ne!(
            path.file_name().and_then(|name| name.to_str()),
            Some("auth.json")
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("auth.json")).unwrap_or_default(),
            "password digest"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn short_uid_never_splits_a_character() {
        assert_eq!(short_uid("12345678"), "12345678");
        assert_eq!(short_uid("账号账号账号"), "账号账号账号");
        assert_eq!(short_uid("1234567中"), "1234567中");
    }

    #[test]
    fn an_account_round_trips_through_disk() {
        let dir = std::env::temp_dir().join(format!("wb2api-test-{}", std::process::id()));
        let mut stored = account();
        let path = save_to(&mut stored, &dir).unwrap_or_else(|e| panic!("save failed: {e}"));
        assert!(path.exists());
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let restored = Account::from_json(
            &serde_json::from_str::<serde_json::Value>(&text).unwrap_or(serde_json::Value::Null),
        );
        assert_eq!(restored.uid, "u1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_restriction_parks_the_account_and_survives_a_refresh() {
        let mut account = account();
        account.note_restricted("code 11140", std::time::Duration::from_secs(7200));
        assert!(!account.is_ready());
        assert!(account.unavailable_reason().contains("restricted"));
        // A token refresh is not an upstream unblock.
        account.note_refreshed();
        assert!(!account.is_ready());
        assert!(account.restricted_until > 0.0);
        // A real success is proof the restriction was lifted.
        account.note_success(now_secs() + 1.0);
        assert!(account.is_ready());
    }

    #[test]
    fn an_older_success_does_not_clear_a_newer_restriction() {
        let mut account = account();
        account.note_restricted("code 11140", std::time::Duration::from_secs(7200));
        let set_at = account.restricted_set_at;
        account.note_success(set_at - 1.0);
        assert!(!account.is_ready());
        assert!(account.restricted_until > 0.0);
        account.note_success(set_at + 1.0);
        assert!(account.is_ready());
    }

    #[test]
    fn repeated_restrictions_do_not_extend_the_window() {
        let mut account = account();
        account.note_restricted("", std::time::Duration::from_secs(60));
        let first = account.restricted_until;
        account.note_restricted("", std::time::Duration::from_secs(7200));
        assert!((account.restricted_until - first).abs() < 0.001);
    }

    #[test]
    fn the_restriction_is_serialised_in_the_credential_shape() {
        let mut account = account();
        account.restricted_until = 4_000_000_000.0;
        let json = account.to_json();
        assert_eq!(json["restrictedUntil"], 4_000_000_000.0);
        let restored = Account::from_json(&json);
        assert!((restored.restricted_until - 4_000_000_000.0).abs() < 0.001);
    }

    #[test]
    fn a_china_desktop_request_carries_the_account_device_token() {
        let account = Account::from_json(&serde_json::json!({
            "uid": "u1", "realm": "cn", "product": "workbuddy",
            "accessToken": "tok", "deviceToken": "device-1",
        }));
        let headers = account.headers(HeaderPurpose::Chat);
        assert!(
            headers
                .iter()
                .any(|(name, value)| name == "X-Device-Token" && value == "device-1")
        );
    }

    #[test]
    fn an_unknown_vscode_device_is_marked_as_the_sdk_failure() {
        let account = Account::from_json(&serde_json::json!({
            "uid": "u1", "realm": "cn", "product": "vscode", "accessToken": "tok",
        }));
        let headers = account.headers(HeaderPurpose::Chat);
        assert!(headers.iter().any(|(name, value)| {
            name == "X-Device-Token-Error" && value == "sdk_not_initialized"
        }));
        assert!(!headers.iter().any(|(name, _)| name == "X-Device-Token"));
    }

    #[test]
    fn the_cli_identity_has_no_device_token_headers() {
        let account = Account::from_json(&serde_json::json!({
            "uid": "u1", "realm": "cn", "product": "cli",
            "accessToken": "tok", "deviceToken": "device-1",
        }));
        let headers = account.headers(HeaderPurpose::Chat);
        assert!(
            !headers
                .iter()
                .any(|(name, _)| name.starts_with("X-Device-Token"))
        );
    }
}
