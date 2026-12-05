//! Human-readable sizes and dates. Dates are shown in the operating system's time zone.

use jiff::Timestamp;
use jiff::tz::TimeZone;
use std::sync::OnceLock;
use std::time::SystemTime;

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", UNITS[i])
}

/// The machine's time zone as the operating system reports it (TZ database on Linux and macOS,
/// the Windows registry on Windows). Read once: daylight saving is handled by the zone's rules,
/// so only a deliberate change of the system zone needs a restart to show.
/// Which of three shade steps a file size falls in: 0 under 1 MiB, 1 under 100 MiB, 2 above.
pub fn size_tier(bytes: u64) -> u8 {
    match bytes {
        0..=1_048_575 => 0,
        1_048_576..=104_857_599 => 1,
        _ => 2,
    }
}

/// Three steps of recency: 2 within a week of `now`, 1 within 30 days, 0 older or unknown.
pub fn age_tier(t: Option<SystemTime>, now: SystemTime) -> u8 {
    let Some(age) = t.and_then(|t| now.duration_since(t).ok().or(Some(Default::default()))) else {
        return 0;
    };
    match age.as_secs() / 86_400 {
        0..=6 => 2,
        7..=29 => 1,
        _ => 0,
    }
}

pub fn system_zone() -> &'static TimeZone {
    static ZONE: OnceLock<TimeZone> = OnceLock::new();
    ZONE.get_or_init(TimeZone::system)
}

/// `YYYY-MM-DD HH:MM` in the system time zone. Unset or unrepresentable times give an empty string.
pub fn format_time(t: Option<SystemTime>) -> String {
    format_time_in(t, system_zone())
}

pub fn format_time_in(t: Option<SystemTime>, zone: &TimeZone) -> String {
    let Some(ts) = t.and_then(|t| Timestamp::try_from(t).ok()) else {
        return String::new();
    };
    ts.to_zoned_datetime(zone.clone())
        .strftime("%Y-%m-%d %H:%M")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1024), "1.0 KB");
        assert_eq!(human_size(5 * 1024 * 1024 + 512 * 1024), "5.5 MB");
        assert!(human_size(u64::MAX).ends_with("TB"));
    }

    use std::time::{Duration, UNIX_EPOCH};

    fn at(secs: u64) -> Option<SystemTime> {
        Some(UNIX_EPOCH + Duration::from_secs(secs))
    }
    fn fixed(seconds: i32) -> TimeZone {
        jiff::tz::Offset::from_seconds(seconds)
            .unwrap()
            .to_time_zone()
    }

    #[test]
    fn utc_dates() {
        let utc = TimeZone::UTC;
        assert_eq!(format_time_in(at(0), &utc), "1970-01-01 00:00");
        assert_eq!(
            format_time_in(at(951_782_400 + 3600 * 13 + 60 * 5), &utc),
            "2000-02-29 13:05"
        );
        assert_eq!(format_time_in(at(1_700_000_000), &utc), "2023-11-14 22:13");
        assert_eq!(format_time_in(None, &utc), "");
    }

    #[test]
    fn offsets_shift_the_date_including_across_midnight() {
        // 2023-11-14 22:13 UTC is already the next day in India (UTC+5:30).
        assert_eq!(
            format_time_in(at(1_700_000_000), &fixed(19_800)),
            "2023-11-15 03:43"
        );
        assert_eq!(
            format_time_in(at(1_700_000_000), &fixed(-8 * 3600)),
            "2023-11-14 14:13"
        );
    }

    #[test]
    fn daylight_saving_follows_the_zone_rules() {
        let Ok(ny) = TimeZone::get("America/New_York") else {
            eprintln!("skipping: no time-zone database on this machine");
            return;
        };
        assert_eq!(
            format_time_in(at(1_688_212_800), &ny),
            "2023-07-01 08:00",
            "summer: UTC-4"
        );
        assert_eq!(
            format_time_in(at(1_672_574_400), &ny),
            "2023-01-01 07:00",
            "winter: UTC-5"
        );
    }

    #[test]
    fn the_system_zone_is_usable() {
        // Whatever the machine's zone is, formatting must work and be stable.
        let a = format_time(at(1_700_000_000));
        eprintln!("system zone renders 1700000000 as {a}");
        assert_eq!(a.len(), 16);
        assert_eq!(a, format_time(at(1_700_000_000)));
    }

    #[test]
    fn size_and_age_fall_into_three_tiers() {
        assert_eq!(
            [0, 1_048_575, 1_048_576, 104_857_599, 104_857_600].map(size_tier),
            [0, 0, 1, 1, 2]
        );
        let sec = |n: u64| SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(n);
        let now = sec(10_000_000);
        let ago = |d: u64| Some(sec(10_000_000 - d * 86_400));
        assert_eq!(age_tier(ago(0), now), 2);
        assert_eq!(age_tier(ago(6), now), 2);
        assert_eq!(age_tier(ago(7), now), 1);
        assert_eq!(age_tier(ago(29), now), 1);
        assert_eq!(age_tier(ago(30), now), 0);
        assert_eq!(age_tier(None, now), 0);
        // A date in the future counts as recent, not as a crash.
        assert_eq!(age_tier(Some(sec(10_000_500)), now), 2);
    }
}
