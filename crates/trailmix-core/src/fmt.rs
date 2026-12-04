//! Human-readable sizes and dates. Dates are UTC for now: converting to local time needs the
//! platform's time-zone database, which is a separate piece of work.

use std::time::{SystemTime, UNIX_EPOCH};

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

/// `YYYY-MM-DD HH:MM` in UTC. Times before 1970 and unset times give an empty string.
pub fn format_time(t: Option<SystemTime>) -> String {
    let Some(secs) = t.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64) else {
        return String::new();
    };
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rem / 3600, rem % 3600 / 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn sizes() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1024), "1.0 KB");
        assert_eq!(human_size(5 * 1024 * 1024 + 512 * 1024), "5.5 MB");
        assert!(human_size(u64::MAX).ends_with("TB"));
    }

    #[test]
    fn dates() {
        let t = |s| Some(UNIX_EPOCH + Duration::from_secs(s));
        assert_eq!(format_time(t(0)), "1970-01-01 00:00");
        assert_eq!(format_time(t(951_782_400 + 3600 * 13 + 60 * 5)), "2000-02-29 13:05");
        assert_eq!(format_time(t(1_700_000_000)), "2023-11-14 22:13");
        assert_eq!(format_time(None), "");
    }
}
