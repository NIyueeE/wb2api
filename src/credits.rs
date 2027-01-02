//! The credit balance: what an account has left, what it is made of, and when
//! it lapses.
//!
//! The upstream publishes this on the billing host in three calls — a resource
//! summary that names the packages, then a free-package and a paid-package list
//! that carry the per-package numbers. Nothing here is a single "balance"
//! endpoint: a balance is the sum of packages, and the interesting parts (which
//! package is being drawn down, which one lapses next) only exist per package.
//!
//! Two details are worth knowing before trusting a number from here:
//!
//! - **Expiry is the deduction deadline, not the cycle boundary.** A package's
//!   `DeductionEndTime` is when the credits stop being redeemable;
//!   `CycleEndTime` is only the billing period's edge. For a free package the
//!   two can be eight years apart, so treating the cycle end as the expiry would
//!   report every free account as "expiring at the end of the month" forever.
//! - **Enterprise accounts have no personal packages.** Their credit lives on a
//!   separate usage endpoint that answers with four fields, so it is synthesised
//!   into one package. Asking the personal endpoint for an enterprise account
//!   returns `0/0`, which reads as "out of credits" rather than "wrong endpoint".

use std::sync::LazyLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::account::Account;
use crate::auth::AuthFlow;
use crate::error::{Error, Result};
use crate::http::HttpClient;
use crate::pool::AccountPool;

/// The resource summary, which names the packages an account holds.
const RESOURCE_SUMMARY_PATH: &str = "/billing/meter/get-user-resource-summary";
/// The free-package list.
const RESOURCE_FREE_PATH: &str = "/billing/meter/get-user-resource-free-packages";
/// The paid-package list.
const RESOURCE_PAID_PATH: &str = "/billing/meter/get-user-resource-paid-packages";
/// The enterprise usage endpoint.
const ENTERPRISE_USAGE_PATH: &str = "/billing/meter/get-enterprise-user-usage";
/// The enterprise usage endpoint under the versioned prefix.
const ENTERPRISE_USAGE_V2_PATH: &str = "/v2/billing/meter/get-enterprise-user-usage";

/// Whether a token is a static platform key rather than an OAuth credential.
///
/// The same test the identity headers apply: a `ck_` / `pt_` prefix. Such a key
/// is not a JWT — it cannot be refreshed and carries no expiry — and the billing
/// service treats it as a different kind of caller.
#[must_use]
pub fn is_api_key(token: &str) -> bool {
    token.starts_with("ck_") || token.starts_with("pt_")
}
/// How far ahead a package with no stated expiry is treated as permanent.
///
/// 730 days is the reference implementation's sentinel: a horizon beyond it is
/// not an expiry the operator can plan around, so it is reported as
/// `no_expiry` instead of a countdown nobody will ever see finish.
const EXPIRY_SENTINEL_DAYS: f64 = 730.0;
/// The seconds in a day, for the horizon comparisons.
const SECONDS_PER_DAY: f64 = 86_400.0;
/// How many package entries one list request asks for.
const PACKAGE_PAGE_SIZE: u32 = 200;

/// One credit package.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CreditPackage {
    /// The package's display name.
    pub name: String,
    /// The upstream's package code.
    pub package_code: String,
    /// The product this package belongs to.
    pub product_name: String,
    /// The sub-product, when the upstream splits it that finely.
    pub sub_product_name: String,
    /// Why it was granted, when the upstream records a reason.
    pub grant_reason: String,
    /// The upstream's resource id.
    pub resource_id: String,
    /// The deal name, for packages bought through a campaign.
    pub deal_name: String,
    /// When the package was granted, as the upstream words it.
    pub create_time: String,
    /// What is left.
    pub remain: f64,
    /// What has been spent.
    pub used: f64,
    /// The package's face value.
    pub size: f64,
    /// The unit the numbers are in.
    pub unit: String,
    /// Whether the upstream is currently drawing from this package.
    pub in_usage: bool,
    /// Whether the package renews itself.
    pub auto_renew: bool,
    /// The billing period's start.
    pub cycle_start_time: String,
    /// The billing period's end — not the expiry.
    pub cycle_end_time: String,
    /// When the credits stop being redeemable.
    pub expire_time: String,
    /// Days until the credits lapse; negative once they have, and `None` when
    /// there is no expiry an operator can plan around.
    pub days_left: Option<f64>,
    /// Whether the credits have already lapsed.
    pub is_expired: bool,
    /// The upstream's raw status code.
    pub status: i64,
}

impl CreditPackage {
    /// Whether this package still holds something an operator can spend.
    #[must_use]
    pub fn is_spendable(&self) -> bool {
        self.remain > 0.0 && !self.is_expired
    }

    /// The package's absolute expiry as Unix seconds, when its stamp parses.
    ///
    /// The stored `is_expired`/`days_left` fields are a snapshot at fetch time;
    /// selection uses this live value so a package that lapsed since the
    /// snapshot is not treated as spendable forever.
    #[must_use]
    pub fn expiry_epoch(&self) -> Option<i64> {
        parse_stamp(&self.expire_time).map(|at| at.timestamp())
    }

    /// Whether this package holds spendable credits at `now`.
    ///
    /// A package with no parseable deadline is treated as non-expiring, which
    /// matches how the balance listing labels a permanent grant — unless the
    /// snapshot already marks it expired (an imported or older credential can
    /// carry `isExpired: true` with no parsable deadline). Honouring that flag
    /// keeps ranking and [`EarliestExpiring`] from disagreeing about the same
    /// package.
    #[must_use]
    pub fn is_spendable_at(&self, now: i64) -> bool {
        self.remain > 0.0 && !self.is_expired && self.expiry_epoch().is_none_or(|at| at > now)
    }

    /// Whether the package has no expiry an operator can plan around.
    ///
    /// Either the upstream named no deadline, or the one it named is so far out
    /// that counting down to it would be theatre. Both read as `days_left:
    /// None`; a far deadline still shows its date in `expire_time`.
    #[must_use]
    pub fn has_no_expiry(&self) -> bool {
        self.days_left.is_none()
    }

    /// The package's state, in the words a listing shows.
    #[must_use]
    pub fn state(&self) -> &'static str {
        if self.is_expired {
            "expired"
        } else if self.remain <= 0.0 {
            "used_up"
        } else if self.in_usage {
            "active"
        } else {
            "available"
        }
    }

    /// The package as an operator reads it.
    ///
    /// The stored shape is the upstream's facts; this adds the one thing that
    /// is computed rather than received, so a client does not have to rederive
    /// the state from three fields to label a row.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut object = serde_json::to_value(self).unwrap_or_default();
        if let Some(map) = object.as_object_mut() {
            map.insert("state".to_owned(), Value::String(self.state().to_owned()));
        }
        object
    }
}

/// The package that lapses soonest among those still holding credits.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EarliestExpiring {
    /// The package's name.
    pub name: String,
    /// The package's code.
    pub package_code: String,
    /// What is left in it.
    pub remain: f64,
    /// The billing period's end.
    pub cycle_end_time: String,
    /// When the credits lapse.
    pub expire_time: String,
    /// Days until they lapse.
    pub days_left: f64,
}

/// One account's credit snapshot.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Credits {
    /// The sum of every package's remainder.
    pub remain: f64,
    /// The sum of every package's spend.
    pub used: f64,
    /// The sum of every package's face value.
    pub size: f64,
    /// The share of the total that has been spent, in percent.
    pub used_percent: f64,
    /// The share of the total that is left, in percent.
    pub remain_percent: f64,
    /// Whether the upstream calls this a paid account.
    pub is_paid_user: bool,
    /// The package that lapses soonest, if any still holds credits.
    pub earliest_expiring: Option<EarliestExpiring>,
    /// Every package, in the order an operator should read them.
    pub packages: Vec<CreditPackage>,
    /// Unix seconds at which this snapshot was taken.
    pub updated_at: i64,
    /// The snapshot's Beijing timestamp, for a listing.
    pub updated_iso: String,
    /// Whether the numbers came from the enterprise endpoint.
    #[serde(default)]
    pub enterprise: bool,
    /// Whether this snapshot is incomplete: assembled from summary totals
    /// because no package list was available, or one package list failed or was
    /// refused. Such rows carry no reliable expiry information and must not make
    /// auto mode treat the balance as permanent; it is retried and never
    /// replaces a previously detailed snapshot.
    #[serde(default)]
    pub partial: bool,
}

impl Credits {
    /// Whether the snapshot says the account is out of redeemable credits.
    #[must_use]
    pub fn is_empty_balance(&self) -> bool {
        self.remain <= 0.0
    }

    /// The soonest expiry among packages that still hold credits at `now`.
    ///
    /// Unlike [`Credits::earliest_expiring`], this recomputes expiry from the
    /// stored timestamp instead of trusting the snapshot's `is_expired` flag.
    /// `None` means no spendable package has a parseable deadline.
    #[must_use]
    pub fn earliest_expiry_at(&self, now: i64) -> Option<i64> {
        self.packages
            .iter()
            .filter(|package| package.is_spendable_at(now))
            .filter_map(CreditPackage::expiry_epoch)
            .min()
    }

    /// Whether any package still holds spendable credits at `now`.
    ///
    /// A stored snapshot with packages uses their live expiry check; a snapshot
    /// with no package list falls back to its `remain` total.
    #[must_use]
    pub fn has_spendable_at(&self, now: i64) -> bool {
        if self.packages.is_empty() {
            return self.remain > 0.0;
        }
        self.packages
            .iter()
            .any(|package| package.is_spendable_at(now))
    }

    /// Builds the totals from a parsed package list.
    ///
    /// The percentages are computed here rather than formatted as strings: a
    /// client that wants `"12.3%"` can format it, and one that wants to draw a
    /// bar gets a number instead of parsing text back.
    #[must_use]
    pub fn from_packages(packages: Vec<CreditPackage>, is_paid_user: bool) -> Self {
        let remain = round2(packages.iter().map(|p| p.remain).sum());
        let used = round2(packages.iter().map(|p| p.used).sum());
        let size = round2(packages.iter().map(|p| p.size).sum());
        let (used_percent, remain_percent) = if size > 0.0 {
            (round2(used / size * 100.0), round2(remain / size * 100.0))
        } else {
            (0.0, 100.0)
        };
        let earliest_expiring = earliest_expiring(&packages);
        let updated_at = now_secs();
        Self {
            remain,
            used,
            size,
            used_percent,
            remain_percent,
            is_paid_user,
            earliest_expiring,
            packages,
            updated_at,
            updated_iso: iso_stamp(updated_at),
            enterprise: false,
            partial: false,
        }
    }
}

/// Whether one account's stored credit snapshot is due for a refresh.
///
/// A missing snapshot, a zero timestamp (an imported/legacy empty object), a
/// partial snapshot, or one older than `refresh_after` is due. The scheduler
/// uses this to keep auto mode's ranking from running on stale data without
/// refreshing accounts that were just updated.
#[must_use]
pub fn snapshot_due(account: &Account, now: i64, refresh_after: Duration) -> bool {
    let Some(credits) = account.credits.as_ref() else {
        return true;
    };
    if credits.partial {
        return true;
    }
    if credits.updated_at <= 0 {
        return true;
    }
    let interval = i64::try_from(refresh_after.as_secs()).unwrap_or(i64::MAX);
    now.saturating_sub(credits.updated_at) >= interval
}

/// Serialises credit sweeps across the admin route, the scheduler and
/// on-demand refreshes.
///
/// A background sweep and an operator refresh at the same time would spend two
/// billing requests per account and race their snapshots; callers take this
/// lock for the whole sweep.
#[must_use]
pub fn sweep_lock() -> &'static tokio::sync::Mutex<()> {
    static SWEEP: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));
    &SWEEP
}

/// Whether a credit refresh may contact the upstream for this account.
///
/// A ready account qualifies; so does one whose access token expired but still
/// has a refresh token, because the billing call will renew it first. Parked
/// states (disabled for dispatch, login expired, restricted, cooling unless the
/// caller allows it) are not the sweep's to wake. This is the shared eligibility
/// rule for the snapshot refresh and the manual sweep.
#[must_use]
pub fn refreshable(account: &Account, allow_cooling: bool) -> bool {
    let token_usable = !account.token_expired
        && !account.access_token.is_empty()
        && !is_api_key(&account.access_token)
        && (!account.is_expired() || !account.refresh_token.is_empty());
    account.enabled
        && token_usable
        && !account.restriction_active()
        && (allow_cooling || !account.cooldown_active())
}

/// Refreshes and persists one account's credit snapshot.
///
/// The account is re-read from the pool; only the credit snapshot is written
/// back here. A token rotation performed by the billing call is persisted by
/// [`AuthFlow::refresh_for`] itself, so a concurrent chat/admin refresh can
/// never be overwritten by this snapshot's pre-await copy.
///
/// # Errors
///
/// Returns an error when the account is unknown, disabled, restricted, has an
/// unusable token, is cooling when `allow_cooling` is false, the billing request
/// fails, or the snapshot cannot be persisted. A token rotated before a failed
/// billing retry is still persisted.
pub async fn refresh_account_snapshot(
    pool: &AccountPool,
    uid: &str,
    client: &HttpClient,
    auth: &AuthFlow,
    allow_cooling: bool,
) -> Result<Credits> {
    let mut account = pool
        .store()?
        .get(uid)
        .cloned()
        .ok_or_else(|| Error::NoAccount(format!("account {uid} is not loaded")))?;
    if !refreshable(&account, allow_cooling) {
        return Err(Error::NoAccount(format!(
            "account {uid} cannot refresh credits right now"
        )));
    }
    let fetched = fetch(&mut account, client, auth, pool).await;
    match fetched {
        Ok(snapshot) => {
            pool.update(uid, |stored| {
                stored.credits = Some(snapshot.clone());
            })?;
            Ok(snapshot)
        }
        Err(err) => Err(err),
    }
}

/// Refreshes one account's credit snapshot from the upstream.
///
/// A `401` refreshes the token once and retries, because an expired access token
/// is the common reason a billing call fails and it is not a reason to give up
/// on the balance. A summary-only answer is returned as-is unless a detailed
/// snapshot already exists; replacing that with a total lacking expiry data is
/// refused so the existing snapshot stays in place.
///
/// # Errors
///
/// Returns an error when the upstream cannot be reached or refuses the call.
pub async fn fetch(
    account: &mut Account,
    client: &HttpClient,
    auth: &AuthFlow,
    pool: &AccountPool,
) -> Result<Credits> {
    let fetched = match fetch_once(account, client).await {
        Err(err) if is_auth_failure(&err) => {
            let refresh_started = crate::throttle::now_secs_f64();
            let refreshed = auth
                .refresh_for(pool, &account.uid, &account.access_token)
                .await?;
            account.copy_refreshed_state(&refreshed, refresh_started);
            fetch_once(account, client).await
        }
        other => other,
    };
    if keeps_detailed_snapshot(account.credits.as_ref(), fetched.as_ref().ok()) {
        return Err(Error::Upstream {
            status: 502,
            detail: "credit package details were unavailable; kept the previous detailed snapshot"
                .to_owned(),
        });
    }
    fetched
}

/// Whether a summary-only refresh would replace a previously detailed snapshot.
fn keeps_detailed_snapshot(previous: Option<&Credits>, next: Option<&Credits>) -> bool {
    next.is_some_and(|credits| credits.partial) && previous.is_some_and(|credits| !credits.partial)
}

/// One pass at the upstream, without the token retry.
async fn fetch_once(account: &Account, client: &HttpClient) -> Result<Credits> {
    if account.enterprise_id.is_empty() {
        personal(account, client).await
    } else {
        // An enterprise account has no personal packages: asking for them
        // answers `0/0`, which reads as an empty balance rather than the wrong
        // endpoint. The enterprise call is the honest one.
        match enterprise(account, client).await {
            Ok(credits) => Ok(credits),
            Err(err) if is_auth_failure(&err) => Err(err),
            Err(err) => match personal(account, client).await {
                // The personal endpoint answers 0/0 for an enterprise account.
                // Only accept it as a fallback when it actually returned a
                // package; an empty personal answer must not replace the
                // enterprise error with a made-up zero balance.
                Ok(credits) if !credits.packages.is_empty() => Ok(credits),
                Ok(_) => Err(err),
                Err(personal_err) => Err(personal_err),
            },
        }
    }
}

/// The personal credit path: summary, then the two package lists.
async fn personal(account: &Account, client: &HttpClient) -> Result<Credits> {
    let base = account.realm_enum().billing_upstream();
    let mut headers = account.headers(crate::account::HeaderPurpose::Billing);
    headers.push(("X-Client-Platform".to_owned(), "web".to_owned()));

    let data = credit_summary(base, &headers, client).await?;
    let is_paid_user = data
        .get("IsPaidUser")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let summary_packages = credit_summary_packages(&data)?;
    let codes = package_codes(summary_packages);

    let mut packages: Vec<CreditPackage> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut incomplete = false;
    if !codes.is_empty() {
        for (path, statuses) in [
            (RESOURCE_FREE_PATH, vec![0]),
            (RESOURCE_PAID_PATH, vec![0, 3]),
        ] {
            let body = serde_json::json!({
                "PackageCodes": codes,
                "PageNumber": 1,
                "PageSize": PACKAGE_PAGE_SIZE,
                "Status": statuses,
            });
            let answer = client
                .post_json(
                    &format!("{base}{path}"),
                    &headers,
                    Some(&serde_json::to_vec(&body).unwrap_or_default()),
                )
                .await;
            if !collect_packages(answer, &mut packages, &mut seen) {
                // One list failing is not a reason to lose the other: the
                // summary already named the packages, so the remaining answer is
                // still usable — but the snapshot is incomplete and must be
                // marked partial instead of being stored as a complete balance.
                tracing::debug!("credit package list {path} could not be read");
                incomplete = true;
            }
        }
    }
    Ok(assemble_snapshot(
        packages,
        summary_packages,
        is_paid_user,
        incomplete,
    ))
}

/// Reads one package-list answer into `packages`, reporting whether it was usable.
///
/// A transport failure, a non-zero business envelope or an answer without a
/// `data.Accounts` array is a failed list: the caller keeps the other list's
/// packages but marks the snapshot partial so auto-mode ranking does not trust
/// an incomplete balance as complete.
fn collect_packages(
    answer: Result<Value>,
    packages: &mut Vec<CreditPackage>,
    seen: &mut Vec<String>,
) -> bool {
    let Ok(answer) = answer else {
        return false;
    };
    if check_envelope(&answer).is_err() {
        return false;
    }
    let Some(accounts) = answer
        .get("data")
        .and_then(|data| data.get("Accounts"))
        .and_then(Value::as_array)
    else {
        return false;
    };
    for raw in accounts {
        let package = parse_package(raw);
        let key = if package.resource_id.is_empty() {
            package.package_code.clone()
        } else {
            package.resource_id.clone()
        };
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        packages.push(package);
    }
    true
}

/// Builds a snapshot from the collected packages and the summary fallback.
///
/// `partial` is true when a package list failed or the snapshot is assembled
/// from summary totals alone; that flag keeps ranking, retry cadence and detail
/// preservation honest about an incomplete answer.
fn assemble_snapshot(
    mut packages: Vec<CreditPackage>,
    summary_packages: &[Value],
    is_paid_user: bool,
    partial: bool,
) -> Credits {
    let mut partial = partial;
    // A summary that carries totals but no package list still tells an operator
    // how much is left, so it is folded in rather than dropped.
    if packages.is_empty() {
        for entry in summary_packages {
            let size = number(entry.get("CycleTotalCapacity"));
            let remain = number(entry.get("CycleRemainCapacity"));
            let used = number(entry.get("CycleUsedCapacity"));
            packages.push(CreditPackage {
                name: entry
                    .get("PackageName")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("Package")
                    .to_owned(),
                package_code: entry
                    .get("PackageCode")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                remain,
                used,
                size,
                unit: "credits".to_owned(),
                in_usage: remain > 0.0,
                ..CreditPackage::default()
            });
        }
        partial = partial || !summary_packages.is_empty();
    }
    sort_packages(&mut packages);
    let mut credits = Credits::from_packages(packages, is_paid_user);
    credits.partial = partial;
    credits
}

/// The package list a summary must carry.
fn credit_summary_packages(data: &Value) -> Result<&[Value]> {
    data.get("Packages")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| Error::Upstream {
            status: 200,
            detail: "credit summary had no Packages array".to_owned(),
        })
}

/// The package codes named by a summary.
fn package_codes(packages: &[Value]) -> Vec<String> {
    packages
        .iter()
        .filter_map(|pkg| {
            pkg.get("PackageCode")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

/// Reads and validates the credit summary's `data` object.
async fn credit_summary(
    base: &str,
    headers: &[(String, String)],
    client: &HttpClient,
) -> Result<Value> {
    let summary = client
        .post_json(
            &format!("{base}{RESOURCE_SUMMARY_PATH}"),
            headers,
            Some(b"{}"),
        )
        .await?;
    check_envelope(&summary)?;
    summary
        .get("data")
        .filter(|data| data.is_object())
        .cloned()
        .ok_or_else(|| Error::Upstream {
            status: 200,
            detail: "credit summary had no data object".to_owned(),
        })
}

/// The enterprise credit path: one usage call, synthesised into one package.
///
/// The upstream answers with four fields and no package list. The cycle end is
/// deliberately *not* treated as an expiry: an enterprise allowance refills at
/// the cycle boundary rather than lapsing, so counting it down would leave every
/// enterprise account permanently inside the "expiring soon" window.
async fn enterprise(account: &Account, client: &HttpClient) -> Result<Credits> {
    let base = account.realm_enum().billing_upstream();
    // The versioned prefix is for a static platform key, not for an identity:
    // the bare path answers a 401 HTML page from the gateway in front of the
    // billing service on those, while the OAuth path is the one already running
    // in production. Keying it on the product instead would send every CLI
    // identity — OAuth ones included — down a route nobody has exercised.
    let path = if is_api_key(&account.access_token) {
        ENTERPRISE_USAGE_V2_PATH
    } else {
        ENTERPRISE_USAGE_PATH
    };
    let mut headers = account.headers(crate::account::HeaderPurpose::Billing);
    headers.push(("X-Client-Platform".to_owned(), "web".to_owned()));
    let answer = client
        .post_json(&format!("{base}{path}"), &headers, Some(b"{}"))
        .await?;
    check_envelope(&answer)?;
    if !answer.get("data").is_some_and(Value::is_object) {
        return Err(Error::Upstream {
            status: 200,
            detail: "enterprise credit answer had no data object".to_owned(),
        });
    }
    let data = answer.get("data").cloned().unwrap_or_default();
    let used = round2(number(data.get("credit")));
    let size = round2(number(data.get("limitNum")));
    let remain = if size > 0.0 {
        round2((size - used).max(0.0))
    } else {
        0.0
    };
    let cycle_start = text(data.get("cycleStartTime"));
    let cycle_end = text(data.get("cycleEndTime"));
    let package = CreditPackage {
        name: if size > 0.0 {
            "企业额度".to_owned()
        } else {
            "企业周期额度".to_owned()
        },
        package_code: "enterprise".to_owned(),
        grant_reason: "企业空间发放".to_owned(),
        create_time: cycle_start.clone(),
        remain,
        used,
        size,
        unit: "credits".to_owned(),
        in_usage: used > 0.0,
        auto_renew: true,
        cycle_start_time: cycle_start,
        cycle_end_time: cycle_end,
        ..CreditPackage::default()
    };
    let mut credits = Credits::from_packages(vec![package], false);
    credits.enterprise = true;
    Ok(credits)
}

/// Rejects a 2xx credit answer whose business envelope says it failed.
///
/// A billing endpoint can return HTTP 200 with `code` 403 or `ok: false`. The
/// payload then has no usable data, and reading it as zero would replace a good
/// snapshot with an invented empty balance.
fn check_envelope(payload: &Value) -> Result<()> {
    let code = payload.get("code").and_then(Value::as_i64).or_else(|| {
        payload
            .get("data")
            .and_then(|data| data.get("code"))
            .and_then(Value::as_i64)
    });
    let refused = matches!(payload.get("ok").and_then(Value::as_bool), Some(false))
        || matches!(payload.get("success").and_then(Value::as_bool), Some(false))
        || code.is_some_and(|code| code != 0 && code != 200);
    if !refused {
        return Ok(());
    }
    let detail = payload.to_string();
    Err(Error::Upstream {
        status: 200,
        detail: detail.chars().take(600).collect(),
    })
}

/// Parses one upstream package entry.
///
/// The upstream spells the same number four different ways across package
/// kinds, so each is tried in order of precision. When only two of the three
/// numbers arrive, the third is derived: a package with a face value and a
/// remainder has spent the difference.
#[must_use]
pub fn parse_package(raw: &serde_json::Value) -> CreditPackage {
    let pick = |keys: [&str; 4]| {
        keys.iter()
            .filter_map(|key| raw.get(key))
            .find(|value| !value.is_null() && value.as_str() != Some(""))
            .map_or(0.0, |value| number(Some(value)))
    };
    let size = round2(pick([
        "CycleCapacitySizePrecise",
        "CycleCapacitySize",
        "CapacitySizePrecise",
        "CapacitySize",
    ]));
    let mut remain = round2(pick([
        "CycleCapacityRemainPrecise",
        "CycleCapacityRemain",
        "CapacityRemainPrecise",
        "CapacityRemain",
    ]));
    let mut used = round2(pick([
        "CycleCapacityUsedPrecise",
        "CycleCapacityUsed",
        "CapacityUsedPrecise",
        "CapacityUsed",
    ]));
    if size > 0.0 && used <= 0.0 && remain <= size {
        used = round2((size - remain).max(0.0));
    } else if size > 0.0 && remain <= 0.0 && used < size {
        remain = round2((size - used).max(0.0));
    }

    let grant_reason = raw
        .get("AccountAttributes")
        .and_then(serde_json::Value::as_array)
        .and_then(|attrs| {
            attrs.iter().find(|attr| {
                attr.get("Key").and_then(serde_json::Value::as_str) == Some("grantReason")
            })
        })
        .and_then(|attr| attr.get("Value"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();

    let expire_time = expiry_text(raw);
    let (days_left, is_expired) = expiry_numbers(&expire_time);
    let in_usage = raw
        .get("InUsage")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
        || (!is_expired && remain > 0.0 && used > 0.0);

    CreditPackage {
        name: text(raw.get("PackageName")),
        package_code: text(raw.get("PackageCode")),
        product_name: text(raw.get("ProductName")),
        sub_product_name: text(raw.get("SubProductName")),
        grant_reason,
        resource_id: text(raw.get("ResourceId")),
        deal_name: text(raw.get("DealName")),
        create_time: create_time_text(raw.get("CreateTime")),
        remain,
        used,
        size,
        unit: {
            let unit = text(raw.get("CapacityUnit"));
            if unit.is_empty() {
                "credits".to_owned()
            } else {
                unit
            }
        },
        in_usage,
        auto_renew: raw
            .get("AutoRenewFlag")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or_else(|| {
                raw.get("SupportAutoRenew")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false)
            }),
        cycle_start_time: text(raw.get("CycleStartTime")),
        cycle_end_time: text(raw.get("CycleEndTime")),
        expire_time,
        days_left,
        is_expired,
        status: raw
            .get("Status")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0),
    }
}

/// The expiry of one package, as the upstream words it.
///
/// `DeductionEndTime` is when the credits stop being redeemable;
/// `CycleEndTime` is only the billing period's edge. For a free package the two
/// can be eight years apart, so the cycle end is a last resort.
fn expiry_text(raw: &serde_json::Value) -> String {
    if let Some(stamp) = epoch_text(raw.get("DeductionEndTime")) {
        return stamp;
    }
    let fallback = text(raw.get("CycleEndTime"));
    if !fallback.is_empty() {
        return fallback;
    }
    text(raw.get("ExpiredTime"))
}

/// Reads an epoch value the upstream sent as seconds or milliseconds.
///
/// The JSON is read as an integer rather than a float, and the millisecond case
/// is divided in integer space: a float that has to become an integer later is
/// how a timestamp ends up off by one.
fn epoch_seconds(value: Option<&serde_json::Value>) -> Option<i64> {
    let raw = value?;
    let stamp = match raw {
        serde_json::Value::Number(number) => number.as_i64()?,
        serde_json::Value::String(text) => text.trim().parse::<i64>().ok()?,
        _ => return None,
    };
    if stamp <= 0 {
        return None;
    }
    // Above 1e11 the value is milliseconds, not seconds.
    Some(if stamp > 100_000_000_000 {
        stamp / 1000
    } else {
        stamp
    })
}

/// Turns an epoch value into the upstream's timestamp spelling.
fn epoch_text(value: Option<&serde_json::Value>) -> Option<String> {
    let seconds = epoch_seconds(value)?;
    crate::clock::stamp_from_epoch(seconds)
}

/// Turns a millisecond epoch into the upstream's timestamp spelling.
fn create_time_text(value: Option<&serde_json::Value>) -> String {
    epoch_text(value).unwrap_or_else(|| text(value))
}

/// The days left, and whether the credits have already lapsed.
///
/// A horizon beyond the sentinel comes back as "no countdown": a deadline
/// decades out is not something an operator can plan around, and counting down
/// to it would be theatre.
fn expiry_numbers(expire_time: &str) -> (Option<f64>, bool) {
    let Some(deadline) = parse_stamp(expire_time) else {
        return (None, false);
    };
    let now = crate::clock::beijing_now();
    let seconds = deadline.signed_duration_since(now).as_seconds_f64();
    if seconds > EXPIRY_SENTINEL_DAYS * SECONDS_PER_DAY {
        return (None, false);
    }
    (Some(round2(seconds / SECONDS_PER_DAY)), seconds < 0.0)
}

/// Parses one of the upstream's timestamp spellings into Beijing time.
fn parse_stamp(text: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    crate::clock::parse_stamp(text)
}

/// Orders the packages the way an operator reads them.
///
/// In use first, then the ones that lapse soonest, then whatever has already
/// lapsed. A package with no countable expiry sorts after every one that has a
/// date, so the list never opens with a permanent grant.
fn sort_packages(packages: &mut [CreditPackage]) {
    packages.sort_by(|a, b| {
        let in_use = u8::from(b.in_usage).cmp(&u8::from(a.in_usage));
        let expired = u8::from(a.is_expired).cmp(&u8::from(b.is_expired));
        let horizon = |p: &CreditPackage| match p.days_left {
            Some(days) if days < 0.0 => 999_999.0 + days.abs(),
            Some(days) => days,
            None => 1_000_000.0,
        };
        in_use
            .then(expired)
            .then_with(|| horizon(a).total_cmp(&horizon(b)))
            .then_with(|| b.remain.total_cmp(&a.remain))
    });
}

/// The package that lapses soonest among those still holding credits.
fn earliest_expiring(packages: &[CreditPackage]) -> Option<EarliestExpiring> {
    packages
        .iter()
        .filter(|p| p.is_spendable() && p.days_left.is_some())
        .min_by(|a, b| {
            a.days_left
                .unwrap_or(f64::MAX)
                .total_cmp(&b.days_left.unwrap_or(f64::MAX))
        })
        .map(|p| EarliestExpiring {
            name: p.name.clone(),
            package_code: p.package_code.clone(),
            remain: p.remain,
            cycle_end_time: p.cycle_end_time.clone(),
            expire_time: p.expire_time.clone(),
            days_left: p.days_left.unwrap_or_default(),
        })
}

/// The aggregate view every listing route answers with.
///
/// Reads the snapshots already on the accounts and sends nothing upstream: a
/// balance widget may poll this often, and each refresh would spend a billing
/// request per account. An account whose snapshot is missing stays unknown
/// instead of being reported as a zero balance.
#[must_use]
pub fn summary(accounts: &[Account]) -> Value {
    let mut total = 0.0;
    let mut known = 0;
    let mut updated: Vec<i64> = Vec::new();
    let mut rows: Vec<Value> = Vec::new();
    for account in accounts {
        let Some(credits) = account.credits.as_ref() else {
            continue;
        };
        if credits.remain.is_finite() && credits.remain >= 0.0 {
            total += credits.remain;
            known += 1;
        }
        if credits.updated_at > 0 {
            updated.push(credits.updated_at);
        }
        rows.push(serde_json::json!({
            "uid": account.uid,
            "nickname": account.nickname,
            "realm": account.realm,
            "enabled": account.enabled,
            "remain": credits.remain,
            "used": credits.used,
            "size": credits.size,
            "isPaidUser": credits.is_paid_user,
            "enterprise": credits.enterprise,
            "packages": credits.packages.len(),
            "earliestExpiring": credits.earliest_expiring,
            "updatedAt": credits.updated_at,
            "updatedIso": credits.updated_iso,
        }));
    }
    let newest = updated.iter().copied().max().unwrap_or_default();
    serde_json::json!({
        "balance": if known > 0 { Some(round2(total)) } else { None },
        "unit": "credit",
        "accounts": accounts.len(),
        "accountsWithCreditData": known,
        "updatedAt": if updated.is_empty() { None } else { Some(newest) },
        "updatedIso": if updated.is_empty() {
            None
        } else {
            Some(iso_stamp(newest))
        },
        "data": rows,
    })
}

/// Whether an error means the token is no longer accepted.
fn is_auth_failure(err: &Error) -> bool {
    matches!(err, Error::Upstream { status, .. } if *status == 401)
}

/// A JSON number, mapping anything else to zero.
fn number(value: Option<&serde_json::Value>) -> f64 {
    let parsed = match value {
        Some(serde_json::Value::Number(number)) => number.as_f64(),
        Some(serde_json::Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
    };
    parsed.filter(|number| number.is_finite()).unwrap_or(0.0)
}

/// A JSON string, mapping anything else to empty.
fn text(value: Option<&serde_json::Value>) -> String {
    value
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// Rounds to two decimals, the precision the upstream reports.
fn round2(value: f64) -> f64 {
    if value.is_finite() {
        (value * 100.0).round() / 100.0
    } else {
        0.0
    }
}

/// Unix seconds now.
fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |span| i64::try_from(span.as_secs()).unwrap_or(i64::MAX))
}

/// A Beijing timestamp for a Unix instant.
fn iso_stamp(seconds: i64) -> String {
    crate::clock::stamp_from_epoch(seconds).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(raw: &serde_json::Value) -> CreditPackage {
        parse_package(raw)
    }

    fn sweep_account() -> Account {
        Account::from_json(&serde_json::json!({
            "uid": "u1",
            "realm": "cn",
            "accessToken": "tok",
            "refreshToken": "ref",
            "expiresAt": 4_102_444_800_i64,
        }))
    }

    #[test]
    fn only_ready_or_renewable_accounts_are_swept() {
        let now = crate::throttle::now_secs_f64();
        assert!(refreshable(&sweep_account(), false));
        let mut disabled = sweep_account();
        disabled.enabled = false;
        assert!(!refreshable(&disabled, false));
        let mut expired = sweep_account();
        expired.expires_at = 1;
        assert!(
            refreshable(&expired, false),
            "an expired token with a refresh token is renewed by the billing call"
        );
        let mut expired_without_refresh = expired.clone();
        expired_without_refresh.refresh_token.clear();
        assert!(!refreshable(&expired_without_refresh, false));
        let mut dead = sweep_account();
        dead.token_expired = true;
        assert!(!refreshable(&dead, false));
        let mut restricted = sweep_account();
        restricted.restricted_until = now + 3600.0;
        assert!(!refreshable(&restricted, false));
        let mut cooling = sweep_account();
        cooling.cooldown_until = now + 60.0;
        assert!(!refreshable(&cooling, false));
        assert!(refreshable(&cooling, true));
    }

    #[test]
    fn the_numbers_are_read_in_order_of_precision() {
        let parsed = package(&serde_json::json!({
            "PackageName": "免费包",
            "PackageCode": "free",
            "CycleCapacitySizePrecise": 1000.0,
            "CycleCapacityRemainPrecise": 250.5,
            "CycleCapacityUsedPrecise": 749.5,
            "CapacityUnit": "credits",
            "InUsage": true,
        }));
        assert_eq!(parsed.name, "免费包");
        assert_eq!(parsed.size, 1000.0);
        assert_eq!(parsed.remain, 250.5);
        assert_eq!(parsed.used, 749.5);
        assert_eq!(parsed.unit, "credits");
        assert!(parsed.in_usage);
        assert_eq!(parsed.state(), "active");
    }

    #[test]
    fn a_missing_number_is_derived_from_the_other_two() {
        let parsed = package(&serde_json::json!({
            "CycleCapacitySizePrecise": 100.0,
            "CycleCapacityRemainPrecise": 30.0,
        }));
        assert_eq!(
            parsed.used, 70.0,
            "used is the face value minus the remainder"
        );
        let other = package(&serde_json::json!({
            "CycleCapacitySizePrecise": 100.0,
            "CycleCapacityUsedPrecise": 70.0,
        }));
        assert_eq!(other.remain, 30.0);
    }

    #[test]
    fn the_deduction_deadline_wins_over_the_cycle_end() {
        // The free package's cycle end is eight years out; the deduction
        // deadline is next month.
        let soon = crate::clock::stamp_from_epoch(now_secs() + 20 * 86_400).unwrap_or_default();
        let far = crate::clock::stamp_from_epoch(now_secs() + 8 * 365 * 86_400).unwrap_or_default();
        let parsed = package(&serde_json::json!({
            "PackageName": "免费包",
            "CycleEndTime": far,
            "DeductionEndTime": (now_secs() + 20 * 86_400) * 1000,
        }));
        assert_eq!(parsed.expire_time, soon);
        assert!(!parsed.is_expired);
        assert!(
            parsed
                .days_left
                .is_some_and(|days| days > 18.0 && days < 22.0)
        );
    }

    #[test]
    fn a_lapsed_package_is_marked_expired() {
        let past = (now_secs() - 5 * 86_400) * 1000;
        let parsed = package(&serde_json::json!({
            "DeductionEndTime": past,
            "CycleCapacityRemainPrecise": 10.0,
        }));
        assert!(parsed.is_expired);
        assert!(parsed.days_left.is_some_and(|days| days < 0.0));
        assert_eq!(parsed.state(), "expired");
    }

    #[test]
    fn a_far_horizon_is_no_expiry_rather_than_a_countdown() {
        let far = (now_secs() + 10 * 365 * 86_400) * 1000;
        let parsed = package(&serde_json::json!({"DeductionEndTime": far}));
        assert!(parsed.has_no_expiry());
        assert!(parsed.days_left.is_none());
        assert!(!parsed.is_expired);
    }

    #[test]
    fn the_grant_reason_comes_from_the_attributes() {
        let parsed = package(&serde_json::json!({
            "AccountAttributes": [
                {"Key": "somethingElse", "Value": "ignored"},
                {"Key": "grantReason", "Value": "官方活动发放"},
            ],
        }));
        assert_eq!(parsed.grant_reason, "官方活动发放");
    }

    #[test]
    fn the_packages_are_ordered_for_reading() {
        let mut packages = vec![
            CreditPackage {
                name: "expired".to_owned(),
                is_expired: true,
                days_left: Some(-3.0),
                ..CreditPackage::default()
            },
            CreditPackage {
                name: "permanent".to_owned(),
                remain: 5.0,
                ..CreditPackage::default()
            },
            CreditPackage {
                name: "lapsing".to_owned(),
                days_left: Some(4.0),
                remain: 5.0,
                ..CreditPackage::default()
            },
            CreditPackage {
                name: "in-use".to_owned(),
                in_usage: true,
                days_left: Some(30.0),
                remain: 5.0,
                ..CreditPackage::default()
            },
        ];
        sort_packages(&mut packages);
        let order: Vec<&str> = packages.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(order, vec!["in-use", "lapsing", "permanent", "expired"]);
    }

    #[test]
    fn the_totals_come_from_the_packages() {
        let credits = Credits::from_packages(
            vec![
                CreditPackage {
                    remain: 30.0,
                    used: 70.0,
                    size: 100.0,
                    ..CreditPackage::default()
                },
                CreditPackage {
                    remain: 50.0,
                    used: 50.0,
                    size: 100.0,
                    ..CreditPackage::default()
                },
            ],
            true,
        );
        assert_eq!(credits.remain, 80.0);
        assert_eq!(credits.used, 120.0);
        assert_eq!(credits.size, 200.0);
        assert_eq!(credits.used_percent, 60.0);
        assert_eq!(credits.remain_percent, 40.0);
        assert!(credits.is_paid_user);
        assert_eq!(
            credits.updated_iso.len(),
            19,
            "a snapshot carries its own timestamp"
        );
    }

    #[test]
    fn an_empty_snapshot_reports_a_full_remainder() {
        let credits = Credits::from_packages(Vec::new(), false);
        assert_eq!(credits.remain, 0.0);
        assert_eq!(credits.remain_percent, 100.0);
        assert!(credits.earliest_expiring.is_none());
    }

    #[test]
    fn the_earliest_expiring_package_is_the_soonest_spendable_one() {
        let credits = Credits::from_packages(
            vec![
                CreditPackage {
                    name: "later".to_owned(),
                    remain: 10.0,
                    days_left: Some(40.0),
                    ..CreditPackage::default()
                },
                CreditPackage {
                    name: "sooner".to_owned(),
                    remain: 5.0,
                    days_left: Some(3.0),
                    ..CreditPackage::default()
                },
                CreditPackage {
                    name: "empty".to_owned(),
                    remain: 0.0,
                    days_left: Some(1.0),
                    ..CreditPackage::default()
                },
            ],
            false,
        );
        let earliest = credits.earliest_expiring.unwrap_or_default();
        assert_eq!(earliest.name, "sooner");
        assert_eq!(earliest.days_left, 3.0);
    }

    #[test]
    fn the_summary_leaves_an_unknown_account_unknown() {
        let mut known = Account::from_json(&serde_json::json!({
            "uid": "known", "realm": "cn", "accessToken": "t",
        }));
        known.credits = Some(Credits::from_packages(
            vec![CreditPackage {
                remain: 12.0,
                ..CreditPackage::default()
            }],
            false,
        ));
        let unknown = Account::from_json(&serde_json::json!({
            "uid": "unknown", "realm": "cn", "accessToken": "t",
        }));
        let view = summary(&[known, unknown]);
        assert_eq!(view["balance"], 12.0);
        assert_eq!(view["accounts"], 2);
        assert_eq!(view["accountsWithCreditData"], 1);
        assert!(view["updatedAt"].as_f64().is_some());
    }

    #[test]
    fn a_snapshot_with_no_data_reports_no_balance() {
        let view = summary(&[]);
        assert!(view["balance"].is_null());
        assert_eq!(view["accountsWithCreditData"], 0);
        assert!(view["updatedAt"].is_null());
    }

    #[test]
    fn a_timestamp_round_trips() {
        let seconds = 1_794_000_000;
        let stamp = iso_stamp(seconds);
        assert_eq!(stamp.len(), 19);
        assert!(stamp.starts_with("20"), "{stamp}");
        let parsed = parse_stamp(&stamp).map(|at| at.timestamp());
        assert_eq!(parsed, Some(seconds));
        assert!(parse_stamp("not a timestamp").is_none());
        assert!(parse_stamp("").is_none());
        assert!(
            parse_stamp("2026-11-09").is_none(),
            "a date without a time is not a stamp"
        );
    }

    #[test]
    fn an_epoch_is_read_from_either_precision() {
        let seconds = 1_794_000_000i64;
        let as_seconds = epoch_seconds(Some(&serde_json::json!(seconds)));
        let as_millis = epoch_seconds(Some(&serde_json::json!(seconds * 1000)));
        let as_text = epoch_seconds(Some(&serde_json::json!(seconds.to_string())));
        assert_eq!(as_seconds, Some(seconds));
        assert_eq!(as_millis, Some(seconds));
        assert_eq!(as_text, Some(seconds));
        assert!(epoch_seconds(Some(&serde_json::json!(0))).is_none());
        assert!(epoch_seconds(Some(&serde_json::json!("nope"))).is_none());
        assert!(epoch_seconds(None).is_none());
        assert_eq!(
            epoch_text(Some(&serde_json::json!(seconds))).map(|t| t.len()),
            Some(19)
        );
    }

    fn beijing_stamp(epoch: i64) -> String {
        crate::clock::stamp_from_epoch(epoch).unwrap_or_default()
    }

    #[test]
    fn live_expiry_recomputes_from_the_package_stamp() {
        let now = now_secs();
        let expired = CreditPackage {
            name: "expired".to_owned(),
            remain: 5.0,
            expire_time: beijing_stamp(now - 3600),
            ..CreditPackage::default()
        };
        let sooner = CreditPackage {
            name: "sooner".to_owned(),
            remain: 5.0,
            expire_time: beijing_stamp(now + 3600),
            ..CreditPackage::default()
        };
        let later = CreditPackage {
            name: "later".to_owned(),
            remain: 5.0,
            expire_time: beijing_stamp(now + 7200),
            ..CreditPackage::default()
        };
        let credits = Credits::from_packages(vec![expired, later, sooner], false);
        assert_eq!(credits.earliest_expiry_at(now), Some(now + 3600));
        assert!(credits.has_spendable_at(now));

        let only_expired = Credits::from_packages(
            vec![CreditPackage {
                name: "only".to_owned(),
                remain: 5.0,
                expire_time: beijing_stamp(now - 1),
                ..CreditPackage::default()
            }],
            false,
        );
        assert!(!only_expired.has_spendable_at(now));
        assert_eq!(only_expired.earliest_expiry_at(now), None);

        let permanent = Credits::from_packages(
            vec![CreditPackage {
                remain: 5.0,
                ..CreditPackage::default()
            }],
            false,
        );
        assert!(permanent.has_spendable_at(now));
        assert_eq!(permanent.earliest_expiry_at(now), None);
    }

    #[test]
    fn a_package_marked_expired_without_a_deadline_is_not_spendable() {
        let now = now_secs();
        let expired = CreditPackage {
            name: "flagged".to_owned(),
            remain: 5.0,
            is_expired: true,
            ..CreditPackage::default()
        };
        assert!(
            !expired.is_spendable_at(now),
            "an isExpired flag must win when no deadline parses"
        );
        let credits = Credits::from_packages(vec![expired], false);
        assert!(!credits.has_spendable_at(now));
        assert_eq!(credits.earliest_expiry_at(now), None);
        assert!(
            credits.earliest_expiring.is_none(),
            "ranking and earliestExpiring must agree"
        );

        // A non-expiring package with no deadline stays spendable.
        let permanent = CreditPackage {
            remain: 5.0,
            ..CreditPackage::default()
        };
        assert!(permanent.is_spendable_at(now));
    }

    #[test]
    fn a_failed_package_list_marks_the_snapshot_partial() {
        let mut packages = Vec::new();
        let mut seen = Vec::new();
        let failed = Err(crate::error::Error::Upstream {
            status: 500,
            detail: "billing unavailable".to_owned(),
        });
        assert!(!collect_packages(failed, &mut packages, &mut seen));
        assert_eq!(packages.len(), 0);
        // The other list still contributes, but the assembled snapshot is
        // partial and cannot replace a detailed one or rank as complete.
        let ok = Ok(serde_json::json!({
            "code": 0,
            "data": {"Accounts": [{
                "PackageName": "免费包",
                "PackageCode": "free",
                "CycleCapacitySizePrecise": 100.0,
                "CycleCapacityRemainPrecise": 30.0,
            }]}
        }));
        assert!(collect_packages(ok, &mut packages, &mut seen));
        let credits = assemble_snapshot(packages, &[], false, true);
        assert!(credits.partial);
        assert_eq!(credits.packages.len(), 1);
        assert_eq!(credits.remain, 30.0);
    }

    #[test]
    fn a_refused_or_malformed_list_is_not_usable() {
        let mut packages = Vec::new();
        let mut seen = Vec::new();
        let refused = Ok(serde_json::json!({"code": 403, "msg": "denied"}));
        assert!(!collect_packages(refused, &mut packages, &mut seen));
        let malformed = Ok(serde_json::json!({"code": 0, "data": {}}));
        assert!(!collect_packages(malformed, &mut packages, &mut seen));
        assert_eq!(packages.len(), 0);
        // Complete lists leave the assembled snapshot unmarked.
        let ok = Ok(serde_json::json!({
            "code": 0,
            "data": {"Accounts": [{
                "PackageName": "免费包",
                "PackageCode": "free",
                "CycleCapacityRemainPrecise": 10.0,
            }]}
        }));
        assert!(collect_packages(ok, &mut packages, &mut seen));
        let credits = assemble_snapshot(packages, &[], false, false);
        assert!(!credits.partial);
        assert_eq!(credits.packages.len(), 1);
    }

    #[test]
    fn a_summary_only_snapshot_stays_partial() {
        let summary = vec![serde_json::json!({
            "PackageName": "免费包",
            "PackageCode": "free",
            "CycleTotalCapacity": 100.0,
            "CycleRemainCapacity": 25.0,
            "CycleUsedCapacity": 75.0,
        })];
        let credits = assemble_snapshot(Vec::new(), &summary, false, true);
        assert!(credits.partial);
        assert_eq!(credits.packages.len(), 1);
        assert_eq!(credits.packages[0].remain, 25.0);
    }

    #[test]
    fn a_snapshot_is_due_when_missing_legacy_or_old() {
        let now = now_secs();
        let mut account = Account::from_json(&serde_json::json!({
            "uid": "u1", "realm": "cn", "accessToken": "t",
        }));
        assert!(snapshot_due(&account, now, Duration::from_hours(12)));
        account.credits = Some(Credits::from_packages(
            vec![CreditPackage {
                remain: 5.0,
                expire_time: beijing_stamp(now + 10 * 86_400),
                ..CreditPackage::default()
            }],
            false,
        ));
        assert!(!snapshot_due(&account, now, Duration::from_hours(12)));
        assert!(snapshot_due(
            &account,
            now + 12 * 3600,
            Duration::from_hours(12)
        ));
        if let Some(credits) = account.credits.as_mut() {
            credits.updated_at = 0;
        }
        assert!(snapshot_due(&account, now, Duration::from_hours(12)));
    }

    #[test]
    fn a_partial_snapshot_is_always_due_for_a_better_read() {
        let now = now_secs();
        let mut account = Account::from_json(&serde_json::json!({
            "uid": "u1", "realm": "cn", "accessToken": "t",
        }));
        let mut credits = Credits::from_packages(Vec::new(), false);
        credits.partial = true;
        account.credits = Some(credits);
        assert!(snapshot_due(&account, now, Duration::from_hours(12)));
    }

    #[test]
    fn a_summary_only_snapshot_cannot_replace_a_detailed_one() {
        let detailed = Credits::from_packages(Vec::new(), false);
        let mut summary = Credits::from_packages(Vec::new(), false);
        summary.partial = true;
        assert!(keeps_detailed_snapshot(Some(&detailed), Some(&summary)));
        assert!(!keeps_detailed_snapshot(None, Some(&summary)));
        assert!(!keeps_detailed_snapshot(Some(&detailed), Some(&detailed)));
    }

    #[test]
    fn a_refused_envelope_is_an_error_not_a_zero_balance() {
        assert!(check_envelope(&serde_json::json!({"code": 0})).is_ok());
        assert!(check_envelope(&serde_json::json!({"code": 200})).is_ok());
        assert!(check_envelope(&serde_json::json!({"code": 403})).is_err());
        assert!(check_envelope(&serde_json::json!({"ok": false})).is_err());
        assert!(check_envelope(&serde_json::json!({"success": false})).is_err());
        assert!(check_envelope(&serde_json::json!({"data": {"code": 403}})).is_err());
    }
}
