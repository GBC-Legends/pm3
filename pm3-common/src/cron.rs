//! Cron schedules for `cron "0 3 * * *"`: restart a running process at those
//! times, in the server's local time or in a given [`Zone`].
//!
//! Five fields: minute, hour, day of month, month, day of week; or six, with
//! seconds first (`*/10 * * * * *`). Each is `*`, a number, a range `a-b`, a
//! step `*/n` or `a-b/n`, or a comma list of these. Months and days may be
//! named (`jan`, `mon`); Sunday is 0 or 7. As in the system cron, when both
//! days are restricted either one matching is enough. `@hourly`, `@daily`
//! (`@midnight`), `@weekly`, `@monthly` and `@yearly` (`@annually`) are
//! shorthands, and `@every 15m` (or `30s`, `1h30m`, `2d`) runs at a fixed
//! interval instead of at calendar times.
//!
//! Daylight saving time is treated as the system cron (Vixie cron) does for
//! jobs at a fixed time, those whose minute and hour fields do not start with
//! `*`: one that falls into the hour skipped in spring runs right after the
//! change, and one in the hour repeated in autumn runs once (see
//! [`Cron::next_run`]). Other jobs follow the clock: they skip the missing
//! hour and run in both copies of the repeated one.

use crate::time::{Civil, at_offset, days_from_civil, days_in_month};
use crate::tz::Zone;

/// A parsed schedule. Each field is a bit set of the values it allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    seconds: u64,
    minutes: u64,
    hours: u32,
    days: u32,
    months: u16,
    weekdays: u8,
    any_day: bool,
    any_weekday: bool,
    /// Neither the minute nor the hour field starts with `*`: the job runs
    /// at fixed times of day, which daylight saving time must not skip or
    /// repeat.
    fixed_time: bool,
    /// `@every`: an interval in milliseconds instead of calendar fields.
    every_ms: Option<u64>,
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
const FIELDS: [(&str, u32, u32); 6] = [
    ("second", 0, 59),
    ("minute", 0, 59),
    ("hour", 0, 23),
    ("day of month", 1, 31),
    ("month", 1, 12),
    ("day of week", 0, 7),
];
const MONTH: usize = 4;
const WEEKDAY: usize = 5;
/// How far ahead a run is looked for (a Feb 29 schedule waits up to 8 years).
const HORIZON_SECS: i64 = 9 * 366 * 86_400;
/// The largest clock change looked at as daylight saving time.
const MAX_SHIFT_SECS: i64 = 3 * 3600;

fn value(text: &str, field: usize) -> Result<u32, String> {
    let (name, min, max) = FIELDS[field];
    let lower = text.to_ascii_lowercase();
    let named = match field {
        MONTH => MONTHS
            .iter()
            .position(|m| *m == lower)
            .map(|i| i as u32 + 1),
        WEEKDAY => WEEKDAYS.iter().position(|d| *d == lower).map(|i| i as u32),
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

/// `15m`, `30s`, `1h30m`, `2d`, `500ms` in milliseconds.
fn interval(text: &str) -> Result<u64, String> {
    let bad = || format!("'@every {text}' needs an interval like 30s, 15m or 1h30m");
    let mut rest = text;
    let mut ms = 0u64;
    if rest.is_empty() {
        return Err(bad());
    }
    while !rest.is_empty() {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let n: u64 = rest[..digits].parse().map_err(|_| bad())?;
        rest = &rest[digits..];
        let letters = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        let unit = match &rest[..letters] {
            "ms" => 1,
            "s" => 1000,
            "m" => 60_000,
            "h" => 3_600_000,
            "d" => 86_400_000,
            _ => return Err(bad()),
        };
        rest = &rest[letters..];
        ms = n
            .checked_mul(unit)
            .and_then(|v| ms.checked_add(v))
            .filter(|&v| v <= i64::MAX as u64 / 2)
            .ok_or_else(bad)?;
    }
    if ms < 1000 {
        return Err(format!("'@every {text}' is shorter than a second"));
    }
    Ok(ms)
}

/// The lowest value at or above `from` in a bit set.
fn first_from(bits: u64, from: u32) -> Option<u32> {
    let left = bits & (u64::MAX << from);
    (left != 0).then(|| left.trailing_zeros())
}

/// A calendar time as seconds, for comparing what two clocks showed.
fn wall(c: &Civil) -> i64 {
    days_from_civil(c.year, c.month, c.day) * 86_400
        + i64::from(c.hour * 3600 + c.minute * 60 + c.second)
}

/// Whether a run at `c` shows a clock time no later than the `last` run
/// did, by at most a clock change: the clock was set back since.
fn repeats(c: &Civil, last: &Civil) -> bool {
    (0..=MAX_SHIFT_SECS).contains(&(wall(last) - wall(c)))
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
            t if t.split_whitespace().next() == Some("@every") => {
                let rest: String = t["@every".len()..].split_whitespace().collect();
                return Ok(Cron {
                    seconds: 0,
                    minutes: 0,
                    hours: 0,
                    days: 0,
                    months: 0,
                    weekdays: 0,
                    any_day: false,
                    any_weekday: false,
                    fixed_time: false,
                    every_ms: Some(interval(&rest)?),
                });
            }
            t if t.starts_with('@') => {
                return Err(format!(
                    "unknown shorthand '{t}' (@hourly, @daily, @weekly, @monthly, @yearly, @every 15m)"
                ));
            }
            t => t,
        };
        let mut parts: Vec<&str> = expanded.split_whitespace().collect();
        match parts.len() {
            5 => parts.insert(0, "0"),
            6 => {}
            n => {
                return Err(format!(
                    "a schedule has 5 fields (minute hour day month weekday), like \"0 3 * * *\", or 6 with seconds first; '{text}' has {n}"
                ));
            }
        }
        let mut fields = [(0u64, false); 6];
        for (i, part) in parts.iter().enumerate() {
            fields[i] = field(part, i)?;
        }
        let (weekdays, any_weekday) = fields[WEEKDAY];
        // Sunday may be written 7.
        let weekdays = ((weekdays | weekdays >> 7) & 0x7f) as u8;
        let cron = Cron {
            seconds: fields[0].0,
            minutes: fields[1].0,
            hours: fields[2].0 as u32,
            days: fields[3].0 as u32,
            any_day: fields[3].1,
            months: fields[MONTH].0 as u16,
            weekdays,
            any_weekday,
            fixed_time: !parts[1].starts_with('*') && !parts[2].starts_with('*'),
            every_ms: None,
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

    /// The interval of an `@every` schedule, in milliseconds.
    pub fn every_ms(&self) -> Option<u64> {
        self.every_ms
    }

    /// For `@every`: the first run after `after_ms` of one that started
    /// counting at `since_ms` (runs at since + n * interval, n >= 1).
    pub fn next_every(&self, since_ms: i64, after_ms: i64) -> Option<i64> {
        let every = i64::try_from(self.every_ms?).ok()?;
        let n = if after_ms < since_ms {
            1
        } else {
            (after_ms - since_ms) / every + 1
        };
        since_ms.checked_add(n.checked_mul(every)?)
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

    /// Whether the job runs in this minute (at some second of it). Never
    /// for `@every`, which has no calendar times.
    pub fn matches(&self, c: &Civil) -> bool {
        self.months & (1 << c.month) != 0
            && self.day_matches(c)
            && self.hours & (1 << c.hour) != 0
            && self.minutes & (1 << c.minute) != 0
    }

    /// Whether the job runs at this second.
    pub fn matches_at(&self, c: &Civil) -> bool {
        self.matches(c) && self.seconds & (1 << c.second) != 0
    }

    /// Whether the clock jumped forward just before `t` over a time the job
    /// had a fixed run at (spring forward: that run happens now instead).
    fn skipped_before(&self, t: i64, now: &Civil, local: &dyn Fn(i64) -> Civil) -> bool {
        if !self.fixed_time {
            return false;
        }
        let before = local(t - 1).offset;
        let jump = i64::from(now.offset - before);
        if jump <= 0 || jump > MAX_SHIFT_SECS {
            return false;
        }
        // The clock readings that never showed, a minute at a time.
        let (mut w, end) = (t + i64::from(before), t + i64::from(now.offset));
        while w < end {
            let c = at_offset(w, 0);
            let minute_end = (w - i64::from(c.second) + 60).min(end);
            let to = c.second + (minute_end - w) as u32;
            let secs = (u64::MAX << c.second) & !(u64::MAX << to);
            if self.matches(&c) && self.seconds & secs != 0 {
                return true;
            }
            w = minute_end;
        }
        false
    }

    /// How far from `c` the next time the fields allow is, as its clock
    /// counts; 0 when `c` itself is one.
    fn step(&self, c: &Civil) -> i64 {
        let into_day = i64::from(c.hour * 3600 + c.minute * 60 + c.second);
        let into_hour = i64::from(c.minute * 60 + c.second);
        if self.months & (1 << c.month) == 0 {
            return i64::from(days_in_month(c.year, c.month) - c.day + 1) * 86_400 - into_day;
        }
        if !self.day_matches(c) {
            return 86_400 - into_day;
        }
        match first_from(u64::from(self.hours), c.hour) {
            None => return 86_400 - into_day,
            Some(h) if h > c.hour => return i64::from(h - c.hour) * 3600 - into_hour,
            Some(_) => {}
        }
        match first_from(self.minutes, c.minute) {
            None => return 3600 - into_hour,
            Some(m) if m > c.minute => {
                return i64::from(m - c.minute) * 60 - i64::from(c.second);
            }
            Some(_) => {}
        }
        match first_from(self.seconds, c.second) {
            None => 60 - i64::from(c.second),
            Some(s) => i64::from(s - c.second),
        }
    }

    /// The next second (unix seconds) after `after` at which the job runs,
    /// in `local` time. An `@every` job runs its interval after `after`,
    /// rounded up to a whole second.
    pub fn next_with(&self, after: i64, local: &dyn Fn(i64) -> Civil) -> Option<i64> {
        if let Some(ms) = self.every_ms {
            return after.checked_add(i64::try_from(ms.div_ceil(1000)).ok()?);
        }
        let mut t = after + 1;
        let end = t + HORIZON_SECS;
        let mut c = local(t);
        let mut clock_changed = true;
        while t < end {
            if clock_changed && self.skipped_before(t, &c, local) {
                return Some(t);
            }
            let step = self.step(&c);
            if step == 0 {
                return Some(t);
            }
            let next = t + step;
            let n = local(next);
            if n.offset == c.offset {
                (t, c, clock_changed) = (next, n, false);
                continue;
            }
            // The clock changes on the way: stop at the change, which the
            // jump (counted on the old clock) may have overshot.
            let (mut lo, mut hi) = (t, next);
            while hi - lo > 1 {
                let mid = lo + (hi - lo) / 2;
                if local(mid).offset == c.offset {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            (t, c, clock_changed) = (hi, local(hi), true);
        }
        None
    }

    /// The next run after `after` (unix seconds) in `zone`. A fixed-time
    /// job skips a run whose clock time is not past that of `last`, the
    /// previous run: the hour repeated in autumn runs once.
    pub fn next_in(&self, after: i64, zone: &Zone, last: Option<&Civil>) -> Option<i64> {
        let local = |t| zone.civil(t);
        let mut from = after;
        loop {
            let t = self.next_with(from, &local)?;
            match last {
                Some(last) if self.fixed_time && repeats(&local(t), last) => from = t,
                _ => return Some(t),
            }
        }
    }

    /// [`Cron::next_in`] in the server's time zone.
    pub fn next_run(&self, after: i64, last: Option<&Civil>) -> Option<i64> {
        self.next_in(after, crate::time::local_zone(), last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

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
            "*/10 * * * * *",
            "30 0 3 * * *",
            "@every 15m",
            "@every 1h30m",
            "@every  2d 12h",
        ] {
            assert!(Cron::parse(ok).is_ok(), "{ok}");
        }
        for (bad, want) in [
            ("0 3 * *", "5 fields"),
            ("0 0 0 3 * * *", "6 with seconds"),
            ("60 * * * *", "minute 60 is out of range"),
            ("60 * * * * *", "second 60 is out of range"),
            ("* 24 * * *", "hour 24"),
            ("* * 0 * *", "day of month 0"),
            ("* * * 13 *", "month 13"),
            ("* * * * 8", "day of week 8"),
            ("*/0 * * * *", "not a step"),
            ("5-1 * * * *", "backwards"),
            ("x * * * *", "'x' is not a minute"),
            ("0 0 30 2 *", "no month has"),
            ("@often", "unknown shorthand"),
            ("@every", "needs an interval"),
            ("@every 15", "needs an interval"),
            ("@every 15x", "needs an interval"),
            ("@every m", "needs an interval"),
            ("@every 500ms", "shorter than a second"),
            ("@every 0s", "shorter than a second"),
            ("@every 99999999999999999d", "needs an interval"),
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
        // Seconds.
        assert_eq!(next("*/10 * * * * *", t), t + 10);
        assert_eq!(next("*/10 * * * * *", t + 10), t + 20);
        assert_eq!(next("*/10 * * * * *", t + 55), t + 60);
        assert_eq!(next("30 0 3 * * *", t), utc(2026, 12, 28, 3, 0) + 30);
        assert_eq!(next("0 0 3 * * *", t), next("0 3 * * *", t));
        // Five fields run at second 0 only.
        assert_eq!(next("* * * * *", t + 1), t + 60);
    }

    #[test]
    fn every() {
        let cron = Cron::parse("@every 1h30m").unwrap();
        assert_eq!(cron.every_ms(), Some(5_400_000));
        assert_eq!(Cron::parse("0 3 * * *").unwrap().every_ms(), None);
        let t = utc(2026, 12, 27, 14, 3);
        assert_eq!(next("@every 1h30m", t), t + 5400);
        assert_eq!(next("@every 1500ms", t), t + 2);
        assert!(!cron.matches(&at_offset(t, 0)));
        // Counting from a reference instant.
        let since = 1_000_000;
        assert_eq!(cron.next_every(since, since), Some(since + 5_400_000));
        assert_eq!(cron.next_every(since, since - 5), Some(since + 5_400_000));
        assert_eq!(
            cron.next_every(since, since + 5_399_999),
            Some(since + 5_400_000)
        );
        assert_eq!(
            cron.next_every(since, since + 5_400_000),
            Some(since + 10_800_000)
        );
        assert_eq!(Cron::parse("@daily").unwrap().next_every(0, 0), None);
        // The zone does not matter.
        let msk = Zone::posix("MSK-3").unwrap();
        assert_eq!(cron.next_in(t, &msk, None), Some(t + 5400));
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

        // 02:30 happens twice on 2027-10-31; next_in skips the repeat.
        let cron = Cron::parse("30 2 * * *").unwrap();
        let first = cron.next_with(utc(2027, 10, 30, 12, 0), &europe).unwrap();
        let c = europe(first);
        assert_eq!((c.day, c.hour, c.minute, c.offset), (31, 2, 30, 7200));
        let repeat = cron.next_with(first, &europe).unwrap();
        let r = europe(repeat);
        assert_eq!((r.day, r.hour, r.minute, r.offset), (31, 2, 30, 3600));

        let cet = Zone::posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        let after = cron.next_in(first, &cet, Some(&c)).unwrap();
        assert_eq!(after, utc(2027, 11, 1, 1, 30));
        // A range of hours is a fixed time too; a step from `*` is not.
        let range = Cron::parse("0,30 2-3 * * *").unwrap();
        let mut runs = Vec::new();
        let mut at = utc(2027, 10, 30, 23, 0);
        let mut last = None;
        while runs.len() < 4 {
            at = range.next_in(at, &cet, last.as_ref()).unwrap();
            last = Some(cet.civil(at));
            runs.push((
                last.unwrap().hour,
                last.unwrap().minute,
                last.unwrap().offset,
            ));
        }
        assert_eq!(
            runs,
            [(2, 0, 7200), (2, 30, 7200), (3, 0, 3600), (3, 30, 3600)]
        );
        let step = Cron::parse("*/30 2 * * *").unwrap();
        let first = step.next_in(utc(2027, 10, 30, 23, 0), &cet, None).unwrap();
        let c = cet.civil(first);
        let t = step.next_in(first, &cet, Some(&c)).unwrap();
        let t = step.next_in(t, &cet, Some(&cet.civil(t))).unwrap();
        let c = cet.civil(t);
        assert_eq!((c.hour, c.minute, c.offset), (2, 0, 3600));

        // Seconds in the skipped hour: one run at the change.
        let secs = Cron::parse("*/10 30 2 * * *").unwrap();
        let t = secs.next_in(utc(2027, 3, 27, 12, 0), &cet, None).unwrap();
        assert_eq!(t, utc(2027, 3, 28, 1, 0));
        let t = secs.next_in(t, &cet, Some(&cet.civil(t))).unwrap();
        assert_eq!(t, utc(2027, 3, 29, 0, 30));
    }

    /// Runs found by looking at every `step` seconds from `from` to `to`,
    /// with the daylight saving rules written out plainly.
    fn brute_force(crons: &[Cron], zone: &Zone, from: i64, to: i64, step: i64) -> Vec<Vec<i64>> {
        let mut runs = vec![Vec::new(); crons.len()];
        let mut last: Vec<Option<i64>> = vec![None; crons.len()];
        let mut prev = zone.civil(from - step);
        let mut t = from;
        while t < to {
            let c = zone.civil(t);
            let jump = i64::from(c.offset - prev.offset);
            let now = wall(&c);
            for (i, cron) in crons.iter().enumerate() {
                let mut due = cron.matches_at(&c);
                if !due && cron.fixed_time && (1..=MAX_SHIFT_SECS).contains(&jump) {
                    // Clock readings skipped between the previous step and this one.
                    let skipped = t + i64::from(prev.offset);
                    due = (0..jump)
                        .step_by(step as usize)
                        .any(|k| cron.matches_at(&at_offset(skipped + k, 0)));
                }
                if due
                    && cron.fixed_time
                    && last[i].is_some_and(|l| l - now >= 0 && l - now <= MAX_SHIFT_SECS)
                {
                    due = false;
                }
                if due {
                    runs[i].push(t);
                    last[i] = Some(now);
                }
            }
            prev = c;
            t += step;
        }
        runs
    }

    fn chain(cron: &Cron, zone: &Zone, from: i64, to: i64) -> Vec<i64> {
        let mut runs = Vec::new();
        let mut at = from - 1;
        let mut last = None;
        while let Some(t) = cron.next_in(at, zone, last.as_ref()) {
            if t >= to {
                break;
            }
            runs.push(t);
            last = Some(zone.civil(t));
            at = t;
        }
        runs
    }

    fn zones() -> Vec<Zone> {
        let mut zones = vec![
            Zone::utc(),
            Zone::posix("MSK-3").unwrap(),
            Zone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap(),
            Zone::posix("<+1030>-10:30<+11>-11,M10.1.0,M4.1.0").unwrap(),
        ];
        if crate::tz::zoneinfo_dir().join("Europe/Moscow").is_file() {
            for name in ["Europe/Moscow", "America/New_York", "Australia/Lord_Howe"] {
                zones.push(Zone::named(name).unwrap());
            }
        } else {
            eprintln!("no system time zone database; checking POSIX rules only");
        }
        zones
    }

    const SCHEDULES: [&str; 13] = [
        "0 3 * * *",
        "30 2 * * *",
        "*/15 * * * *",
        "0 0 29 2 *",
        "0 9 * * mon-fri",
        "0 0 1,15 * 5",
        "0 2 * * *",
        "45 1 * * *",
        "30 1 * * *",
        "0,30 1-2 * * *",
        "* 2 * * *",
        "@hourly",
        "15 */6 * 3,4,10,11 sun",
    ];

    fn check_minutes(from_year: i32, to_year: i32) {
        let started = Instant::now();
        let crons: Vec<Cron> = SCHEDULES.iter().map(|s| Cron::parse(s).unwrap()).collect();
        let (from, to) = (utc(from_year, 1, 1, 0, 0), utc(to_year, 1, 1, 0, 0));
        for zone in zones() {
            let want = brute_force(&crons, &zone, from, to, 60);
            for (i, cron) in crons.iter().enumerate() {
                let got = chain(cron, &zone, from, to);
                assert!(!want[i].is_empty(), "{} in {}", SCHEDULES[i], zone.name());
                if got != want[i] {
                    let at = got.iter().zip(&want[i]).position(|(a, b)| a != b);
                    panic!(
                        "{} in {}: {} runs, {} expected; first difference at {:?}: {:?} vs {:?}",
                        SCHEDULES[i],
                        zone.name(),
                        got.len(),
                        want[i].len(),
                        at,
                        at.and_then(|a| got.get(a)).map(|&t| zone.civil(t)),
                        at.and_then(|a| want[i].get(a)).map(|&t| zone.civil(t)),
                    );
                }
            }
        }
        eprintln!("{from_year}-{to_year}: {:?}", started.elapsed());
    }

    /// Every minute of two years with clock changes both ways and a February 29.
    #[test]
    fn next_matches_brute_force() {
        check_minutes(2027, 2029);
    }

    /// Every minute from 2025 to 2035 (run with `--ignored`, best in release).
    #[test]
    #[ignore]
    fn next_matches_brute_force_ten_years() {
        check_minutes(2025, 2035);
    }

    /// Every second of the days around the clock changes, for schedules
    /// with seconds.
    #[test]
    fn seconds_match_brute_force() {
        let schedules = [
            "*/10 * * * * *",
            "30 30 2 * * *",
            "0 */20 1 * * *",
            "15,45 0 2 * * *",
            "*/7 * 2 * * *",
            "5 * 1-2 * * *",
        ];
        let crons: Vec<Cron> = schedules.iter().map(|s| Cron::parse(s).unwrap()).collect();
        let windows = [
            utc(2025, 3, 8, 12, 0),
            utc(2025, 11, 1, 12, 0),
            utc(2025, 4, 5, 0, 0),
            utc(2025, 10, 4, 0, 0),
        ];
        for zone in zones() {
            for from in windows {
                let to = from + 86_400;
                let want = brute_force(&crons, &zone, from, to, 1);
                for (i, cron) in crons.iter().enumerate() {
                    assert_eq!(
                        chain(cron, &zone, from, to),
                        want[i],
                        "{} in {}",
                        schedules[i],
                        zone.name()
                    );
                }
            }
        }
    }
}
