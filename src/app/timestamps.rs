//! WhatsApp-style transcript timestamps.
//!
//! The transcript renders the sender's local clock time inside each bubble.
//! Saved sessions carry Pi's RFC3339 per-message timestamp; live messages
//! capture the send instant directly. Both reduce to `SystemTime` here so
//! rendering only ever sees one type.
//!
//! Local civil time comes from the platform clock (`localtime_r`, the same
//! source the OS clock uses), so clock labels follow the user's real time
//! zone without a time-zone database dependency. Malformed timestamps
//! degrade to "no time shown"; they never invent a clock value.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Parse a Pi session timestamp (RFC3339, e.g. `2026-12-17T15:37:20.123Z`)
/// into an instant. A missing offset is treated as UTC. Returns `None` for
/// anything malformed so the transcript simply omits the time.
pub(super) fn parse_timestamp(raw: &str) -> Option<SystemTime> {
    let (date, rest) = raw.split_once('T')?;
    let (time, offset) = rest
        .find(['Z', 'z', '+', '-'])
        .map_or((rest, ""), |index| rest.split_at(index));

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
        } else {
            let digits = offset.strip_prefix('+')?;
            (1i64, digits)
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
        sign * (i64::from(hours) * 3_600 + i64::from(minutes) * 60)
    };

    let days = days_from_civil(i64::from(year), i64::from(month), i64::from(day));
    let secs = days * 86_400 + i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second)
        - offset_secs;
    let secs = u64::try_from(secs).ok()?;
    Some(UNIX_EPOCH + Duration::from_secs(secs))
}

/// The 12-hour local clock label rendered inside a bubble, e.g. `1:44 PM`.
pub(super) fn clock_label(at: SystemTime) -> Option<String> {
    let local = local_time(at)?;
    let hour = u32::try_from(local.tm_hour).ok()? % 12;
    let hour = if hour == 0 { 12 } else { hour };
    let suffix = if local.tm_hour < 12 { "AM" } else { "PM" };
    Some(format!(
        "{}:{:02} {}",
        hour,
        u32::try_from(local.tm_min).ok()?,
        suffix
    ))
}

/// Howard Hinnant's `days_from_civil`: the continuous civil-day count from
/// the Unix epoch, so day ordering never depends on month lengths.
const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_position = (month + 9) % 12;
    let day_of_year = (153 * month_position + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn local_time(at: SystemTime) -> Option<libc::tm> {
    let secs = match at.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_secs()).ok()?,
        Err(error) => -i64::try_from(error.duration().as_secs()).ok()?,
    };
    let raw = secs as libc::time_t;
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    let pointer = unsafe { libc::localtime_r(&raw const raw, &raw mut local) };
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
    fn out_of_range_system_time_has_no_local_label() {
        let seconds = u64::try_from(i64::MAX).unwrap() + 1;
        if let Some(at) = UNIX_EPOCH.checked_add(Duration::from_secs(seconds)) {
            assert!(local_time(at).is_none());
        }
        if let Some(at) = UNIX_EPOCH.checked_sub(Duration::from_secs(seconds)) {
            assert!(local_time(at).is_none());
        }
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
}
