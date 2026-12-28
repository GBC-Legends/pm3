//! Time zones without the C library: TZif files from the system time zone
//! database (RFC 8536) and POSIX `TZ` rules such as `EST5EDT,M3.2.0,M11.1.0`.
//!
//! A TZif file lists every change of a zone's offset up to some year; the
//! POSIX rule in its footer says how the clocks change after that. `TZ` may
//! also hold such a rule on its own. Leap seconds are ignored, as they are
//! by everything that counts time in unix seconds.

use crate::time::{Civil, at_offset, days_from_civil, days_in_month};
use std::path::{Path, PathBuf};

/// Where the system time zone database lives (`TZDIR` overrides it).
const ZONEINFO: &str = "/usr/share/zoneinfo";

/// Names that mean UTC, accepted even without a time zone database.
const UTC_NAMES: [&str; 10] = [
    "UTC",
    "Etc/UTC",
    "UCT",
    "Etc/UCT",
    "GMT",
    "Etc/GMT",
    "Zulu",
    "Etc/Zulu",
    "Universal",
    "Etc/Universal",
];

/// A time zone: the offset from UTC at any instant.
#[derive(Debug, Clone)]
pub struct Zone {
    name: String,
    /// Instants (unix seconds, ascending) at which the offset changes.
    transitions: Vec<i64>,
    /// The local time type in effect from each transition on.
    after: Vec<u8>,
    /// Local time types; the first one applies before the first transition.
    types: Vec<LocalType>,
    /// How the clocks change after the last transition.
    rule: Option<Rule>,
}

#[derive(Debug, Clone)]
struct LocalType {
    /// Seconds east of UTC.
    offset: i32,
    abbr: String,
}

/// A POSIX TZ rule: standard time, and maybe summer time with the days it
/// starts and ends.
#[derive(Debug, Clone)]
struct Rule {
    std: LocalType,
    dst: Option<(LocalType, Change, Change)>,
}

/// When in a year the clocks change.
#[derive(Debug, Clone, Copy)]
struct Change {
    day: Day,
    /// Local time of day in seconds, as the clock before the change shows
    /// it. May be negative or past 24 hours (RFC 8536 allows -167..167 h).
    time: i32,
}

#[derive(Debug, Clone, Copy)]
enum Day {
    /// `Jn`: day 1-365, February 29 never counted.
    Julian(u16),
    /// `n`: day 0-365, February 29 counted in leap years.
    Ordinal(u16),
    /// `Mm.w.d`: weekday `d` (0 = Sunday) of week `w` (5 = the last) of month `m`.
    Weekday { month: u8, week: u8, weekday: u8 },
}

impl Day {
    /// The day in `year`, as days since 1970-01-01.
    fn in_year(self, year: i32) -> i64 {
        let jan1 = days_from_civil(year, 1, 1);
        match self {
            Day::Julian(n) => {
                let leap = days_in_month(year, 2) == 29;
                jan1 + i64::from(n) - 1 + i64::from(leap && n >= 60)
            }
            Day::Ordinal(n) => jan1 + i64::from(n),
            Day::Weekday {
                month,
                week,
                weekday,
            } => {
                let month = u32::from(month);
                let first = days_from_civil(year, month, 1);
                let first_weekday = (first + 4).rem_euclid(7);
                let mut day = first
                    + (i64::from(weekday) - first_weekday).rem_euclid(7)
                    + 7 * (i64::from(week) - 1);
                let last = first + i64::from(days_in_month(year, month)) - 1;
                while day > last {
                    day -= 7;
                }
                day
            }
        }
    }
}

impl Change {
    /// The instant of the change in `year`, when the clock before it runs at
    /// `offset`.
    fn instant(self, year: i32, offset: i32) -> i64 {
        self.day.in_year(year) * 86_400 + i64::from(self.time) - i64::from(offset)
    }
}

impl Rule {
    fn at(&self, unix: i64) -> &LocalType {
        let Some((dst, start, end)) = &self.dst else {
            return &self.std;
        };
        // Changes may fall into the neighbouring years (a negative or a
        // 25-hour time), so the summers of three years are looked at.
        let year = at_offset(unix, self.std.offset).year;
        for y in year - 1..=year + 1 {
            let from = start.instant(y, self.std.offset);
            let mut to = end.instant(y, dst.offset);
            if to <= from {
                // Southern hemisphere: summer runs into the next year.
                to = end.instant(y + 1, dst.offset);
            }
            if (from..to).contains(&unix) {
                return dst;
            }
        }
        &self.std
    }
}

/// Reads a POSIX TZ rule.
struct Posix<'a> {
    text: &'a [u8],
    at: usize,
}

impl Posix<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        let found = self.peek() == Some(c);
        if found {
            self.at += 1;
        }
        found
    }

    /// `EST` or `<+0330>`.
    fn name(&mut self) -> Result<String, String> {
        let start = self.at;
        if self.eat(b'<') {
            while self
                .peek()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'-')
            {
                self.at += 1;
            }
            let name = &self.text[start + 1..self.at];
            if !self.eat(b'>') || name.is_empty() {
                return Err("a quoted zone name is not closed with '>'".into());
            }
            return Ok(String::from_utf8_lossy(name).into_owned());
        }
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.at += 1;
        }
        if self.at - start < 3 {
            return Err("a zone name has at least 3 letters".into());
        }
        Ok(String::from_utf8_lossy(&self.text[start..self.at]).into_owned())
    }

    fn number(&mut self, max: u32) -> Result<u32, String> {
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        let digits = std::str::from_utf8(&self.text[start..self.at]).unwrap_or("");
        match digits.parse::<u32>() {
            Ok(n) if n <= max && digits.len() <= 3 => Ok(n),
            _ => Err(format!("expected a number up to {max}")),
        }
    }

    /// `[+-]hh[:mm[:ss]]` in seconds.
    fn duration(&mut self, max_hours: u32) -> Result<i32, String> {
        let negative = self.eat(b'-');
        if !negative {
            self.eat(b'+');
        }
        let mut secs = self.number(max_hours)? * 3600;
        if self.eat(b':') {
            secs += self.number(59)? * 60;
            if self.eat(b':') {
                secs += self.number(59)?;
            }
        }
        let secs = secs as i32;
        Ok(if negative { -secs } else { secs })
    }

    /// An offset as POSIX writes it (hours west of UTC), as seconds east.
    fn offset(&mut self) -> Result<i32, String> {
        Ok(-self.duration(24)?)
    }

    fn change(&mut self) -> Result<Change, String> {
        let day = if self.eat(b'J') {
            match self.number(365)? {
                0 => return Err("a J day is 1-365".into()),
                n => Day::Julian(n as u16),
            }
        } else if self.eat(b'M') {
            let month = self.number(12)?;
            let week = if self.eat(b'.') { self.number(5)? } else { 0 };
            let weekday = if self.eat(b'.') { self.number(6)? } else { 7 };
            if month == 0 || week == 0 || weekday > 6 {
                return Err("a month rule is Mm.w.d (m 1-12, w 1-5, d 0-6)".into());
            }
            Day::Weekday {
                month: month as u8,
                week: week as u8,
                weekday: weekday as u8,
            }
        } else {
            Day::Ordinal(self.number(365)? as u16)
        };
        let time = if self.eat(b'/') {
            self.duration(167)?
        } else {
            2 * 3600
        };
        Ok(Change { day, time })
    }

    fn rule(&mut self) -> Result<Rule, String> {
        let std = LocalType {
            abbr: self.name()?,
            offset: self.offset()?,
        };
        if self.peek().is_none() {
            return Ok(Rule { std, dst: None });
        }
        let abbr = self.name()?;
        let offset = match self.peek() {
            Some(b'+' | b'-' | b'0'..=b'9') => self.offset()?,
            _ => std.offset + 3600,
        };
        let dst = LocalType { abbr, offset };
        let (start, end) = if self.eat(b',') {
            let start = self.change()?;
            if !self.eat(b',') {
                return Err("expected ',' and the day summer time ends".into());
            }
            (start, self.change()?)
        } else {
            // No dates given: the United States rules, as glibc assumes.
            let us = |week, month| Change {
                day: Day::Weekday {
                    month,
                    week,
                    weekday: 0,
                },
                time: 2 * 3600,
            };
            (us(2, 3), us(1, 11))
        };
        Ok(Rule {
            std,
            dst: Some((dst, start, end)),
        })
    }
}

fn parse_rule(text: &str) -> Result<Rule, String> {
    let mut p = Posix {
        text: text.as_bytes(),
        at: 0,
    };
    let rule = p
        .rule()
        .map_err(|why| format!("'{text}' is not a POSIX TZ rule: {why}"))?;
    if p.at != text.len() {
        return Err(format!(
            "'{text}' is not a POSIX TZ rule: unexpected '{}'",
            String::from_utf8_lossy(&p.text[p.at..])
        ));
    }
    Ok(rule)
}

/// Reads the big-endian integers of a TZif file.
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.data.len());
        let end = end.ok_or("the file is cut short")?;
        let bytes = &self.data[self.at..end];
        self.at = end;
        Ok(bytes)
    }

    fn int(&mut self, size: usize) -> Result<i64, String> {
        let b = self.take(size)?;
        Ok(match size {
            4 => i64::from(i32::from_be_bytes([b[0], b[1], b[2], b[3]])),
            _ => i64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
        })
    }

    /// A header: the version byte and the six counts (UT/local indicators,
    /// standard/wall indicators, leap seconds, transitions, types, name bytes).
    fn header(&mut self) -> Result<(u8, [usize; 6]), String> {
        let head = self.take(44)?;
        if &head[..4] != b"TZif" {
            return Err("no TZif magic".into());
        }
        let mut counts = [0; 6];
        for (i, count) in counts.iter_mut().enumerate() {
            let at = 20 + 4 * i;
            *count =
                u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]) as usize;
        }
        Ok((head[4], counts))
    }
}

type Tzif = (Vec<i64>, Vec<u8>, Vec<LocalType>, Option<Rule>);

fn read_tzif(data: &[u8]) -> Result<Tzif, String> {
    let mut r = Reader { data, at: 0 };
    let (version, mut counts) = r.header()?;
    let mut time_size = 4;
    if version >= b'2' {
        // Skip the 32-bit block: the 64-bit one after it says the same and more.
        let [isut, isstd, leap, time, typ, chars] = counts;
        let len = time
            .saturating_mul(5)
            .saturating_add(typ.saturating_mul(6))
            .saturating_add(chars)
            .saturating_add(leap.saturating_mul(8))
            .saturating_add(isstd)
            .saturating_add(isut);
        r.take(len)?;
        counts = r.header()?.1;
        time_size = 8;
    }
    let [isut, isstd, leap, time, typ, chars] = counts;
    if typ == 0 || typ > 256 {
        return Err(format!("{typ} local time types"));
    }
    if time > data.len() {
        return Err("the file is cut short".into());
    }
    let mut transitions = Vec::with_capacity(time);
    for _ in 0..time {
        transitions.push(r.int(time_size)?);
    }
    if transitions.windows(2).any(|w| w[0] >= w[1]) {
        return Err("transitions are out of order".into());
    }
    let after = r.take(time)?.to_vec();
    if after.iter().any(|&i| usize::from(i) >= typ) {
        return Err("a transition names a missing local time type".into());
    }
    let mut raw = Vec::with_capacity(typ);
    for _ in 0..typ {
        let offset = r.int(4)?;
        let flags = r.take(2)?;
        if offset == i64::from(i32::MIN) {
            return Err("an offset of -2^31".into());
        }
        raw.push((offset as i32, usize::from(flags[1])));
    }
    let names = r.take(chars)?;
    let mut types = Vec::with_capacity(typ);
    for (offset, at) in raw {
        let tail = names.get(at..).ok_or("an abbreviation outside the names")?;
        let len = tail.iter().position(|&c| c == 0).unwrap_or(tail.len());
        types.push(LocalType {
            offset,
            abbr: String::from_utf8_lossy(&tail[..len]).into_owned(),
        });
    }
    let rest = leap
        .saturating_mul(time_size + 4)
        .saturating_add(isstd)
        .saturating_add(isut);
    r.take(rest)?;
    let mut rule = None;
    if version >= b'2' {
        let tail = &data[r.at..];
        if tail.first() != Some(&b'\n') {
            return Err("no footer".into());
        }
        let len = tail[1..]
            .iter()
            .position(|&c| c == b'\n')
            .ok_or("the footer is not closed")?;
        let footer =
            std::str::from_utf8(&tail[1..1 + len]).map_err(|_| "the footer is not text")?;
        if !footer.is_empty() {
            rule = Some(parse_rule(footer)?);
        }
    }
    Ok((transitions, after, types, rule))
}

pub(crate) fn zoneinfo_dir() -> PathBuf {
    std::env::var_os("TZDIR")
        .filter(|d| !d.is_empty())
        .map_or_else(|| PathBuf::from(ZONEINFO), PathBuf::from)
}

/// `Europe/Moscow`: relative, no `..`, only the characters zone names use.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/_+-.".contains(&c))
        && name
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// The zone name in a path such as `/usr/share/zoneinfo/Europe/Moscow`.
fn name_from_path(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    let (_, name) = text.rsplit_once("zoneinfo/")?;
    valid_name(name).then(|| name.to_string())
}

impl Zone {
    pub fn utc() -> Zone {
        Zone {
            name: "UTC".into(),
            transitions: Vec::new(),
            after: Vec::new(),
            types: vec![LocalType {
                offset: 0,
                abbr: "UTC".into(),
            }],
            rule: None,
        }
    }

    /// A zone from the system time zone database, like `Europe/Moscow`.
    pub fn named(name: &str) -> Result<Zone, String> {
        if !valid_name(name) {
            return Err(format!(
                "'{name}' is not a time zone name (like Europe/Moscow)"
            ));
        }
        let dir = zoneinfo_dir();
        let path = dir.join(name);
        match std::fs::read(&path) {
            Ok(data) => Zone::from_tzif(name, &data),
            Err(_) if UTC_NAMES.contains(&name) => Ok(Zone {
                name: name.to_string(),
                ..Zone::utc()
            }),
            Err(_) if !dir.is_dir() => Err(format!(
                "the system time zone database is missing ({} not found), so time zone '{name}' is unknown",
                dir.display()
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound || path.is_dir() => {
                Err(format!("unknown time zone '{name}'"))
            }
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        }
    }

    /// A zone given by a POSIX TZ rule alone, like `MSK-3` or
    /// `EST5EDT,M3.2.0,M11.1.0`.
    pub fn posix(rule: &str) -> Result<Zone, String> {
        let parsed = parse_rule(rule)?;
        Ok(Zone {
            name: rule.to_string(),
            transitions: Vec::new(),
            after: Vec::new(),
            types: vec![parsed.std.clone()],
            rule: Some(parsed),
        })
    }

    /// A zone read from the contents of a TZif file.
    pub fn from_tzif(name: &str, data: &[u8]) -> Result<Zone, String> {
        let (transitions, after, types, rule) =
            read_tzif(data).map_err(|why| format!("time zone file {name} is unreadable: {why}"))?;
        Ok(Zone {
            name: name.to_string(),
            transitions,
            after,
            types,
            rule,
        })
    }

    /// The server's zone, from `TZ` (a zone name, a path or a POSIX rule)
    /// or `/etc/localtime`; UTC when neither works, with a warning saying why.
    pub fn local() -> (Zone, Option<String>) {
        match std::env::var("TZ") {
            Ok(tz) => Zone::from_tz(&tz),
            Err(_) => Zone::from_etc_localtime(),
        }
    }

    /// A zone from a `TZ` value: `:Europe/Moscow`, `Europe/Moscow`, a path
    /// to a TZif file, or a POSIX rule. Empty means UTC, as in glibc.
    fn from_tz(tz: &str) -> (Zone, Option<String>) {
        let using_utc = |why: String| (Zone::utc(), Some(format!("TZ={tz}: {why}; using UTC")));
        if tz.is_empty() {
            return (Zone::utc(), None);
        }
        let spec = tz.strip_prefix(':').unwrap_or(tz);
        if spec.starts_with('/') {
            let path = Path::new(spec);
            let name = name_from_path(path).unwrap_or_else(|| spec.to_string());
            return match std::fs::read(path) {
                Ok(data) => match Zone::from_tzif(&name, &data) {
                    Ok(zone) => (zone, None),
                    Err(e) => using_utc(e),
                },
                Err(e) => using_utc(format!("cannot read {spec}: {e}")),
            };
        }
        let named = Zone::named(spec);
        if let Ok(zone) = named {
            return (zone, None);
        }
        if !tz.starts_with(':')
            && let Ok(zone) = Zone::posix(spec)
        {
            return (zone, None);
        }
        let why = match named {
            Err(e) if spec.contains('/') => e,
            _ => "neither a known time zone nor a POSIX TZ rule".into(),
        };
        using_utc(why)
    }

    fn from_etc_localtime() -> (Zone, Option<String>) {
        let path = Path::new("/etc/localtime");
        let Ok(data) = std::fs::read(path) else {
            let why = if cfg!(windows) {
                "Windows has no /etc/localtime; using UTC (set TZ, like TZ=MSK-3, to change it)"
            } else {
                "no /etc/localtime; using UTC"
            };
            return (Zone::utc(), Some(why.into()));
        };
        let name = std::fs::read_link(path)
            .ok()
            .and_then(|target| name_from_path(&target))
            .or_else(|| {
                let text = std::fs::read_to_string("/etc/timezone").ok()?;
                let name = text.trim();
                valid_name(name).then(|| name.to_string())
            })
            .unwrap_or_else(|| "localtime".into());
        match Zone::from_tzif(&name, &data) {
            Ok(zone) => (zone, None),
            Err(e) => (Zone::utc(), Some(format!("{e}; using UTC"))),
        }
    }

    /// The zone's name: `Europe/Moscow`, a POSIX rule, or `UTC`.
    pub fn name(&self) -> &str {
        &self.name
    }

    fn local_type(&self, unix: i64) -> &LocalType {
        match (self.transitions.last(), &self.rule) {
            (Some(&last), Some(rule)) if unix >= last => rule.at(unix),
            (None, Some(rule)) => rule.at(unix),
            _ => match self.transitions.partition_point(|&t| t <= unix) {
                0 => &self.types[0],
                i => &self.types[usize::from(self.after[i - 1])],
            },
        }
    }

    /// Seconds east of UTC at `unix`.
    pub fn offset_at(&self, unix: i64) -> i32 {
        self.local_type(unix).offset
    }

    /// The abbreviation in use at `unix`, like `MSK` or `EDT`.
    pub fn abbreviation_at(&self, unix: i64) -> &str {
        &self.local_type(unix).abbr
    }

    /// `unix` seconds as a calendar in this zone shows them.
    pub fn civil(&self, unix: i64) -> Civil {
        at_offset(unix, self.offset_at(unix))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(y: i32, mo: u32, d: u32, h: i64, mi: i64) -> i64 {
        days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60
    }

    /// Zone files are only on Unix systems with tzdata; elsewhere the tests
    /// that need them pass without checking anything.
    fn system_zone(name: &str) -> Option<Zone> {
        if !zoneinfo_dir().join("Europe/Moscow").is_file() {
            eprintln!("no system time zone database; skipping {name}");
            return None;
        }
        Some(Zone::named(name).unwrap())
    }

    /// Checks the offset just before and at a change.
    fn assert_change(zone: &Zone, at: i64, before: i32, after: i32) {
        assert_eq!(
            zone.offset_at(at - 1),
            before,
            "{} before {at}",
            zone.name()
        );
        assert_eq!(zone.offset_at(at), after, "{} at {at}", zone.name());
    }

    #[test]
    fn posix_rules() {
        let msk = Zone::posix("MSK-3").unwrap();
        assert_eq!(msk.offset_at(utc(2100, 7, 1, 0, 0)), 3 * 3600);
        assert_eq!(msk.abbreviation_at(0), "MSK");

        let ny = Zone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
        // 2025-03-09 02:00 EST and 2025-11-02 02:00 EDT.
        assert_change(&ny, utc(2025, 3, 9, 7, 0), -5 * 3600, -4 * 3600);
        assert_change(&ny, utc(2025, 11, 2, 6, 0), -4 * 3600, -5 * 3600);
        assert_eq!(ny.abbreviation_at(utc(2025, 7, 1, 0, 0)), "EDT");
        // Without dates the US rules apply.
        let bare = Zone::posix("EST5EDT").unwrap();
        assert_change(&bare, utc(2030, 3, 10, 7, 0), -5 * 3600, -4 * 3600);

        // Lord Howe: +10:30, half an hour more in summer (southern hemisphere).
        let lh = Zone::posix("<+1030>-10:30<+11>-11,M10.1.0,M4.1.0").unwrap();
        assert_change(&lh, utc(2025, 4, 5, 15, 0), 39_600, 37_800);
        assert_change(&lh, utc(2025, 10, 4, 15, 30), 37_800, 39_600);
        assert_eq!(lh.offset_at(utc(2026, 1, 1, 0, 0)), 39_600);
        assert_eq!(lh.abbreviation_at(utc(2026, 1, 1, 0, 0)), "+11");

        // RFC 8536 examples: changes at negative times and summer all year.
        let wg = Zone::posix("<-03>3<-02>,M3.5.0/-2,M10.5.0/-1").unwrap();
        assert_change(&wg, utc(2025, 3, 30, 1, 0), -3 * 3600, -2 * 3600);
        assert_change(&wg, utc(2025, 10, 26, 1, 0), -2 * 3600, -3 * 3600);
        let always = Zone::posix("EST5EDT,0/0,J365/25").unwrap();
        for t in [
            utc(2025, 1, 1, 0, 0),
            utc(2025, 1, 1, 5, 0),
            utc(2025, 6, 1, 0, 0),
        ] {
            assert_eq!(always.offset_at(t), -4 * 3600, "{t}");
        }
        for t in [utc(2025, 12, 31, 23, 0), utc(2026, 1, 1, 4, 59)] {
            assert_eq!(always.offset_at(t), -4 * 3600, "{t}");
        }

        // J60 is always March 1; n59 is February 29 in a leap year.
        let j = Zone::posix("AAA0BBB,J60/0,J300/0").unwrap();
        assert_change(&j, utc(2024, 3, 1, 0, 0), 0, 3600);
        let n = Zone::posix("AAA0BBB,59/0,300/0").unwrap();
        assert_change(&n, utc(2024, 2, 29, 0, 0), 0, 3600);
        assert_change(&n, utc(2025, 3, 1, 0, 0), 0, 3600);
        // A time past 24 hours moves the change into the next day.
        let late = Zone::posix("AAA0BBB,M3.5.0/26,M10.5.0/1:30").unwrap();
        assert_change(&late, utc(2025, 3, 31, 2, 0), 0, 3600);
        assert_change(&late, utc(2025, 10, 26, 0, 30), 3600, 0);

        for bad in [
            "",
            "M",
            "MSK",
            "MSK-3x",
            "<+03-3",
            "EST5EDT,M3.2.0",
            "EST5EDT,M13.1.0,M1.1.0",
            "EST5EDT,J0,J1",
            "EST99",
        ] {
            assert!(Zone::posix(bad).is_err(), "{bad}");
        }
    }

    /// A TZif v2 file by hand: a zone at +1 h that has summer time (+2 h)
    /// from 2000-03-26 01:00 UTC to 2000-10-29 01:00 UTC, then a footer.
    fn tzif(footer: &str) -> Vec<u8> {
        let header = |time: u32, typ: u32, chars: u32| {
            let mut h = b"TZif2".to_vec();
            h.resize(20, 0);
            for count in [0, 0, 0, time, typ, chars] {
                h.extend_from_slice(&u32::to_be_bytes(count));
            }
            h
        };
        let types: [(i32, u8, u8); 2] = [(3600, 0, 0), (7200, 1, 4)];
        let names = b"CET\0CEST\0";
        let times = [utc(2000, 3, 26, 1, 0), utc(2000, 10, 29, 1, 0)];
        let mut data = header(2, 2, names.len() as u32);
        for t in times {
            data.extend_from_slice(&(t as i32).to_be_bytes());
        }
        data.extend_from_slice(&[1, 0]);
        for (offset, dst, name) in types {
            data.extend_from_slice(&offset.to_be_bytes());
            data.extend_from_slice(&[dst, name]);
        }
        data.extend_from_slice(names);
        data.extend(header(2, 2, names.len() as u32));
        for t in times {
            data.extend_from_slice(&t.to_be_bytes());
        }
        data.extend_from_slice(&[1, 0]);
        for (offset, dst, name) in types {
            data.extend_from_slice(&offset.to_be_bytes());
            data.extend_from_slice(&[dst, name]);
        }
        data.extend_from_slice(names);
        data.extend(format!("\n{footer}\n").bytes());
        data
    }

    #[test]
    fn tzif_files() {
        let zone = Zone::from_tzif("Test/Zone", &tzif("CET-1CEST,M3.5.0,M10.5.0/3")).unwrap();
        assert_eq!(zone.name(), "Test/Zone");
        assert_eq!(zone.offset_at(utc(1990, 6, 1, 0, 0)), 3600);
        assert_change(&zone, utc(2000, 3, 26, 1, 0), 3600, 7200);
        assert_eq!(zone.abbreviation_at(utc(2000, 7, 1, 0, 0)), "CEST");
        // After the last transition the footer rule takes over.
        assert_change(&zone, utc(2000, 10, 29, 1, 0), 7200, 3600);
        assert_change(&zone, utc(2100, 3, 28, 1, 0), 3600, 7200);
        assert_change(&zone, utc(2100, 10, 31, 1, 0), 7200, 3600);
        // Without a footer the last type stays.
        let plain = Zone::from_tzif("Plain", &tzif("")).unwrap();
        assert_eq!(plain.offset_at(utc(2100, 7, 1, 0, 0)), 3600);

        let good = tzif("CET-1CEST,M3.5.0,M10.5.0/3");
        for (cut, why) in [
            (3, "cut short"),
            (60, "cut short"),
            (good.len() - 1, "footer"),
        ] {
            let err = Zone::from_tzif("Bad", &good[..cut]).unwrap_err();
            assert!(err.contains(why), "{cut}: {err}");
        }
        let mut bad = good.clone();
        bad[0] = b'X';
        assert!(Zone::from_tzif("Bad", &bad).unwrap_err().contains("magic"));
        let err = Zone::from_tzif("Bad", &tzif("CET-1CEST,M3")).unwrap_err();
        assert!(err.contains("POSIX"), "{err}");
    }

    #[test]
    fn names_and_tz_values() {
        for bad in [
            "",
            "/etc/passwd",
            "../etc/passwd",
            "Europe/../../x",
            "Europe//Moscow",
            "a b",
            "Europe/",
        ] {
            let err = Zone::named(bad).unwrap_err();
            assert!(err.contains("not a time zone name"), "{bad}: {err}");
        }
        assert_eq!(Zone::named("UTC").unwrap().offset_at(0), 0);
        assert_eq!(Zone::named("Etc/UTC").unwrap().name(), "Etc/UTC");

        assert_eq!(Zone::from_tz("").0.name(), "UTC");
        let (zone, warning) = Zone::from_tz("MSK-3");
        assert_eq!((zone.offset_at(0), warning), (3 * 3600, None));
        let (zone, warning) = Zone::from_tz("Not/A_Zone");
        assert_eq!(zone.name(), "UTC");
        assert!(warning.unwrap().contains("using UTC"));
        let (_, warning) = Zone::from_tz("no rule here");
        assert!(warning.unwrap().contains("POSIX"));

        let dir = zoneinfo_dir();
        if !dir.is_dir() {
            let err = Zone::named("Europe/Moscow").unwrap_err();
            assert!(err.contains("time zone database is missing"), "{err}");
            return;
        }
        assert!(
            Zone::named("Not/A_Zone")
                .unwrap_err()
                .contains("unknown time zone")
        );
        assert!(Zone::named("Europe").is_err());
        let path = format!("{}/Europe/Moscow", dir.display());
        let mut values = vec![":Europe/Moscow", "Europe/Moscow"];
        if path.starts_with('/') {
            values.push(&path);
        }
        for tz in values {
            let (zone, warning) = Zone::from_tz(tz);
            assert_eq!(warning, None, "{tz}");
            assert_eq!(zone.name(), "Europe/Moscow", "{tz}");
            assert_eq!(zone.offset_at(utc(2020, 1, 1, 0, 0)), 3 * 3600, "{tz}");
        }
    }

    #[test]
    fn moscow() {
        let Some(msk) = system_zone("Europe/Moscow") else {
            return;
        };
        // Summer time until 2010, then +4 all year from 2011-03-27.
        assert_eq!(msk.offset_at(utc(2010, 7, 1, 0, 0)), 4 * 3600);
        assert_eq!(msk.offset_at(utc(2010, 12, 1, 0, 0)), 3 * 3600);
        assert_change(&msk, utc(2011, 3, 26, 23, 0), 3 * 3600, 4 * 3600);
        assert_eq!(msk.offset_at(utc(2012, 1, 1, 0, 0)), 4 * 3600);
        assert_eq!(msk.offset_at(utc(2013, 7, 1, 0, 0)), 4 * 3600);
        // Back to +3 for good on 2014-10-26 at 02:00 local.
        assert_change(&msk, utc(2014, 10, 25, 22, 0), 4 * 3600, 3 * 3600);
        assert_eq!(msk.offset_at(utc(2025, 7, 1, 0, 0)), 3 * 3600);
        assert_eq!(msk.offset_at(utc(2100, 7, 1, 0, 0)), 3 * 3600);
        assert_eq!(msk.abbreviation_at(utc(2025, 1, 1, 0, 0)), "MSK");
        let c = msk.civil(utc(2026, 12, 27, 21, 30));
        assert_eq!((c.day, c.hour, c.minute, c.weekday), (28, 0, 30, 1));
    }

    #[test]
    fn new_york() {
        let Some(ny) = system_zone("America/New_York") else {
            return;
        };
        assert_change(&ny, utc(2025, 3, 9, 7, 0), -5 * 3600, -4 * 3600);
        assert_change(&ny, utc(2025, 11, 2, 6, 0), -4 * 3600, -5 * 3600);
        assert_change(&ny, utc(2007, 3, 11, 7, 0), -5 * 3600, -4 * 3600);
        // Before 2007 summer time started in April.
        assert_change(&ny, utc(2006, 4, 2, 7, 0), -5 * 3600, -4 * 3600);
        // 2100 is past every transition in the file: the footer decides.
        assert_change(&ny, utc(2100, 3, 14, 7, 0), -5 * 3600, -4 * 3600);
        assert_change(&ny, utc(2100, 11, 7, 6, 0), -4 * 3600, -5 * 3600);
        assert_eq!(ny.abbreviation_at(utc(2100, 7, 1, 0, 0)), "EDT");
    }

    #[test]
    fn berlin() {
        let Some(berlin) = system_zone("Europe/Berlin") else {
            return;
        };
        assert_change(&berlin, utc(2025, 3, 30, 1, 0), 3600, 7200);
        assert_change(&berlin, utc(2025, 10, 26, 1, 0), 7200, 3600);
        assert_change(&berlin, utc(2100, 3, 28, 1, 0), 3600, 7200);
        assert_change(&berlin, utc(2100, 10, 31, 1, 0), 7200, 3600);
        assert_eq!(berlin.abbreviation_at(utc(2025, 7, 1, 0, 0)), "CEST");
    }

    #[test]
    fn lord_howe() {
        let Some(lh) = system_zone("Australia/Lord_Howe") else {
            return;
        };
        assert_change(&lh, utc(2025, 4, 5, 15, 0), 39_600, 37_800);
        assert_change(&lh, utc(2025, 10, 4, 15, 30), 37_800, 39_600);
        assert_eq!(lh.offset_at(utc(2100, 1, 1, 0, 0)), 39_600);
        assert_eq!(lh.offset_at(utc(2100, 7, 1, 0, 0)), 37_800);
        // At 02:00 the clock reads 02:30.
        let c = lh.civil(utc(2025, 10, 4, 15, 30));
        assert_eq!((c.day, c.hour, c.minute), (5, 2, 30));
    }
}
