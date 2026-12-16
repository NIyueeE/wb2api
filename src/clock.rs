//! Beijing wall-clock helpers (UTC+8), independent of the host timezone.
//!
//! The upstream is China-only and its daily reset, timestamps and night-task
//! window are all described in Beijing time. The gateway must not inherit the
//! timezone of the host or container: a scratch image has no tzdata and would
//! silently fall back to UTC. Every welfare schedule decision and upstream
//! timestamp conversion therefore goes through a fixed `+08:00` offset.

use chrono::{
    DateTime, Duration, FixedOffset, NaiveDateTime, Offset as _, TimeZone as _, Timelike, Utc,
};

/// China Standard Time is fixed at UTC+8 (no daylight saving).
pub const BEIJING_OFFSET_SECS: i32 = 8 * 3600;

/// The fixed Beijing offset.
fn beijing_offset() -> FixedOffset {
    // 8 hours is always a legal fixed offset; the fallback is only to keep the
    // conversion infallible without an unwrap.
    FixedOffset::east_opt(BEIJING_OFFSET_SECS).unwrap_or_else(|| Utc::now().offset().fix())
}

/// Converts one UTC instant to Beijing wall-clock time.
#[must_use]
pub fn from_utc(at: DateTime<Utc>) -> DateTime<FixedOffset> {
    at.with_timezone(&beijing_offset())
}

/// The current instant in Beijing time.
#[must_use]
pub fn beijing_now() -> DateTime<FixedOffset> {
    from_utc(Utc::now())
}

/// Converts Unix seconds into Beijing wall-clock time.
#[must_use]
pub fn from_epoch(seconds: i64) -> Option<DateTime<FixedOffset>> {
    DateTime::from_timestamp(seconds, 0).map(from_utc)
}

/// Builds a Beijing civil timestamp, for tests and schedule boundaries.
#[must_use]
pub fn from_parts(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> Option<DateTime<FixedOffset>> {
    let naive =
        chrono::NaiveDate::from_ymd_opt(year, month, day)?.and_hms_opt(hour, minute, second)?;
    beijing_offset().from_local_datetime(&naive).single()
}

/// The Beijing calendar date (`YYYY-MM-DD`) of an instant.
#[must_use]
pub fn day_key(at: &DateTime<FixedOffset>) -> String {
    at.format("%Y-%m-%d").to_string()
}

/// Today's Beijing date (`YYYY-MM-DD`).
#[must_use]
pub fn beijing_today() -> String {
    day_key(&beijing_now())
}

/// Yesterday's Beijing date (`YYYY-MM-DD`).
#[must_use]
pub fn beijing_yesterday() -> String {
    day_key(&(beijing_now() - Duration::days(1)))
}

/// Formats a Unix instant as the upstream's `YYYY-MM-DD HH:MM:SS` Beijing stamp.
#[must_use]
pub fn stamp_from_epoch(seconds: i64) -> Option<String> {
    from_epoch(seconds).map(|at| at.format("%Y-%m-%d %H:%M:%S").to_string())
}

/// Parses one of the upstream's `YYYY-MM-DD HH:MM:SS` Beijing timestamps.
#[must_use]
pub fn parse_stamp(text: &str) -> Option<DateTime<FixedOffset>> {
    let cleaned = text.trim().replace('T', " ");
    if cleaned.chars().count() < 19 {
        return None;
    }
    let cleaned: String = cleaned.chars().take(19).collect();
    let naive = NaiveDateTime::parse_from_str(&cleaned, "%Y-%m-%d %H:%M:%S").ok()?;
    beijing_offset().from_local_datetime(&naive).single()
}

/// The Beijing hour (`0..=23`) of an instant.
#[must_use]
pub fn hour(at: &DateTime<FixedOffset>) -> u32 {
    at.hour()
}

/// Minutes since Beijing midnight (`0..=1439`).
#[must_use]
pub fn minute_of_day(at: &DateTime<FixedOffset>) -> u32 {
    at.hour() * 60 + at.minute()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_midnight_is_beijing_eight() {
        let utc = Utc
            .with_ymd_and_hms(2026, 12, 16, 16, 30, 0)
            .single()
            .unwrap_or_else(|| panic!("fixed UTC timestamp"));
        let beijing = from_utc(utc);
        assert_eq!(day_key(&beijing), "2026-12-17");
        assert_eq!(hour(&beijing), 0);
        assert_eq!(minute_of_day(&beijing), 30);
        assert_eq!(beijing.timestamp(), utc.timestamp());
    }

    #[test]
    fn upstream_stamps_are_parsed_as_beijing() {
        let parsed = parse_stamp("2026-12-17 00:05:00").unwrap_or_else(|| panic!("stamp"));
        let expected = from_parts(2026, 12, 17, 0, 5, 0).unwrap_or_else(|| panic!("boundary"));
        assert_eq!(parsed.timestamp(), expected.timestamp());
        assert_eq!(
            stamp_from_epoch(parsed.timestamp()).as_deref(),
            Some("2026-12-17 00:05:00")
        );
        assert!(parse_stamp("not a timestamp").is_none());
        assert!(parse_stamp("2026-12-17").is_none());
    }

    #[test]
    fn civil_helpers_build_beijing_boundaries() {
        let at = from_parts(2026, 12, 17, 23, 30, 0).unwrap_or_else(|| panic!("timestamp"));
        assert_eq!(day_key(&at), "2026-12-17");
        assert_eq!(hour(&at), 23);
        assert_eq!(minute_of_day(&at), 23 * 60 + 30);
    }
}
