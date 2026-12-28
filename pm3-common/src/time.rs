//! Wall-clock time without a date library: the server's local time (for cron
//! schedules and log timestamps) and ISO 8601 text.
//!
//! On Unix local time comes from `localtime_r`, so it follows `TZ` or
//! `/etc/localtime` like the rest of the system. Elsewhere it is UTC.

use std::time::{SystemTime, UNIX_EPOCH};

/// A moment as a calendar shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Civil {
    pub year: i32,
    /// 1-12
    pub month: u32,
    /// 1-31
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// 0 = Sunday
    pub weekday: u32,
    /// Seconds east of UTC.
    pub offset: i32,
}

pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Days since 1970-01-01 of a date (proleptic Gregorian).
pub fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
    (year, month, day)
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `unix` seconds at a fixed offset from UTC.
pub fn at_offset(unix: i64, offset: i32) -> Civil {
    let local = unix + i64::from(offset);
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    Civil {
        year,
        month,
        day,
        hour: secs / 3600,
        minute: secs / 60 % 60,
        second: secs % 60,
        weekday: (days + 4).rem_euclid(7) as u32,
        offset,
    }
}

/// `unix` seconds in the server's time zone.
pub fn local(unix: i64) -> Civil {
    #[cfg(unix)]
    {
        // SAFETY: localtime_r only writes the `tm` it is given.
        unsafe {
            let t = unix as libc::time_t;
            let mut tm: libc::tm = std::mem::zeroed();
            if !libc::localtime_r(&t, &mut tm).is_null() {
                return Civil {
                    year: tm.tm_year + 1900,
                    month: (tm.tm_mon + 1) as u32,
                    day: tm.tm_mday as u32,
                    hour: tm.tm_hour as u32,
                    minute: tm.tm_min as u32,
                    second: tm.tm_sec.min(59) as u32,
                    weekday: tm.tm_wday as u32,
                    offset: tm.tm_gmtoff as i32,
                };
            }
        }
    }
    at_offset(unix, 0)
}

/// `2026-12-27T14:03:05.123+03:00` (`Z` for UTC).
pub fn iso8601(unix_ms: i64, c: &Civil) -> String {
    let ms = unix_ms.rem_euclid(1000);
    let zone = if c.offset == 0 {
        "Z".to_string()
    } else {
        let sign = if c.offset < 0 { '-' } else { '+' };
        let off = c.offset.unsigned_abs();
        format!("{sign}{:02}:{:02}", off / 3600, off / 60 % 60)
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{ms:03}{zone}",
        c.year, c.month, c.day, c.hour, c.minute, c.second
    )
}

/// The local time of `unix_ms` in [`iso8601`] form.
pub fn local_iso8601(unix_ms: i64) -> String {
    iso8601(unix_ms, &local(unix_ms.div_euclid(1000)))
}

/// Reads the timestamp at the start of `line` (as written by
/// `log-timestamps`): unix milliseconds, if there is one.
pub fn parse_iso8601(line: &str) -> Option<i64> {
    let b = line.as_bytes();
    let num = |from: usize, len: usize| -> Option<i64> {
        let s = line.get(from..from + len)?;
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())?
    };
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' {
        return None;
    }
    let (year, month, day) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (hour, minute, second) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    let mut i = 19;
    let mut ms = 0;
    if b.get(i) == Some(&b'.') {
        let start = i + 1;
        i = start;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        let frac = line.get(start..i)?;
        if frac.is_empty() {
            return None;
        }
        let digits = &frac[..frac.len().min(3)];
        ms = digits.parse::<i64>().ok()? * 10_i64.pow(3 - digits.len() as u32);
    }
    let offset = match b.get(i)? {
        b'Z' => 0,
        sign @ (b'+' | b'-') => {
            if b.get(i + 3) != Some(&b':') {
                return None;
            }
            let secs = num(i + 1, 2)? * 3600 + num(i + 4, 2)? * 60;
            if *sign == b'-' { -secs } else { secs }
        }
        _ => return None,
    };
    let days = days_from_civil(year as i32, month as u32, day as u32);
    let unix = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    Some(unix * 1000 + ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_arithmetic() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        for days in [-1000, 0, 59, 11_016, 20_000, 30_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        // 2026-12-27 is a Sunday.
        let c = at_offset(days_from_civil(2026, 12, 27) * 86_400 + 3723, 0);
        assert_eq!((c.year, c.month, c.day, c.weekday), (2026, 12, 27, 0));
        assert_eq!((c.hour, c.minute, c.second), (1, 2, 3));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2100, 2), 28);
    }

    #[test]
    fn timestamps_round_trip() {
        let ms = 1_798_369_385_123; // 2026-12-27
        for offset in [0, 3 * 3600, -(5 * 3600 + 1800)] {
            let text = iso8601(ms, &at_offset(ms / 1000, offset));
            assert_eq!(parse_iso8601(&format!("{text} hello")), Some(ms), "{text}");
        }
        let text = iso8601(ms, &at_offset(ms / 1000, 3 * 3600));
        assert!(text.ends_with(".123+03:00"), "{text}");
        assert_eq!(
            parse_iso8601("2026-12-27T00:00:00Z x"),
            Some(days_from_civil(2026, 12, 27) * 86_400_000)
        );
        for bad in [
            "",
            "hello world, this is a line",
            "2026-12-27 00:00:00Z",
            "2026-13-01T00:00:00Z",
        ] {
            assert_eq!(parse_iso8601(bad), None, "{bad}");
        }
    }
}
