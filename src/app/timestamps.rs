//! WhatsApp-style transcript timestamps.
//!
//! The transcript renders the sender's local clock time inside each bubble
//! and a centered date chip whenever the local day changes. Saved sessions
//! carry Pi's RFC3339 per-message timestamp; live messages capture the send
//! instant directly. Both reduce to `SystemTime` here so rendering only ever
//! sees one type.
//!
//! Local civil time comes from the platform clock (`localtime_r`, the same
//! source the OS clock uses), so day boundaries and clock labels follow the
//! user's real time zone without a time-zone database dependency. Malformed
//! timestamps degrade to "no time shown"; they never invent a clock value.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A local civil day: the key a transcript date chip renders and groups by.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Day {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

/// Parse a Pi session timestamp (RFC3339, e.g. `2026-12-17T15:37:20.123Z`)
/// into an instant. A missing offset is treated as UTC. Returns `None` for
/// anything malformed so the transcript simply omits the time.
pub(super) fn parse_timestamp(raw: &str) -> Option<SystemTime> {
    let (date, rest) = raw.split_once('T')?;
    let (time, offset) = match rest.find(['Z', 'z', '+', '-']) {
        Some(index) => rest.split_at(index),
        None => (rest, ""),
    };

    let mut date_parts = date.split('-');
    let year: i32 = date_parts.next()?.parse().ok()?;
    let month: u8 = date_parts.next()?.parse().ok()?;
    let day: u8 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some()
        || year < 1600
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
    {
        return None;
    }

    let mut time_parts = time.split(':');
    let hour: u32 = time_parts.next()?.parse().ok()?;
    let minute: u32 = time_parts.next()?.parse().ok()?;
    let second: u32 = time_parts.next()?.split('.').next()?.parse().ok()?;
    if time_parts.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }

    let offset_secs: i64 = if offset.is_empty() || offset == "Z" || offset == "z" {
        0
    } else {
        let (sign, digits) = if let Some(digits) = offset.strip_prefix('-') {
            (-1i64, digits)
        } else if let Some(digits) = offset.strip_prefix('+') {
            (1i64, digits)
        } else {
            return None;
        };
        let (hours, minutes) = if let Some((hours, minutes)) = digits.split_once(':') {
            (hours, minutes)
        } else if digits.len() == 4 {
            digits.split_at(2)
        } else {
            return None;
        };
        if hours.len() != 2 || minutes.len() != 2 {
            return None;
        }
        let hours: i32 = hours.parse().ok()?;
        let minutes: i32 = minutes.parse().ok()?;
        if hours > 23 || minutes > 59 {
            return None;
        }
        sign * (hours as i64 * 3_600 + minutes as i64 * 60)
    };

    let days = days_from_civil(year as i64, month as i64, day as i64);
    let secs =
        days * 86_400 + hour as i64 * 3_600 + minute as i64 * 60 + second as i64 - offset_secs;
    if secs < 0 {
        return None;
    }
    Some(UNIX_EPOCH + Duration::from_secs(secs as u64))
}

/// The local civil day an instant falls on (the user's time zone).
pub(super) fn day_key(at: SystemTime) -> Option<Day> {
    let local = local_time(at)?;
    Some(Day {
        year: local.tm_year + 1900,
        month: (local.tm_mon + 1) as u8,
        day: local.tm_mday as u8,
    })
}

/// The 12-hour local clock label rendered inside a bubble, e.g. `1:44 PM`.
pub(super) fn clock_label(at: SystemTime) -> Option<String> {
    let local = local_time(at)?;
    let hour = local.tm_hour as u32 % 12;
    let hour = if hour == 0 { 12 } else { hour };
    let suffix = if local.tm_hour < 12 { "AM" } else { "PM" };
    Some(format!("{}:{:02} {}", hour, local.tm_min as u32, suffix))
}

/// The centered chip label for a day boundary: `Today`, `Yesterday`, or a
/// short date that gains the year when it is not the current year.
pub(super) fn day_label(day: Day) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let today = day_key(SystemTime::now());
    let day_number = days_from_civil(day.year as i64, day.month as i64, day.day as i64);
    if let Some(today) = today {
        let today_number = days_from_civil(today.year as i64, today.month as i64, today.day as i64);
        if day_number == today_number {
            return "Today".to_owned();
        }
        if day_number == today_number - 1 {
            return "Yesterday".to_owned();
        }
    }
    let month = MONTHS.get(day.month as usize - 1).copied().unwrap_or("?");
    if today.is_some_and(|today| today.year == day.year) {
        format!("{month} {}", day.day)
    } else {
        format!("{month} {}, {}", day.day, day.year)
    }
}

/// Howard Hinnant's `days_from_civil`: the continuous civil-day count from
/// the Unix epoch, so day ordering never depends on month lengths.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_position = (month + 9) % 12;
    let day_of_year = (153 * month_position + 2) / 5 + day - 1;
    let day_of_era =
        year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn local_time(at: SystemTime) -> Option<libc::tm> {
    let secs = match at.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(error) => -(error.duration().as_secs() as i64),
    };
    let raw = secs as libc::time_t;
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    let pointer = unsafe { libc::localtime_r(&raw, &mut local) };
    (!pointer.is_null()).then_some(local)
}

#[cfg(test)]
mod tests {
    use super::*;

    const UTC_2026_12_17_1537: u64 = 1_797_521_840;

    #[test]
    fn parses_rfc3339_utc_with_fraction() {
        assert_eq!(
            parse_timestamp("2026-12-17T15:37:20.123Z"),
            Some(UNIX_EPOCH + Duration::from_secs(UTC_2026_12_17_1537))
        );
        assert_eq!(
            parse_timestamp("2026-12-17T15:37:20Z"),
            Some(UNIX_EPOCH + Duration::from_secs(UTC_2026_12_17_1537))
        );
    }

    #[test]
    fn numeric_offset_converts_to_utc() {
        assert_eq!(
            parse_timestamp("2026-12-17T15:37:20+02:00"),
            Some(UNIX_EPOCH + Duration::from_secs(UTC_2026_12_17_1537 - 7_200))
        );
        assert_eq!(
            parse_timestamp("2026-12-17T15:37:20-05:30"),
            Some(UNIX_EPOCH + Duration::from_secs(UTC_2026_12_17_1537 + 19_800))
        );
    }

    #[test]
    fn missing_offset_means_utc() {
        assert_eq!(
            parse_timestamp("2026-12-17T15:37:20"),
            Some(UNIX_EPOCH + Duration::from_secs(UTC_2026_12_17_1537))
        );
    }

    #[test]
    fn malformed_timestamps_are_rejected() {
        for raw in [
            "",
            "not a timestamp",
            "2026-12-17",
            "2026-13-17T15:37:20Z",
            "2026-12-32T15:37:20Z",
            "2026-12-17T25:37:20Z",
            "2026-12-17T15:37:20+99:00",
            "2026-12-17T15:37:20+02:0",
            "2026-12-17T15:37:20Zextra",
        ] {
            assert_eq!(parse_timestamp(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn clock_label_is_12_hour_with_suffix() {
        let at = parse_timestamp("2026-12-17T15:37:20Z").expect("valid");
        let label = clock_label(at).expect("local time readable");
        assert!(label.contains(':'), "{label}");
        assert!(label.ends_with(" AM") || label.ends_with(" PM"), "{label}");
    }

    #[test]
    fn day_key_round_trips_a_parsed_timestamp() {
        let at = parse_timestamp("2026-12-17T15:37:20Z").expect("valid");
        let day = day_key(at).expect("local time readable");
        assert_eq!(days_from_civil(day.year as i64, day.month as i64, day.day as i64), 20_804);
    }

    #[test]
    fn current_day_is_labelled_today() {
        let day = day_key(SystemTime::now()).expect("local time readable");
        assert_eq!(day_label(day), "Today");
    }
}