//! Moments for people: a time from the wire (seconds since the Unix epoch)
//! as a UTC date and time, and how long ago it was. Pure: the caller reads
//! the clock.

use serde_json::Value;

use crate::render::NA;

/// 9999-12-31 23:59:59 UTC. A later moment is not shown as a date.
const LAST_SECOND: u64 = 253_402_300_799;

const SECONDS_PER_DAY: u64 = 86_400;

const fn is_leap(year: u64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// The year, month and day of the day `days` days after 1970-01-01.
fn date_of(mut days: u64) -> (u64, u64, u64) {
    let mut year = 1970;
    loop {
        let length = if is_leap(year) { 366 } else { 365 };
        if days < length {
            break;
        }
        days -= length;
        year += 1;
    }
    let february = if is_leap(year) { 29 } else { 28 };
    let mut month = 1;
    for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if days < length {
            break;
        }
        days -= length;
        month += 1;
    }
    (year, month, days + 1)
}

/// `unix_s` seconds after the Unix epoch as a UTC date and time, like
/// `2026-11-12 14:03:22 UTC`. A moment after the year 9999 is no date a
/// service would send, and is shown as the number it is.
pub fn utc(unix_s: u64) -> String {
    if unix_s > LAST_SECOND {
        return format!("{unix_s} s after 1970-01-01");
    }
    let (year, month, day) = date_of(unix_s / SECONDS_PER_DAY);
    let second = unix_s % SECONDS_PER_DAY;
    let (hour, minute, second) = (second / 3_600, second / 60 % 60, second % 60);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

/// How long before `now_unix_s` the moment `then_unix_s` was, in the two
/// largest units that apply: `45 s ago`, `12 min ago`, `3 h 5 min ago`,
/// `2 d 4 h ago`. `None` when it is not in the past: the clock was set back
/// since, and no age is better than a wrong one.
pub fn ago(now_unix_s: u64, then_unix_s: u64) -> Option<String> {
    let seconds = now_unix_s.checked_sub(then_unix_s)?;
    let (minutes, hours, days) = (seconds / 60, seconds / 3_600, seconds / SECONDS_PER_DAY);
    Some(match seconds {
        0..=59 => format!("{seconds} s ago"),
        60..=3_599 => format!("{minutes} min ago"),
        3_600..=86_399 => format!("{hours} h {} min ago", minutes % 60),
        _ => format!("{days} d {} h ago", hours % 24),
    })
}

/// A moment from the wire with how long ago it was:
/// `2026-11-12 14:03:22 UTC (12 min ago)`. `n/a` when the field holds none.
pub fn moment(at_unix_s: &Value, now_unix_s: u64) -> String {
    let Some(at) = at_unix_s.as_u64() else { return NA.to_owned() };
    match ago(now_unix_s, at) {
        Some(ago) => format!("{} ({ago})", utc(at)),
        None => utc(at),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_moment_is_a_utc_date_and_time() {
        assert_eq!(utc(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(utc(86_399), "1970-01-01 23:59:59 UTC");
        assert_eq!(utc(86_400), "1970-01-02 00:00:00 UTC");
        // The moments in the schema examples.
        assert_eq!(utc(1_762_790_000), "2025-11-10 15:53:20 UTC");
        assert_eq!(utc(1_762_790_401), "2025-11-10 16:00:01 UTC");
        // Leap years: divisible by four, but a century only by four hundred.
        assert_eq!(utc(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(utc(1_709_164_800), "2024-02-29 00:00:00 UTC");
        assert_eq!(utc(1_709_251_199), "2024-02-29 23:59:59 UTC");
        assert_eq!(utc(1_709_251_200), "2024-03-01 00:00:00 UTC");
        assert_eq!(utc(1_740_787_200), "2025-03-01 00:00:00 UTC");
        assert_eq!(utc(4_107_542_400), "2100-03-01 00:00:00 UTC");
        // The last and the first second of a year.
        assert_eq!(utc(1_767_225_599), "2025-12-31 23:59:59 UTC");
        assert_eq!(utc(1_767_225_600), "2026-01-01 00:00:00 UTC");
    }

    #[test]
    fn a_number_that_is_no_date_is_shown_as_the_number_and_costs_no_time() {
        assert_eq!(utc(LAST_SECOND), "9999-12-31 23:59:59 UTC");
        assert_eq!(utc(LAST_SECOND + 1), "253402300800 s after 1970-01-01");
        assert_eq!(utc(u64::MAX), format!("{} s after 1970-01-01", u64::MAX));
    }

    #[test]
    fn an_age_uses_the_two_largest_units_and_is_never_negative() {
        let age = |seconds: u64| ago(1_000_000 + seconds, 1_000_000).unwrap();
        assert_eq!(age(0), "0 s ago");
        assert_eq!(age(59), "59 s ago");
        assert_eq!(age(60), "1 min ago");
        assert_eq!(age(3_599), "59 min ago");
        assert_eq!(age(3_600), "1 h 0 min ago");
        assert_eq!(age(11_100), "3 h 5 min ago");
        assert_eq!(age(86_399), "23 h 59 min ago");
        assert_eq!(age(86_400), "1 d 0 h ago");
        assert_eq!(age(187_200), "2 d 4 h ago");
        // The clock was set back since: no age rather than a wrong one.
        assert_eq!(ago(999_999, 1_000_000), None);
    }

    #[test]
    fn a_moment_from_the_wire_carries_its_age_and_null_is_na() {
        let at = json!(1_762_790_401);
        assert_eq!(moment(&at, 1_762_791_155), "2025-11-10 16:00:01 UTC (12 min ago)");
        assert_eq!(moment(&at, 1_762_790_400), "2025-11-10 16:00:01 UTC");
        assert_eq!(moment(&at, 0), "2025-11-10 16:00:01 UTC");
        assert_eq!(moment(&Value::Null, 1_762_791_155), NA);
        // Not a count of seconds at all.
        assert_eq!(moment(&json!(-5), 1_762_791_155), NA);
        assert_eq!(moment(&json!("yesterday"), 1_762_791_155), NA);
    }
}
