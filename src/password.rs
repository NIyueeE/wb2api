//! The operator password: how it is stored, verified and changed.
//!
//! The gateway starts with no keys configured, which used to leave the admin
//! routes wide open. The reference implementation closed that with a default
//! password of `admin`; a well-known credential on a port-mapped service is not
//! a control, so this module does the opposite — the first start mints a random
//! password, shows it once, and refuses to forget that it has not been changed.
//!
//! Only a PBKDF2-HMAC-SHA256 digest is ever written to disk, with a per-password
//! random salt and 600,000 iterations (the OWASP figure for this KDF). `ring` is
//! already in the tree as rustls's crypto provider, so reusing it keeps the
//! dependency surface unchanged and puts the derivation inside the same
//! implementation browsers use.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ring::pbkdf2;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The PBKDF2 iteration count.
///
/// High enough that a stolen file is expensive to attack, low enough that a
/// login stays interactive; the derivation runs on a blocking thread (see
/// [`crate::api::admin`]) so the cost never lands on the async runtime.
pub const PBKDF2_ROUNDS: u32 = 600_000;
/// The largest stored iteration count a verify will honour.
///
/// The iteration count travels with the record so a future increase cannot
/// lock anyone out, but an edited or corrupt record must not be able to stall
/// every login for minutes. Ten million is far above any KDF setting this
/// project would use and still bounded.
const MAX_PASSWORD_ROUNDS: u32 = 10_000_000;
/// The derived key length in bytes.
const KEY_LEN: usize = 32;
/// The salt length in bytes.
const SALT_LEN: usize = 16;
/// The shortest password a change request accepts.
///
/// Length is the only rule: composition rules push people towards predictable
/// substitutions, while a passphrase of a dozen characters or more is both
/// easier to remember and harder to guess.
pub const MIN_PASSWORD_LEN: usize = 12;

/// The stored password record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasswordRecord {
    /// The hex-encoded derived key.
    pub password_hash: String,
    /// The hex-encoded salt.
    pub password_salt: String,
    /// The iteration count this digest was made with.
    pub password_rounds: u32,
    /// Unix seconds at which the password was set.
    pub created_at: f64,
    /// Whether this is the first-start password that has never been changed.
    #[serde(default)]
    pub bootstrap: bool,
}

/// Why a password was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasswordError {
    /// The candidate is too short.
    TooShort,
    /// The candidate is only whitespace or control characters.
    Blank,
    /// The candidate is the password already in use.
    Unchanged,
    /// The current password supplied for a change is wrong.
    WrongCurrent,
    /// The stored record cannot be read.
    Corrupt(String),
}

impl std::fmt::Display for PasswordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooShort => write!(
                f,
                "a password must be at least {MIN_PASSWORD_LEN} characters long"
            ),
            Self::Blank => f.write_str("a password cannot be only whitespace"),
            Self::Unchanged => f.write_str("the new password must differ from the current one"),
            Self::WrongCurrent => f.write_str("the current password is wrong"),
            Self::Corrupt(detail) => write!(f, "the stored password cannot be read: {detail}"),
        }
    }
}

impl PasswordRecord {
    /// Derives a record for a fresh password.
    ///
    /// # Errors
    ///
    /// Returns an error when the candidate does not satisfy the length rule.
    pub fn new(password: &str) -> Result<Self, PasswordError> {
        validate(password)?;
        let salt = random_bytes(SALT_LEN);
        let (hash, salt_hex) = derive(password, &salt, PBKDF2_ROUNDS);
        Ok(Self {
            password_hash: hash,
            password_salt: salt_hex,
            password_rounds: PBKDF2_ROUNDS,
            created_at: now_secs(),
            bootstrap: false,
        })
    }

    /// Builds the first-start record and returns the password to show once.
    ///
    /// The generated value is 32 hexadecimal characters — 122 bits of
    /// randomness, which is not something to memorise. It exists so the gateway
    /// never starts unauthenticated, and [`PasswordRecord::bootstrap`] stays
    /// `true` until an operator replaces it, which is what the login answer
    /// reports as `mustChange`.
    #[must_use]
    pub fn bootstrap() -> (Self, String) {
        let password = Uuid::new_v4().simple().to_string();
        let salt = random_bytes(SALT_LEN);
        let (hash, salt_hex) = derive(&password, &salt, PBKDF2_ROUNDS);
        let record = Self {
            password_hash: hash,
            password_salt: salt_hex,
            password_rounds: PBKDF2_ROUNDS,
            created_at: now_secs(),
            bootstrap: true,
        };
        (record, password)
    }

    /// Builds a cheap record that accepts no password.
    ///
    /// An [`crate::api::AppState`] needs a password field before `serve`
    /// installs the loaded record. Deriving a real PBKDF2 digest there spent
    /// 600,000 rounds on every state construction for a value immediately
    /// replaced (and once per test router). The placeholder's digest is not
    /// valid hex, so [`Self::verify`] refuses every candidate until a real
    /// record replaces it.
    #[must_use]
    pub fn placeholder() -> Self {
        Self {
            password_hash: "!".to_owned(),
            password_salt: "!".to_owned(),
            password_rounds: 1,
            created_at: 0.0,
            bootstrap: true,
        }
    }

    /// Whether the stored password is still the one from the first start.
    #[must_use]
    pub fn is_bootstrap(&self) -> bool {
        self.bootstrap
    }

    /// Checks a candidate against the stored digest.
    ///
    /// A record whose hex cannot be read answers `false` rather than failing
    /// the login route; startup rejects a malformed record instead of silently
    /// replacing it, so this only matters for a record already in memory.
    #[must_use]
    pub fn verify(&self, password: &str) -> bool {
        let Some(salt) = decode_hex(&self.password_salt) else {
            return false;
        };
        let Some(expected) = decode_hex(&self.password_hash) else {
            return false;
        };
        // `ring` derives the candidate and compares it in constant time, which
        // is what keeps a wrong password from leaking how much of the digest it
        // got right. The iteration count travels with the record, so raising it
        // later does not lock anyone out.
        if self.password_rounds > MAX_PASSWORD_ROUNDS {
            return false;
        }
        let Some(rounds) = std::num::NonZeroU32::new(self.password_rounds.max(1)) else {
            return false;
        };
        pbkdf2::verify(
            pbkdf2::PBKDF2_HMAC_SHA256,
            rounds,
            &salt,
            password.as_bytes(),
            &expected,
        )
        .is_ok()
    }

    /// Replaces the password after checking the current one.
    ///
    /// # Errors
    ///
    /// Returns [`PasswordError::Unchanged`] when the current password is wrong,
    /// or the validation error of the candidate.
    pub fn change(&mut self, current: &str, new: &str) -> Result<(), PasswordError> {
        if !self.verify(current) {
            return Err(PasswordError::WrongCurrent);
        }
        validate(new)?;
        if new == current {
            return Err(PasswordError::Unchanged);
        }
        let salt = random_bytes(SALT_LEN);
        let (hash, salt_hex) = derive(new, &salt, PBKDF2_ROUNDS);
        self.password_hash = hash;
        self.password_salt = salt_hex;
        self.password_rounds = PBKDF2_ROUNDS;
        self.created_at = now_secs();
        self.bootstrap = false;
        Ok(())
    }

    /// The path of the password file inside an accounts directory.
    #[must_use]
    pub fn path(accounts_dir: &Path) -> PathBuf {
        accounts_dir.join("auth.json")
    }

    /// Reads the stored record, if there is one, treating any failure as absent.
    ///
    /// This is a best-effort view for tests and diagnostics; startup uses
    /// [`Self::read`] so an unreadable or malformed file is reported instead of
    /// silently replaced with a freshly minted password.
    #[must_use]
    pub fn load(accounts_dir: &Path) -> Option<Self> {
        match Self::read(accounts_dir) {
            Ok(record) => record,
            Err(err) => {
                tracing::warn!("cannot read {}: {err}", Self::path(accounts_dir).display());
                None
            }
        }
    }

    /// Reads the stored record, distinguishing “not created yet” from a file
    /// that exists but cannot be used.
    ///
    /// # Errors
    ///
    /// Returns the read error, or an `InvalidData` error when the file is not
    /// a valid password record. Only `Ok(None)` means the gateway may mint a
    /// first-start password; an existing unreadable file must not be replaced.
    pub fn read(accounts_dir: &Path) -> std::io::Result<Option<Self>> {
        let path = Self::path(accounts_dir);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        let record: Self = serde_json::from_str(&text).map_err(|err| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("malformed password record: {err}"),
            )
        })?;
        if record.password_rounds == 0 || record.password_rounds > MAX_PASSWORD_ROUNDS {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "password record has an out-of-range iteration count ({})",
                    record.password_rounds
                ),
            ));
        }
        Ok(Some(record))
    }

    /// Writes the record to disk.
    ///
    /// # Errors
    ///
    /// Returns an error when the directory cannot be created or the file cannot
    /// be written.
    pub fn save(&self, accounts_dir: &Path) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|err| std::io::Error::other(err.to_string()))?;
        crate::storage::write_atomic(&Self::path(accounts_dir), text.as_bytes())
    }

    /// Loads the record, minting and persisting a bootstrap password when there
    /// is none.
    ///
    /// The `Option` in the answer is the freshly generated password, shown once
    /// by the caller. A record that cannot be saved is still used for this
    /// process: an operator who cannot write the file can still sign in and fix
    /// the permissions, and the next start tries again.
    ///
    /// # Errors
    ///
    /// Returns an error when the existing password file cannot be read or
    /// parsed. Only an absent file is treated as a first start; an unreadable
    /// or malformed one must not be overwritten with a fresh password.
    pub fn load_or_bootstrap(accounts_dir: &Path) -> std::io::Result<(Self, Option<String>)> {
        if let Some(record) = Self::read(accounts_dir)? {
            return Ok((record, None));
        }
        let (record, password) = Self::bootstrap();
        if let Err(err) = record.save(accounts_dir) {
            tracing::warn!(
                "cannot persist the admin password to {}: {err}",
                Self::path(accounts_dir).display()
            );
        }
        Ok((record, Some(password)))
    }
}

/// Checks a candidate password against the policy.
fn validate(password: &str) -> Result<(), PasswordError> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(PasswordError::TooShort);
    }
    if password.trim().is_empty() || password.chars().any(char::is_control) {
        return Err(PasswordError::Blank);
    }
    Ok(())
}

/// Derives a digest, returning the hex of the key and of the salt used.
fn derive(password: &str, salt: &[u8], rounds: u32) -> (String, String) {
    let mut key = [0u8; KEY_LEN];
    if let Some(rounds) = std::num::NonZeroU32::new(rounds) {
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            rounds,
            salt,
            password.as_bytes(),
            &mut key,
        );
    }
    (encode_hex(&key), encode_hex(salt))
}

/// Random bytes from the same generator the conversation ids use.
fn random_bytes(len: usize) -> Vec<u8> {
    // A v4 UUID is 16 random bytes; concatenating whole UUIDs and truncating
    // keeps the randomness uniform rather than stretching a shorter value.
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        out.extend_from_slice(Uuid::new_v4().as_bytes());
    }
    out.truncate(len);
    out
}

/// Compares two byte slices without leaking where they first differ.
///
/// The length check is not constant time on purpose: a key's length is not a
/// secret, and refusing early avoids deriving anything for a candidate that
/// cannot possibly match.
#[must_use]
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Hex-encodes bytes.
fn encode_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Hex-decodes a string, mapping anything else to `None`.
fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let high = hex_value(bytes[index])?;
        let low = hex_value(bytes[index + 1])?;
        out.push((high << 4) | low);
        index += 2;
    }
    Some(out)
}

/// The value of one hex digit.
fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Unix seconds now.
fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |span| span.as_secs_f64())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cheap_record(password: &str) -> PasswordRecord {
        // 1,000 rounds keeps the suite fast; the record carries its own count,
        // so a record written for a test verifies exactly like a real one.
        let salt = random_bytes(SALT_LEN);
        let (hash, salt_hex) = derive(password, &salt, 1_000);
        PasswordRecord {
            password_hash: hash,
            password_salt: salt_hex,
            password_rounds: 1_000,
            created_at: now_secs(),
            bootstrap: false,
        }
    }

    #[test]
    fn a_record_round_trips_through_json() {
        let record = cheap_record("correct horse battery");
        let text = serde_json::to_string(&record).unwrap_or_else(|e| panic!("encode: {e}"));
        let back: PasswordRecord =
            serde_json::from_str(&text).unwrap_or_else(|e| panic!("decode: {e}"));
        assert!(back.verify("correct horse battery"));
        assert!(!back.verify("correct horse batter"));
    }

    #[test]
    fn the_same_password_derives_different_digests() {
        let first = cheap_record("same password here");
        let second = cheap_record("same password here");
        assert_ne!(first.password_salt, second.password_salt);
        assert_ne!(first.password_hash, second.password_hash);
    }

    #[test]
    fn a_corrupt_record_refuses_every_password() {
        let mut record = cheap_record("anything at all");
        record.password_hash = "not hex".to_owned();
        assert!(!record.verify("anything at all"));
        record.password_hash = "zz".to_owned();
        assert!(!record.verify("anything at all"));
    }

    #[test]
    fn changing_a_password_needs_the_current_one() {
        let mut record = cheap_record("the current password");
        assert!(
            record
                .change("the current password", "a brand new one")
                .is_ok()
        );
        assert!(record.verify("a brand new one"));
        assert!(!record.verify("the current password"));
        assert!(!record.bootstrap, "a change clears the bootstrap flag");

        let Err(err) = record.change("wrong current one", "yet another one") else {
            panic!("a wrong current password must be refused");
        };
        assert_eq!(err, PasswordError::WrongCurrent);
        assert!(
            record.verify("a brand new one"),
            "a refused change keeps the old one"
        );
    }

    #[test]
    fn the_policy_rejects_short_and_blank_passwords() {
        assert_eq!(validate("short"), Err(PasswordError::TooShort));
        assert_eq!(validate("             "), Err(PasswordError::Blank));
        assert_eq!(validate("tab\tand\nmore"), Err(PasswordError::Blank));
        assert!(validate("a long enough one").is_ok());
    }

    #[test]
    fn a_bootstrap_password_is_long_and_random() {
        let (first, password) = PasswordRecord::bootstrap();
        let (second, other) = PasswordRecord::bootstrap();
        assert!(first.is_bootstrap());
        assert_ne!(
            password, other,
            "two starts must not mint the same password"
        );
        assert!(password.len() >= MIN_PASSWORD_LEN);
        assert!(first.verify(&password));
        assert!(second.verify(&other));
    }

    #[test]
    fn a_record_survives_a_round_trip_on_disk() {
        let dir = std::env::temp_dir().join(format!("wb2api-pw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let record = cheap_record("on disk at least");
        record.save(&dir).unwrap_or_else(|e| panic!("save: {e}"));
        let back = PasswordRecord::load(&dir).unwrap_or_else(|| panic!("load"));
        assert!(back.verify("on disk at least"));
        assert!(!back.verify("on disk at leas"));
        assert!(PasswordRecord::load(&dir.join("nope")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_malformed_file_is_ignored_rather_than_fatal() {
        let dir = std::env::temp_dir().join(format!("wb2api-pw-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir: {e}"));
        std::fs::write(dir.join("auth.json"), "{not json").unwrap_or_else(|e| panic!("write: {e}"));
        assert!(PasswordRecord::load(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_refuses_to_replace_a_malformed_password_file() {
        let dir = std::env::temp_dir().join(format!("wb2api-pw-refuse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir: {e}"));
        std::fs::write(dir.join("auth.json"), "{not json").unwrap_or_else(|e| panic!("write: {e}"));
        let err = PasswordRecord::load_or_bootstrap(&dir)
            .err()
            .unwrap_or_else(|| panic!("a malformed record must refuse startup"));
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(
            std::fs::read_to_string(dir.join("auth.json")).unwrap_or_default(),
            "{not json",
            "the existing file must not be replaced"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_out_of_range_iteration_count_is_refused() {
        let dir = std::env::temp_dir().join(format!("wb2api-pw-rounds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir: {e}"));
        let mut record = cheap_record("a long enough password");
        record.password_rounds = 4_000_000_000;
        record.save(&dir).unwrap_or_else(|e| panic!("save: {e}"));
        let err = PasswordRecord::read(&dir)
            .err()
            .unwrap_or_else(|| panic!("an absurd iteration count must be refused"));
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_password_file_is_the_only_case_that_bootstraps() {
        let dir = std::env::temp_dir().join(format!("wb2api-pw-first-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (record, minted) =
            PasswordRecord::load_or_bootstrap(&dir).unwrap_or_else(|e| panic!("bootstrap: {e}"));
        let password = minted.unwrap_or_else(|| panic!("the first start prints a password"));
        assert!(record.is_bootstrap());
        assert!(record.verify(&password));
        let (again, none) =
            PasswordRecord::load_or_bootstrap(&dir).unwrap_or_else(|e| panic!("load: {e}"));
        assert!(none.is_none());
        assert!(again.verify(&password));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hex_round_trips_and_rejects_junk() {
        assert_eq!(encode_hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
        assert_eq!(decode_hex("000fa5ff"), Some(vec![0x00, 0x0f, 0xa5, 0xff]));
        assert_eq!(decode_hex("abc"), None);
        assert_eq!(decode_hex("zz"), None);
        assert_eq!(decode_hex(""), Some(Vec::new()));
    }

    #[test]
    fn constant_time_eq_only_matches_equal_slices() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(!constant_time_eq(b"", b"a"));
    }
}
