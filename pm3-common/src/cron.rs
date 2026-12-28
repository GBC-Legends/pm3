//! Cron schedules for `cron "0 3 * * *"`: restart a running process at those
//! times, in the server's local time.
//!
//! Five fields: minute, hour, day of month, month, day of week. Each is `*`,
//! a number, a range `a-b`, a step `*/n` or `a-b/n`, or a comma list of
//! these. Months and days may be named (`jan`, `mon`); Sunday is 0 or 7. As in
//! the system cron, when both days are restricted either one matching is
//! enough. `@hourly`, `@daily` (`@midnight`), `@weekly`, `@monthly` and
//! `@yearly` (`@annually`) are shorthands.
//!
//! Daylight saving time is treated as the system cron (Vixie cron) does: a
//! job at a fixed time that falls into the hour skipped in spring runs right
//! after the change, and one in the hour repeated in autumn runs once (see
//! [`Cron::next_run`]).

use crate::time::{Civil, days_in_month, local};

/// A parsed schedule. Each field is a bit set of the values it allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    minutes: u64,
    hours: u32,
    days: u32,
    months: u16,
    weekdays: u8,
    any_day: bool,
    any_weekday: bool,
    /// Minute and hour are single values: the job runs at a fixed time.
    fixed_time: bool,
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
const FIELDS: [(&str, u32, u32); 5] = [
    ("minute", 0, 59),
    ("hour", 0, 23),
    ("day of month", 1, 31),
    ("month", 1, 12),
    ("day of week", 0, 7),
];
/// How far ahead a run is looked for (a Feb 29 schedule waits up to 8 years).
const HORIZON_SECS: i64 = 9 * 366 * 86_400;

fn value(text: &str, field: usize) -> Result<u32, String> {
    let (name, min, max) = FIELDS[field];
    let lower = text.to_ascii_lowercase();
    let named = match field {
        3 => MONTHS
            .iter()
            .position(|m| *m == lower)
            .map(|i| i as u32 + 1),
        4 => WEEKDAYS.iter().position(|d| *d == lower).map(|i| i as u32),
        _ => None,
    };
    let n = match named {
        Some(n) => n,
        None => text
            .parse::<u32>()
            .map_err(|_| format!("'{text}' is not a {name} ({min}-{max})"))?,
    };
    if !(min..=max).contains(&n) {
        return Err(format!("{name} {n} is out of range ({min}-{max})"));
    }
    Ok(n)
}

/// The values one field allows, as bits; and whether it is a plain `*`.
fn field(text: &str, field: usize) -> Result<(u64, bool), String> {
    let (name, min, max) = FIELDS[field];
    let mut bits = 0u64;
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => {
                let step: u32 = step
                    .parse()
                    .ok()
                    .filter(|s| *s > 0)
                    .ok_or_else(|| format!("'{step}' is not a step in the {name} field"))?;
                (range, Some(step))
            }
            None => (part, None),
        };
        let (from, to) = match range {
            "*" => (min, max),
            _ => match range.split_once('-') {
                Some((a, b)) => (value(a, field)?, value(b, field)?),
                // `5/15` means from 5 to the end, every 15.
                None if step.is_some() => (value(range, field)?, max),
                None => {
                    let v = value(range, field)?;
                    (v, v)
                }
            },
        };
        if from > to {
            return Err(format!("{name} range {from}-{to} goes backwards"));
        }
        let step = step.unwrap_or(1);
        let mut v = from;
        while v <= to {
            bits |= 1 << v;
            v += step;
        }
    }
    Ok((bits, text == "*"))
}

impl Cron {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let expanded = match text {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            t if t.starts_with('@') => {
                return Err(format!(
                    "unknown shorthand '{t}' (@hourly, @daily, @weekly, @monthly, @yearly)"
                ));
            }
            t => t,
        };
        let parts: Vec<&str> = expanded.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(format!(
                "a schedule has 5 fields (minute hour day month weekday), like \"0 3 * * *\"; '{text}' has {}",
                parts.len()
            ));
        }
        let mut fields = [(0u64, false); 5];
        for (i, part) in parts.iter().enumerate() {
            fields[i] = field(part, i)?;
        }
        let (weekdays, any_weekday) = fields[4];
        // Sunday may be written 7.
        let weekdays = ((weekdays | weekdays >> 7) & 0x7f) as u8;
        let cron = Cron {
            minutes: fields[0].0,
            hours: fields[1].0 as u32,
            days: fields[2].0 as u32,
            any_day: fields[2].1,
            months: fields[3].0 as u16,
            weekdays,
            any_weekday,
            fixed_time: fields[0].0.count_ones() == 1 && fields[1].0.count_ones() == 1,
        };
        if cron.any_weekday && !cron.any_day {
            let possible = (1..=12).any(|m| {
                cron.months & (1 << m) != 0
                    && (1..=days_in_month(2024, m)).any(|d| cron.days & (1 << d) != 0)
            });
            if !possible {
                return Err(format!("'{text}' names a day that no month has"));
            }
        }
        Ok(cron)
    }

    fn day_matches(&self, c: &Civil) -> bool {
        let dom = self.days & (1 << c.day) != 0;
        let dow = self.weekdays & (1 << c.weekday) != 0;
        match (self.any_day, self.any_weekday) {
            (true, true) => true,
            (false, true) => dom,
            (true, false) => dow,
            (false, false) => dom || dow,
        }
    }

    /// Whether the job runs in this minute.
    pub fn matches(&self, c: &Civil) -> bool {
        self.months & (1 << c.month) != 0
            && self.day_matches(c)
            && self.hours & (1 << c.hour) != 0
            && self.minutes & (1 << c.minute) != 0
    }

    /// Whether the clock jumped forward just before `t` over a minute the job
    /// had a fixed time in (spring forward: that run happens now instead).
    fn skipped_before(&self, t: i64, now: &Civil, local: &dyn Fn(i64) -> Civil) -> bool {
        if !self.fixed_time {
            return false;
        }
        let before = local(t - 60);
        let jump = i64::from(now.offset - before.offset);
        if jump <= 0 || jump > 3 * 3600 {
            return false;
        }
        // The local minutes that never happened, as the old offset counts them.
        (0..jump / 60).any(|k| self.matches(&crate::time::at_offset(t + k * 60, before.offset)))
    }

    /// The next minute (unix seconds, on a minute boundary) after `after`
    /// in which the job runs, in `local` time.
    pub fn next_with(&self, after: i64, local: &dyn Fn(i64) -> Civil) -> Option<i64> {
        let mut t = (after.div_euclid(60) + 1) * 60;
        let end = t + HORIZON_SECS;
        while t < end {
            let c = local(t);
            if self.skipped_before(t, &c, local) {
                return Some(t);
            }
            let into_day = i64::from(c.hour * 3600 + c.minute * 60 + c.second);
            // Jumps stop an hour short of their goal: a day may be 23 hours.
            let short = |secs: i64| {
                if secs > 3600 {
                    secs - 3600
                } else {
                    secs.max(60)
                }
            };
            if self.months & (1 << c.month) == 0 {
                let left = i64::from(days_in_month(c.year, c.month) - c.day) * 86_400;
                t += short(left + 86_400 - into_day);
            } else if !self.day_matches(&c) {
                t += short(86_400 - into_day);
            } else if self.hours & (1 << c.hour) == 0 {
                t += i64::from(3600 - c.minute * 60 - c.second).max(60);
            } else if self.minutes & (1 << c.minute) == 0 {
                t += 60;
            } else {
                return Some(t);
            }
        }
        None
    }

    /// The next run after `after` in the server's time zone, skipping one in
    /// the same local minute as `last` (the hour repeated in autumn).
    pub fn next_run(&self, after: i64, last: Option<&Civil>) -> Option<i64> {
        let same_minute = |a: &Civil, b: &Civil| {
            (a.year, a.month, a.day, a.hour, a.minute) == (b.year, b.month, b.day, b.hour, b.minute)
        };
        let mut from = after;
        loop {
            let t = self.next_with(from, &local)?;
            match last {
                Some(last) if self.fixed_time && same_minute(&local(t), last) => from = t,
                _ => return Some(t),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{at_offset, days_from_civil};

    fn utc(y: i32, mo: u32, d: u32, h: i64, mi: i64) -> i64 {
        days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60
    }

    fn next(expr: &str, after: i64) -> i64 {
        Cron::parse(expr)
            .unwrap()
            .next_with(after, &|t| at_offset(t, 0))
            .unwrap()
    }

    #[test]
    fn schedules_parse() {
        for ok in [
            "* * * * *",
            "0 3 * * *",
            "*/15 9-17 * * mon-fri",
            "0,30 */2 1,15 jan-jun *",
            "5/10 * * * 7",
            "@daily",
            "0 0 29 2 *",
        ] {
            assert!(Cron::parse(ok).is_ok(), "{ok}");
        }
        for (bad, want) in [
            ("0 3 * *", "5 fields"),
            ("60 * * * *", "minute 60 is out of range"),
            ("* 24 * * *", "hour 24"),
            ("* * 0 * *", "day of month 0"),
            ("* * * 13 *", "month 13"),
            ("* * * * 8", "day of week 8"),
            ("*/0 * * * *", "not a step"),
            ("5-1 * * * *", "backwards"),
            ("x * * * *", "'x' is not a minute"),
            ("0 0 30 2 *", "no month has"),
            ("@often", "unknown shorthand"),
        ] {
            let err = Cron::parse(bad).unwrap_err();
            assert!(err.contains(want), "{bad}: {err}");
        }
    }

    #[test]
    fn next_runs() {
        let t = utc(2026, 12, 27, 14, 3); // a Sunday
        assert_eq!(next("* * * * *", t), t + 60);
        assert_eq!(next("0 3 * * *", t), utc(2026, 12, 28, 3, 0));
        assert_eq!(next("*/15 * * * *", t), utc(2026, 12, 27, 14, 15));
        assert_eq!(next("0 9 * * mon-fri", t), utc(2026, 12, 28, 9, 0));
        assert_eq!(next("0 0 1 * *", t), utc(2027, 1, 1, 0, 0));
        assert_eq!(next("0 0 29 2 *", t), utc(2028, 2, 29, 0, 0));
        // Either day matches when both are restricted.
        assert_eq!(next("0 0 1 * 1", t), utc(2026, 12, 28, 0, 0));
        assert_eq!(next("30 5 * * 0", t), utc(2027, 1, 3, 5, 30));
        assert_eq!(next("@hourly", t), utc(2026, 12, 27, 15, 0));
        // Sunday as 7.
        assert_eq!(next("0 0 * * 7", t), utc(2027, 1, 3, 0, 0));
    }

    /// A zone at +1 h that moves to +2 h at 02:00 on 2027-03-28 and back at
    /// 03:00 (+2 h) on 2027-10-31, like central Europe.
    fn europe(t: i64) -> Civil {
        let spring = utc(2027, 3, 28, 1, 0);
        let autumn = utc(2027, 10, 31, 1, 0);
        let offset = if (spring..autumn).contains(&t) {
            7200
        } else {
            3600
        };
        at_offset(t, offset)
    }

    #[test]
    fn daylight_saving_time_is_handled_like_cron() {
        // 02:30 does not exist on 2027-03-28: the job runs at 03:00 instead.
        let cron = Cron::parse("30 2 * * *").unwrap();
        let before = utc(2027, 3, 27, 12, 0);
        let first = cron.next_with(before, &europe).unwrap();
        assert_eq!(first, utc(2027, 3, 28, 1, 0));
        let c = europe(first);
        assert_eq!((c.day, c.hour, c.minute), (28, 3, 0));
        // Every-minute jobs simply skip the missing hour.
        let every = Cron::parse("* * * * *").unwrap();
        let t = every.next_with(utc(2027, 3, 28, 0, 59), &europe).unwrap();
        assert_eq!((europe(t).hour, europe(t).minute), (3, 0));

        // 02:30 happens twice on 2027-10-31; next_run skips the repeat.
        let cron = Cron::parse("30 2 * * *").unwrap();
        let first = cron.next_with(utc(2027, 10, 30, 12, 0), &europe).unwrap();
        let c = europe(first);
        assert_eq!((c.day, c.hour, c.minute, c.offset), (31, 2, 30, 7200));
        let repeat = cron.next_with(first, &europe).unwrap();
        let r = europe(repeat);
        assert_eq!((r.day, r.hour, r.minute, r.offset), (31, 2, 30, 3600));
    }
}
