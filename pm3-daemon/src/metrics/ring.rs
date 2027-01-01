//! The on-disk format of metrics: one file per process copy (and one for the
//! server), holding up to four tiers of points.
//!
//! `~/.pm3/processes/NAME/metrics.pm3m`, `~/.pm3/server/metrics.pm3m`.
//!
//! Layout v2, little endian:
//!
//! ```text
//! header   64 bytes   b"PM3M", version (2), tier count, 2 reserved,
//!                     then per tier: step seconds (u32), slots (u32); zeros
//! tier 0   slots x row
//! tier 1   slots x row
//! ...
//! row, step 1     10 bytes   ts u32, cpu_x10 u16, mem_kib u32
//! row, step > 1   18 bytes   ts u32, cpu_avg u16, cpu_max u16,
//!                            mem_avg u32, mem_max u32, n u16
//! ```
//!
//! A point covers `step` seconds from `ts` (a multiple of the step, unix
//! seconds, UTC). It goes to slot `ts / step % slots` and is valid while that
//! slot's `ts` is `ts`, so old points are overwritten in place and a file never
//! grows past its size (sparse until filled). `n` is how many one-second
//! samples the point holds: fewer than `step` when the process ran only part
//! of it. CPU is percent x 10, memory KiB.
//!
//! Rows rather than columns: the seconds of one writeback (~30 s) fall into
//! one page. The coarse tiers are written when their point ends; the point in
//! progress lives in memory, is written at shutdown, and is rebuilt from the
//! finer tier when the daemon starts again (also after a crash).
//!
//! v1 (pm3 0.3 to 0.8.0) was 86 400 one-second slots in three columns; such a
//! file, or one with other tiers, is rebuilt into the new layout by
//! [`TieredFile::rebuild`] without losing what the new tiers can hold.
//!
//! This file has no dependencies on the rest of the daemon, so
//! `benches/metrics-store` measures exactly this code.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

/// One sample, taken once a second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MetricsPoint {
    pub ts: i64,
    pub cpu_x10: u16,
    pub mem_kib: u32,
}

/// One point of a tier: the samples of `step` seconds from `ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bucket {
    pub ts: i64,
    pub cpu_avg: u16,
    pub cpu_max: u16,
    pub mem_avg: u32,
    pub mem_max: u32,
    /// One-second samples in it.
    pub n: u32,
}

impl Bucket {
    pub fn sample(p: &MetricsPoint) -> Self {
        Self {
            ts: p.ts,
            cpu_avg: p.cpu_x10,
            cpu_max: p.cpu_x10,
            mem_avg: p.mem_kib,
            mem_max: p.mem_kib,
            n: 1,
        }
    }
}

/// A tier: points of `step` seconds, `slots` of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tier {
    pub step: u32,
    pub slots: u32,
}

impl Tier {
    /// Seconds of history.
    pub const fn keep(&self) -> u64 {
        self.step as u64 * self.slots as u64
    }

    const fn row(&self) -> u64 {
        if self.step == 1 { 10 } else { 18 }
    }

    /// Bytes this tier takes in the file.
    pub const fn bytes(&self) -> u64 {
        self.slots as u64 * self.row()
    }
}

pub const MAX_TIERS: usize = 4;
/// `n` is a u16.
pub const MAX_STEP: u32 = 43_200;
/// 400 days of seconds.
pub const MAX_SLOTS: u32 = 34_560_000;

const MAGIC: &[u8; 4] = b"PM3M";
const VERSION: u8 = 2;
const HEADER_LEN: u64 = 64;
pub const FILE_NAME: &str = "metrics.pm3m";

/// Rows read at once when a range is scanned.
const CHUNK: u64 = 65_536;

/// The file size for these tiers.
pub fn file_len(tiers: &[Tier]) -> u64 {
    HEADER_LEN + tiers.iter().map(Tier::bytes).sum::<u64>()
}

/// The point in progress of a coarse tier.
#[derive(Debug, Clone, Copy, Default)]
struct Acc {
    start: i64,
    cpu_sum: u64,
    cpu_max: u16,
    mem_sum: u64,
    mem_max: u32,
    n: u32,
}

impl Acc {
    fn at(start: i64) -> Self {
        Self {
            start,
            ..Self::default()
        }
    }

    fn add(&mut self, b: &Bucket) {
        if b.n == 0 {
            return;
        }
        self.cpu_sum += b.cpu_avg as u64 * b.n as u64;
        self.mem_sum += b.mem_avg as u64 * b.n as u64;
        self.cpu_max = self.cpu_max.max(b.cpu_max);
        self.mem_max = self.mem_max.max(b.mem_max);
        self.n += b.n;
    }

    fn bucket(&self) -> Option<Bucket> {
        if self.n == 0 {
            return None;
        }
        let n = self.n as u64;
        Some(Bucket {
            ts: self.start,
            cpu_avg: ((self.cpu_sum + n / 2) / n) as u16,
            cpu_max: self.cpu_max,
            mem_avg: ((self.mem_sum + n / 2) / n) as u32,
            mem_max: self.mem_max,
            n: self.n,
        })
    }
}

/// Groups points, oldest first, into points of `step` seconds.
pub fn regroup(points: impl IntoIterator<Item = Bucket>, step: u32) -> Vec<Bucket> {
    let step = step.max(1) as i64;
    let mut out = Vec::new();
    let mut acc: Option<Acc> = None;
    for b in points {
        let start = b.ts.div_euclid(step) * step;
        match &mut acc {
            Some(a) if a.start == start => a.add(&b),
            _ => {
                if let Some(done) = acc.and_then(|a| a.bucket()) {
                    out.push(done);
                }
                let mut a = Acc::at(start);
                a.add(&b);
                acc = Some(a);
            }
        }
    }
    if let Some(done) = acc.and_then(|a| a.bucket()) {
        out.push(done);
    }
    out
}

#[cfg(unix)]
fn write_at(file: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, buf, offset)
}

#[cfg(windows)]
fn write_at(file: &File, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
    while !buf.is_empty() {
        let n = std::os::windows::fs::FileExt::seek_write(file, buf, offset)?;
        buf = &buf[n..];
        offset += n as u64;
    }
    Ok(())
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
}

#[cfg(windows)]
fn read_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !buf.is_empty() {
        let n = std::os::windows::fs::FileExt::seek_read(file, buf, offset)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        buf = &mut buf[n..];
        offset += n as u64;
    }
    Ok(())
}

fn header(tiers: &[Tier]) -> [u8; HEADER_LEN as usize] {
    let mut h = [0u8; HEADER_LEN as usize];
    h[..4].copy_from_slice(MAGIC);
    h[4] = VERSION;
    h[5] = tiers.len() as u8;
    for (i, t) in tiers.iter().enumerate() {
        let at = 8 + i * 8;
        h[at..at + 4].copy_from_slice(&t.step.to_le_bytes());
        h[at + 4..at + 8].copy_from_slice(&t.slots.to_le_bytes());
    }
    h
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// What a file on disk holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Missing,
    /// pm3 0.3 to 0.8.0: a day of seconds in columns.
    V1,
    V2(Vec<Tier>),
    /// Not a metrics file of any version (or a cut one).
    Unknown,
}

const V1_SLOTS: u64 = 86_400;
const V1_LEN: u64 = 16 + V1_SLOTS * 10;

/// Reads the header of `path`.
pub fn inspect(path: &Path) -> io::Result<Found> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Found::Missing),
        Err(e) => return Err(e),
    };
    Ok(inspect_file(&file))
}

fn inspect_file(file: &File) -> Found {
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return Found::Unknown;
    };
    let mut h = [0u8; HEADER_LEN as usize];
    let want = (len.min(HEADER_LEN)) as usize;
    if want < 16 || read_at(file, &mut h[..want], 0).is_err() || &h[..4] != MAGIC {
        return Found::Unknown;
    }
    match h[4] {
        1 if len == V1_LEN && u32_at(&h, 8) == V1_SLOTS as u32 && u32_at(&h, 12) == 1 => Found::V1,
        VERSION if want == HEADER_LEN as usize => {
            let count = h[5] as usize;
            if count == 0 || count > MAX_TIERS {
                return Found::Unknown;
            }
            let tiers: Vec<Tier> = (0..count)
                .map(|i| Tier {
                    step: u32_at(&h, 8 + i * 8),
                    slots: u32_at(&h, 12 + i * 8),
                })
                .collect();
            let sane = tiers
                .iter()
                .all(|t| (1..=MAX_STEP).contains(&t.step) && (1..=MAX_SLOTS).contains(&t.slots));
            if sane && len == file_len(&tiers) && h == header(&tiers) {
                Found::V2(tiers)
            } else {
                Found::Unknown
            }
        }
        _ => Found::Unknown,
    }
}

/// One file, open for reading and maybe writing.
pub struct TieredFile {
    file: File,
    tiers: Vec<Tier>,
    offsets: Vec<u64>,
    /// A v1 file, read once to rebuild it.
    v1: bool,
    accs: Vec<Acc>,
    last_ts: i64,
    caught_up: bool,
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".new");
    path.with_file_name(name)
}

impl TieredFile {
    fn with(file: File, tiers: Vec<Tier>, v1: bool) -> Self {
        let mut offsets = Vec::with_capacity(tiers.len());
        let mut at = if v1 { 16 } else { HEADER_LEN };
        for t in &tiers {
            offsets.push(at);
            at += t.bytes();
        }
        let accs = vec![Acc::default(); tiers.len()];
        Self {
            file,
            tiers,
            offsets,
            v1,
            accs,
            last_ts: 0,
            caught_up: false,
        }
    }

    /// Opens the file for writing with these tiers. A file of another layout
    /// is rebuilt first ([`Self::rebuild`]); one that is not a metrics file at
    /// all is replaced by an empty one.
    pub fn open(path: &Path, tiers: &[Tier], now: i64) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        match inspect(path)? {
            Found::V2(t) if t == tiers => {}
            Found::V1 | Found::V2(_) => {
                Self::rebuild(path, tiers, now)?;
            }
            Found::Missing | Found::Unknown => {
                let file = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(path)?;
                file.set_len(0)?;
                // Sparse: only written pages take disk space.
                file.set_len(file_len(tiers))?;
                write_at(&file, &header(tiers), 0)?;
            }
        }
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        Ok(Self::with(file, tiers.to_vec(), false))
    }

    /// Opens an existing file for reading; `None` if there is none (yet), or
    /// it has another layout.
    pub fn open_existing(path: &Path, tiers: &[Tier]) -> io::Result<Option<Self>> {
        let file = match File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        match inspect_file(&file) {
            Found::V2(t) if t == tiers => Ok(Some(Self::with(file, t, false))),
            _ => Ok(None),
        }
    }

    /// Opens a file of any known layout for reading.
    fn open_any(path: &Path) -> io::Result<Option<Self>> {
        let file = File::open(path)?;
        Ok(match inspect_file(&file) {
            Found::V1 => Some(Self::with(
                file,
                vec![Tier {
                    step: 1,
                    slots: V1_SLOTS as u32,
                }],
                true,
            )),
            Found::V2(t) => Some(Self::with(file, t, false)),
            _ => None,
        })
    }

    /// Writes the file of `path` anew with `tiers`, keeping every point the
    /// new tiers can hold: each new tier takes the points of the old tiers
    /// regrouped to its step, the finest old tier first; a point of a coarser
    /// old tier stays one point. Each old point counts by its own time, not
    /// by `now`: a process stopped a week ago keeps its last day in the
    /// coarser tiers. Points older than a new tier keeps are dropped. The
    /// new file replaces the old one only once it is complete.
    /// Returns the points written.
    pub fn rebuild(path: &Path, tiers: &[Tier], now: i64) -> io::Result<u64> {
        let tmp = temp_path(path);
        let _ = std::fs::remove_file(&tmp);
        let Some(old) = Self::open_any(path)? else {
            return Ok(0);
        };
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        file.set_len(file_len(tiers))?;
        write_at(&file, &header(tiers), 0)?;
        let new = Self::with(file, tiers.to_vec(), false);
        let mut order: Vec<usize> = (0..old.tiers.len()).collect();
        order.sort_by_key(|&k| old.tiers[k].step);
        let mut written = 0u64;
        for (j, t) in tiers.iter().enumerate() {
            let step = t.step as i64;
            let hi = now.div_euclid(step) * step;
            let lo = hi - (t.slots as i64 - 1) * step;
            for (pass, &k) in order.iter().enumerate() {
                // A coarser old point only fills a gap; a finer one regrouped
                // wins over another made of fewer samples.
                let coarser = old.tiers[k].step > t.step;
                let mut emit = |a: Acc| -> io::Result<()> {
                    let Some(b) = a.bucket() else {
                        return Ok(());
                    };
                    if b.ts < lo || b.ts > hi {
                        return Ok(());
                    }
                    let keep = pass > 0
                        && match new.read_one(j, b.ts)? {
                            None => false,
                            Some(_) if coarser || t.step == 1 => true,
                            Some(have) => have.n >= b.n,
                        };
                    if !keep {
                        new.write_bucket(j, &b)?;
                        written += 1;
                    }
                    Ok(())
                };
                // Every point the old tier holds, by its own time: also one
                // older than a lap of the old tier before `now` (a process
                // stopped days ago), as long as the new tier keeps it.
                let mut accs: std::collections::BTreeMap<i64, Acc> = Default::default();
                old.for_each_stored(k, |b| {
                    let start = b.ts.div_euclid(step) * step;
                    if start >= lo && start <= hi && b.ts <= now {
                        accs.entry(start).or_insert_with(|| Acc::at(start)).add(&b);
                    }
                    Ok(())
                })?;
                for a in accs.into_values() {
                    emit(a)?;
                }
            }
        }
        new.file.sync_all()?;
        drop(new);
        drop(old);
        std::fs::rename(&tmp, path)?;
        Ok(written)
    }

    fn slot_offset(&self, i: usize, ts: i64) -> u64 {
        let t = self.tiers[i];
        let slot = (ts / t.step as i64) as u64 % t.slots as u64;
        if self.v1 {
            slot
        } else {
            self.offsets[i] + slot * t.row()
        }
    }

    fn write_bucket(&self, i: usize, b: &Bucket) -> io::Result<()> {
        let Ok(ts) = u32::try_from(b.ts) else {
            return Ok(());
        };
        let at = self.slot_offset(i, b.ts);
        if self.tiers[i].step == 1 {
            let mut row = [0u8; 10];
            row[0..4].copy_from_slice(&ts.to_le_bytes());
            row[4..6].copy_from_slice(&b.cpu_avg.to_le_bytes());
            row[6..10].copy_from_slice(&b.mem_avg.to_le_bytes());
            write_at(&self.file, &row, at)
        } else {
            let mut row = [0u8; 18];
            row[0..4].copy_from_slice(&ts.to_le_bytes());
            row[4..6].copy_from_slice(&b.cpu_avg.to_le_bytes());
            row[6..8].copy_from_slice(&b.cpu_max.to_le_bytes());
            row[8..12].copy_from_slice(&b.mem_avg.to_le_bytes());
            row[12..16].copy_from_slice(&b.mem_max.to_le_bytes());
            row[16..18].copy_from_slice(&(b.n.min(u16::MAX as u32) as u16).to_le_bytes());
            write_at(&self.file, &row, at)
        }
    }

    /// `count` slots of tier `i` from slot `first`, wrapping around, as
    /// (ts, point) with ts 0 for an empty slot.
    fn read_slots(&self, i: usize, first: u64, count: u64) -> io::Result<Vec<Bucket>> {
        let t = self.tiers[i];
        let slots = t.slots as u64;
        let head = count.min(slots - first);
        let mut out = Vec::with_capacity(count as usize);
        for (from, n) in [(first, head), (0, count - head)] {
            if n == 0 {
                continue;
            }
            if self.v1 {
                let mut ts = vec![0u8; n as usize * 4];
                let mut cpu = vec![0u8; n as usize * 2];
                let mut mem = vec![0u8; n as usize * 4];
                read_at(&self.file, &mut ts, 16 + from * 4)?;
                read_at(&self.file, &mut cpu, 16 + V1_SLOTS * 4 + from * 2)?;
                read_at(&self.file, &mut mem, 16 + V1_SLOTS * 6 + from * 4)?;
                for k in 0..n as usize {
                    let c = u16_at(&cpu, k * 2);
                    let m = u32_at(&mem, k * 4);
                    out.push(Bucket {
                        ts: u32_at(&ts, k * 4) as i64,
                        cpu_avg: c,
                        cpu_max: c,
                        mem_avg: m,
                        mem_max: m,
                        n: 1,
                    });
                }
                continue;
            }
            let row = t.row() as usize;
            let mut buf = vec![0u8; n as usize * row];
            read_at(&self.file, &mut buf, self.offsets[i] + from * t.row())?;
            for r in buf.chunks_exact(row) {
                out.push(if t.step == 1 {
                    let (c, m) = (u16_at(r, 4), u32_at(r, 6));
                    Bucket {
                        ts: u32_at(r, 0) as i64,
                        cpu_avg: c,
                        cpu_max: c,
                        mem_avg: m,
                        mem_max: m,
                        n: 1,
                    }
                } else {
                    Bucket {
                        ts: u32_at(r, 0) as i64,
                        cpu_avg: u16_at(r, 4),
                        cpu_max: u16_at(r, 6),
                        mem_avg: u32_at(r, 8),
                        mem_max: u32_at(r, 12),
                        n: u16_at(r, 16) as u32,
                    }
                });
            }
        }
        Ok(out)
    }

    fn read_one(&self, i: usize, ts: i64) -> io::Result<Option<Bucket>> {
        let t = self.tiers[i];
        let slot = (ts / t.step as i64) as u64 % t.slots as u64;
        Ok(self
            .read_slots(i, slot, 1)?
            .pop()
            .filter(|b| b.ts == ts && b.n > 0))
    }

    /// The stored points of tier `i` that overlap `[since, until]`, oldest
    /// first, read in chunks.
    fn for_each(
        &self,
        i: usize,
        since: i64,
        until: i64,
        mut f: impl FnMut(Bucket) -> io::Result<()>,
    ) -> io::Result<()> {
        let t = self.tiers[i];
        let step = t.step as i64;
        let hi = until.div_euclid(step) * step;
        let lo = since.div_euclid(step) * step;
        let lo = lo.max(hi - (t.slots as i64 - 1) * step).max(step);
        if lo > hi || hi > u32::MAX as i64 {
            return Ok(());
        }
        let total = ((hi - lo) / step + 1) as u64;
        let mut done = 0u64;
        while done < total {
            let n = (total - done).min(CHUNK);
            let first_ts = lo + done as i64 * step;
            let first = (first_ts / step) as u64 % t.slots as u64;
            for (k, b) in self.read_slots(i, first, n)?.into_iter().enumerate() {
                if b.ts == first_ts + k as i64 * step && b.n > 0 {
                    f(b)?;
                }
            }
            done += n;
        }
        Ok(())
    }

    /// Every point tier `i` holds, in slot order, whatever lap of the ring
    /// it is from: a slot holds a point when its time belongs to that slot.
    fn for_each_stored(
        &self,
        i: usize,
        mut f: impl FnMut(Bucket) -> io::Result<()>,
    ) -> io::Result<()> {
        let t = self.tiers[i];
        let (step, slots) = (t.step as i64, t.slots as u64);
        let mut first = 0u64;
        while first < slots {
            let n = (slots - first).min(CHUNK);
            for (k, b) in self.read_slots(i, first, n)?.into_iter().enumerate() {
                let ours = b.ts > 0
                    && b.ts % step == 0
                    && (b.ts / step) as u64 % slots == first + k as u64;
                if ours && b.n > 0 {
                    f(b)?;
                }
            }
            first += n;
        }
        Ok(())
    }

    /// The points of tier `i` in `[since, until]`, the one in progress
    /// included, oldest first.
    pub fn read_tier(&self, i: usize, since: i64, until: i64) -> io::Result<Vec<Bucket>> {
        let live = self.accs[i].bucket();
        let mut out = Vec::new();
        self.for_each(i, since, until, |b| {
            if live.is_none_or(|l| l.ts != b.ts) {
                out.push(b);
            }
            Ok(())
        })?;
        if let Some(l) = live
            && l.ts + self.tiers[i].step as i64 > since
            && l.ts <= until
        {
            out.push(l);
        }
        Ok(out)
    }

    /// The tier that answers a read of `[since, now]` at `step` seconds a
    /// point: the coarsest one no coarser than `step` that reaches back to
    /// `since`; else the finest that reaches back; else the one that keeps
    /// longest.
    pub fn pick_tier(tiers: &[Tier], since: i64, now: i64, step: u32) -> usize {
        let reaches = |t: &Tier| now - (t.keep() as i64) < since;
        let fit = (0..tiers.len())
            .filter(|&i| reaches(&tiers[i]) && tiers[i].step <= step.max(1))
            .max_by_key(|&i| tiers[i].step);
        let reach = || {
            (0..tiers.len())
                .filter(|&i| reaches(&tiers[i]))
                .min_by_key(|&i| tiers[i].step)
        };
        let longest = || (0..tiers.len()).max_by_key(|&i| tiers[i].keep());
        fit.or_else(reach).or_else(longest).unwrap_or(0)
    }

    /// Points of `[since, until]` at `step` seconds (at least the step of the
    /// tier that has them, and a multiple of it). Returns the step used.
    pub fn query(
        &self,
        since: i64,
        until: i64,
        step: u32,
        now: i64,
    ) -> io::Result<(u32, Vec<Bucket>)> {
        let i = Self::pick_tier(&self.tiers, since, now, step);
        let base = self.tiers[i].step;
        let step = step.max(base).div_ceil(base) * base;
        let points = self.read_tier(i, since, until)?;
        if step == base {
            return Ok((step, points));
        }
        Ok((step, regroup(points, step)))
    }

    /// Takes one sample: written to a one-second tier at once, added to the
    /// point in progress of the others, which is written when it ends.
    /// Samples not newer than the last one are dropped.
    pub fn push(&mut self, p: &MetricsPoint) -> io::Result<()> {
        if p.ts <= self.last_ts || p.ts <= 0 || p.ts > u32::MAX as i64 {
            return Ok(());
        }
        if !self.caught_up {
            self.caught_up = true;
            self.catch_up(p.ts)?;
        }
        self.last_ts = p.ts;
        let s = Bucket::sample(p);
        for i in 0..self.tiers.len() {
            let step = self.tiers[i].step as i64;
            if step == 1 {
                self.write_bucket(i, &s)?;
                continue;
            }
            let start = p.ts - p.ts % step;
            if self.accs[i].start != start {
                if let Some(done) = self.accs[i].bucket() {
                    self.write_bucket(i, &done)?;
                }
                self.accs[i] = Acc::at(start);
            }
            self.accs[i].add(&s);
        }
        Ok(())
    }

    /// Writes the points in progress as they are (at shutdown).
    pub fn flush(&self) -> io::Result<()> {
        for (i, a) in self.accs.iter().enumerate() {
            if let Some(b) = a.bucket() {
                self.write_bucket(i, &b)?;
            }
        }
        Ok(())
    }

    /// Before the first sample after opening: points of the coarse tiers that
    /// the daemon did not write (it stopped, or crashed) are made from the
    /// finer tier for the last day, and the point in progress continues from
    /// what the finer tier has of it.
    fn catch_up(&mut self, now: i64) -> io::Result<()> {
        for i in 0..self.tiers.len() {
            let step = self.tiers[i].step as i64;
            if step == 1 {
                continue;
            }
            let current = now - now % step;
            if i == 0 {
                let mut a = Acc::at(current);
                if let Some(b) = self.read_one(0, current)? {
                    a.add(&b);
                }
                self.accs[0] = a;
                continue;
            }
            let finer = i - 1;
            let from = (current - 86_400).div_euclid(step) * step;
            let finer_live = self.accs[finer].bucket();
            let until = match finer_live {
                Some(l) => l.ts - 1,
                None => now - 1,
            };
            let mut points = Vec::new();
            self.for_each(finer, from, until, |b| {
                points.push(b);
                Ok(())
            })?;
            points.extend(finer_live);
            let mut acc = Acc::at(current);
            for b in regroup(points, step as u32) {
                if b.ts == current {
                    acc.add(&b);
                } else if b.ts < current && self.read_one(i, b.ts)?.is_none() {
                    self.write_bucket(i, &b)?;
                }
            }
            self.accs[i] = acc;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file() -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "pm3-metrics-{}-{}",
                std::process::id(),
                rand::random::<u64>()
            ))
            .join(FILE_NAME)
    }

    fn p(ts: i64, cpu: u16, mem: u32) -> MetricsPoint {
        MetricsPoint {
            ts,
            cpu_x10: cpu,
            mem_kib: mem,
        }
    }

    fn b(ts: i64, cpu: (u16, u16), mem: (u32, u32), n: u32) -> Bucket {
        Bucket {
            ts,
            cpu_avg: cpu.0,
            cpu_max: cpu.1,
            mem_avg: mem.0,
            mem_max: mem.1,
            n,
        }
    }

    fn cleanup(path: &Path) {
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// The defaults: seconds for a day, minutes for 30 days, 15 minutes for 400 days.
    const T: [Tier; 3] = [
        Tier {
            step: 1,
            slots: 86_400,
        },
        Tier {
            step: 60,
            slots: 43_200,
        },
        Tier {
            step: 900,
            slots: 38_400,
        },
    ];

    /// A minute boundary that is also a 15-minute and a day boundary.
    const DAY0: i64 = 86_400 * 20_000;

    #[test]
    fn default_file_is_about_two_megabytes() {
        assert_eq!(file_len(&T), 64 + 864_000 + 777_600 + 691_200);
        let year_of_seconds = [Tier {
            step: 1,
            slots: 365 * 86_400,
        }];
        assert_eq!(file_len(&year_of_seconds), 64 + 315_360_000);
    }

    #[test]
    fn seconds_round_trip_and_gaps_are_skipped() {
        let path = temp_file();
        let now = DAY0 + 100;
        let mut f = TieredFile::open(&path, &T, now).unwrap();
        f.push(&p(now - 2, 125, 2048)).unwrap();
        f.push(&p(now, 7, 1024)).unwrap();
        let got = f.read_tier(0, now - 10, now).unwrap();
        assert_eq!(
            got,
            [
                Bucket::sample(&p(now - 2, 125, 2048)),
                Bucket::sample(&p(now, 7, 1024))
            ]
        );
        drop(f);
        let f = TieredFile::open_existing(&path, &T).unwrap().unwrap();
        assert_eq!(f.read_tier(0, now - 2, now).unwrap().len(), 2);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), file_len(&T));
        // Another layout is not read as this one.
        assert!(TieredFile::open_existing(&path, &T[..2]).unwrap().is_none());
        cleanup(&path);
    }

    #[test]
    fn coarse_points_hold_average_maximum_and_count() {
        let path = temp_file();
        let mut f = TieredFile::open(&path, &T, DAY0).unwrap();
        // 30 seconds of the first minute, then one second of the next.
        for s in 0..30 {
            f.push(&p(
                DAY0 + s,
                if s == 7 { 500 } else { 100 },
                1000 + s as u32,
            ))
            .unwrap();
        }
        // In progress: read from memory.
        let live = f.read_tier(1, DAY0, DAY0 + 59).unwrap();
        assert_eq!(live, [b(DAY0, (113, 500), (1015, 1029), 30)]);
        f.push(&p(DAY0 + 60, 10, 10)).unwrap();
        drop(f);
        let f = TieredFile::open_existing(&path, &T).unwrap().unwrap();
        assert_eq!(
            f.read_tier(1, DAY0, DAY0 + 60).unwrap(),
            [b(DAY0, (113, 500), (1015, 1029), 30)],
            "the minute in progress is not on disk"
        );
        cleanup(&path);
    }

    #[test]
    fn reads_wrap_around_and_skip_points_a_lap_old() {
        let path = temp_file();
        let mut f = TieredFile::open(&path, &T, DAY0).unwrap();
        // Slot of `base` is the last one, so a read across it wraps.
        let base = DAY0 + 86_399;
        // In the slot of base + 4, a day older.
        f.push(&p(base + 4 - 86_400, 1, 1)).unwrap();
        f.push(&p(base, 2, 2)).unwrap();
        f.push(&p(base + 1, 3, 3)).unwrap();
        assert_eq!(
            f.read_tier(0, base - 5, base + 4).unwrap(),
            [
                Bucket::sample(&p(base, 2, 2)),
                Bucket::sample(&p(base + 1, 3, 3))
            ]
        );
        cleanup(&path);
    }

    #[test]
    fn a_restart_continues_the_point_in_progress_and_fills_missed_ones() {
        let path = temp_file();
        let mut f = TieredFile::open(&path, &T, DAY0).unwrap();
        for s in 0..90 {
            f.push(&p(DAY0 + s, 100, 100)).unwrap();
        }
        // A crash: the minute from DAY0+60 and the quarter are only in memory.
        drop(f);
        let mut f = TieredFile::open(&path, &T, DAY0 + 95).unwrap();
        f.push(&p(DAY0 + 95, 300, 300)).unwrap();
        let minutes = f.read_tier(1, DAY0, DAY0 + 120).unwrap();
        assert_eq!(
            minutes,
            [
                b(DAY0, (100, 100), (100, 100), 60),
                b(DAY0 + 60, (106, 300), (106, 300), 31),
            ]
        );
        let quarter = f.read_tier(2, DAY0, DAY0 + 899).unwrap();
        assert_eq!(quarter, [b(DAY0, (102, 300), (102, 300), 91)]);
        // After a longer stop the missed minute is written from the seconds.
        drop(f);
        let mut f = TieredFile::open(&path, &T, DAY0 + 600).unwrap();
        f.push(&p(DAY0 + 600, 1, 1)).unwrap();
        let minutes = f.read_tier(1, DAY0 + 60, DAY0 + 60).unwrap();
        assert_eq!(minutes, [b(DAY0 + 60, (106, 300), (106, 300), 31)]);
        cleanup(&path);
    }

    #[test]
    fn a_clean_stop_writes_the_point_in_progress() {
        let path = temp_file();
        let tiers = [Tier {
            step: 60,
            slots: 100,
        }];
        let mut f = TieredFile::open(&path, &tiers, DAY0).unwrap();
        for s in 0..10 {
            f.push(&p(DAY0 + s, 50, 50)).unwrap();
        }
        f.flush().unwrap();
        drop(f);
        // A coarse first tier has nothing finer: it continues from its slot.
        let mut f = TieredFile::open(&path, &tiers, DAY0 + 20).unwrap();
        f.push(&p(DAY0 + 20, 150, 150)).unwrap();
        assert_eq!(
            f.read_tier(0, DAY0, DAY0).unwrap(),
            [b(DAY0, (59, 150), (59, 150), 11)]
        );
        cleanup(&path);
    }

    #[test]
    fn queries_pick_a_tier_and_regroup() {
        let now = DAY0 + 40 * 86_400;
        // A day at 7 minutes: the minutes. An hour at 1 s: the seconds.
        assert_eq!(TieredFile::pick_tier(&T, now - 86_400 + 1, now, 420), 1);
        assert_eq!(TieredFile::pick_tier(&T, now - 3600, now, 1), 0);
        // Two days at 1 s: the seconds do not reach; the minutes do.
        assert_eq!(TieredFile::pick_tier(&T, now - 2 * 86_400, now, 1), 1);
        // A year: the quarters, whatever the step.
        assert_eq!(TieredFile::pick_tier(&T, now - 365 * 86_400, now, 60), 2);
        // Further than anything keeps: the one that keeps longest.
        assert_eq!(TieredFile::pick_tier(&T, now - 900 * 86_400, now, 1), 2);

        let path = temp_file();
        let mut f = TieredFile::open(&path, &T, DAY0).unwrap();
        for s in 0..20 {
            f.push(&p(DAY0 + s, s as u16, 10)).unwrap();
        }
        let (step, got) = f.query(DAY0, DAY0 + 19, 10, DAY0 + 19).unwrap();
        assert_eq!(step, 10);
        assert_eq!(
            got,
            [
                b(DAY0, (5, 9), (10, 10), 10),
                b(DAY0 + 10, (15, 19), (10, 10), 10),
            ]
        );
        // A step that is not a multiple of the tier's is rounded up to one.
        let (step, _) = f.query(DAY0 - 2 * 86_400, DAY0, 90, DAY0).unwrap();
        assert_eq!(step, 120);
        cleanup(&path);
    }

    #[test]
    fn a_v1_file_is_rebuilt_without_losing_a_second() {
        let path = temp_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // A v1 file as pm3 0.8.0 wrote it: a day of seconds, every one set.
        let now = DAY0 + 86_399;
        let mut v1 = vec![0u8; V1_LEN as usize];
        v1[..4].copy_from_slice(MAGIC);
        v1[4] = 1;
        v1[8..12].copy_from_slice(&86_400u32.to_le_bytes());
        v1[12..16].copy_from_slice(&1u32.to_le_bytes());
        for ts in DAY0..=now {
            let slot = (ts as u64 % V1_SLOTS) as usize;
            v1[16 + slot * 4..20 + slot * 4].copy_from_slice(&(ts as u32).to_le_bytes());
            let cpu = (ts % 1000) as u16;
            let at = 16 + 86_400 * 4 + slot * 2;
            v1[at..at + 2].copy_from_slice(&cpu.to_le_bytes());
            let at = 16 + 86_400 * 6 + slot * 4;
            v1[at..at + 4].copy_from_slice(&((ts % 7) as u32 + 100).to_le_bytes());
        }
        std::fs::write(&path, &v1).unwrap();
        assert_eq!(inspect(&path).unwrap(), Found::V1);

        let f = TieredFile::open(&path, &T, now).unwrap();
        assert_eq!(inspect(&path).unwrap(), Found::V2(T.to_vec()));
        assert!(!temp_path(&path).exists());
        let seconds = f.read_tier(0, DAY0, now).unwrap();
        assert_eq!(seconds.len(), 86_400);
        assert!(
            seconds
                .iter()
                .all(|s| s.cpu_avg == (s.ts % 1000) as u16 && s.mem_avg == (s.ts % 7) as u32 + 100)
        );
        let minutes = f.read_tier(1, DAY0, now).unwrap();
        assert_eq!(minutes.len(), 1440);
        assert!(minutes.iter().all(|m| m.n == 60 && m.mem_max == 106));
        let quarters = f.read_tier(2, DAY0, now).unwrap();
        assert_eq!(quarters.len(), 96);
        assert!(quarters.iter().all(|q| q.n == 900));
        assert_eq!(quarters[0].cpu_max, 899);
        cleanup(&path);
    }

    #[test]
    fn a_v1_file_of_a_process_stopped_days_ago_keeps_its_history() {
        let path = temp_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Day 0 from its second hour, and the first hour of the day before,
        // whose slots day 0 did not overwrite (the process did not run then).
        let mut v1 = vec![0u8; V1_LEN as usize];
        v1[..4].copy_from_slice(MAGIC);
        v1[4] = 1;
        v1[8..12].copy_from_slice(&86_400u32.to_le_bytes());
        v1[12..16].copy_from_slice(&1u32.to_le_bytes());
        let day0 = (DAY0 + 3600)..DAY0 + 86_400;
        let before = (DAY0 - 86_400)..(DAY0 - 86_400 + 3600);
        for ts in day0.clone().chain(before.clone()) {
            let slot = (ts as u64 % V1_SLOTS) as usize;
            v1[16 + slot * 4..20 + slot * 4].copy_from_slice(&(ts as u32).to_le_bytes());
            let at = 16 + 86_400 * 4 + slot * 2;
            v1[at..at + 2].copy_from_slice(&7u16.to_le_bytes());
            let at = 16 + 86_400 * 6 + slot * 4;
            v1[at..at + 4].copy_from_slice(&200u32.to_le_bytes());
        }
        std::fs::write(&path, &v1).unwrap();
        // The daemon starts three days after the process stopped.
        let now = DAY0 + 3 * 86_400;
        let f = TieredFile::open(&path, &T, now).unwrap();
        assert_eq!(inspect(&path).unwrap(), Found::V2(T.to_vec()));
        // Seconds keep 24 hours: nothing of that is left.
        assert!(f.read_tier(0, DAY0 - 2 * 86_400, now).unwrap().is_empty());
        let minutes = f.read_tier(1, DAY0 - 2 * 86_400, now).unwrap();
        assert_eq!(minutes.len(), 1380 + 60);
        assert!(
            minutes
                .iter()
                .all(|m| m.n == 60 && m.cpu_avg == 7 && m.mem_max == 200)
        );
        assert_eq!(minutes[0].ts, DAY0 - 86_400);
        let quarters = f.read_tier(2, DAY0 - 2 * 86_400, now).unwrap();
        assert_eq!(quarters.len(), 92 + 4);
        assert!(quarters.iter().all(|q| q.n == 900));
        drop(f);
        // A year later the minutes are gone too; the quarters stay for 400 days.
        TieredFile::rebuild(&path, &T, now).unwrap();
        let later = now + 365 * 86_400;
        TieredFile::rebuild(&path, &T, later).unwrap();
        let f = TieredFile::open_existing(&path, &T).unwrap().unwrap();
        assert!(f.read_tier(1, DAY0 - 2 * 86_400, later).unwrap().is_empty());
        assert_eq!(f.read_tier(2, DAY0 - 2 * 86_400, later).unwrap().len(), 96);
        cleanup(&path);
    }

    #[test]
    fn other_tiers_rebuild_the_file_keeping_what_fits() {
        let path = temp_file();
        let now = DAY0 + 3600;
        let mut f = TieredFile::open(&path, &T, DAY0).unwrap();
        for ts in DAY0..now {
            f.push(&p(ts, 100, 100)).unwrap();
        }
        f.flush().unwrap();
        drop(f);
        // Seconds for an hour only, and 5-minute points: the 5-minute tier is
        // made from the seconds.
        let new = [
            Tier {
                step: 1,
                slots: 600,
            },
            Tier {
                step: 300,
                slots: 1000,
            },
        ];
        let f = TieredFile::open(&path, &new, now).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), file_len(&new));
        // The last second of the window is not there yet.
        assert_eq!(f.read_tier(0, DAY0, now).unwrap().len(), 599);
        let fives = f.read_tier(1, DAY0, now).unwrap();
        assert_eq!(fives.len(), 12);
        assert!(fives.iter().all(|x| x.n == 300));
        drop(f);
        // Back to the defaults: the minutes come from the 5-minute points,
        // one point each, and the last 10 minutes from the seconds.
        let f = TieredFile::open(&path, &T, now).unwrap();
        let minutes = f.read_tier(1, DAY0, now).unwrap();
        assert_eq!(minutes.len(), 12 + 10 - 2);
        assert_eq!(minutes.iter().filter(|m| m.n == 300).count(), 10);
        assert_eq!(minutes.iter().filter(|m| m.n < 300).count(), 10);
        cleanup(&path);
    }

    #[test]
    fn a_file_with_another_layout_is_replaced() {
        let path = temp_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"not a metrics file").unwrap();
        assert_eq!(inspect(&path).unwrap(), Found::Unknown);
        assert!(TieredFile::open_existing(&path, &T).unwrap().is_none());
        let f = TieredFile::open(&path, &T, DAY0).unwrap();
        assert!(f.read_tier(0, 1, DAY0).unwrap().is_empty());
        // A rebuild left half done is thrown away.
        std::fs::write(temp_path(&path), b"half").unwrap();
        drop(f);
        TieredFile::rebuild(&path, &T[..1], DAY0).unwrap();
        assert!(!temp_path(&path).exists());
        assert_eq!(inspect(&path).unwrap(), Found::V2(T[..1].to_vec()));
        cleanup(&path);
    }

    #[cfg(unix)]
    #[test]
    fn a_year_of_seconds_is_sparse_until_written() {
        use std::os::unix::fs::MetadataExt;
        let path = temp_file();
        let tiers = [Tier {
            step: 1,
            slots: 365 * 86_400,
        }];
        let mut f = TieredFile::open(&path, &tiers, DAY0).unwrap();
        f.push(&p(DAY0, 1, 1)).unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(meta.len(), 64 + 315_360_000);
        assert!(meta.blocks() * 512 < 1 << 20, "{} blocks", meta.blocks());
        cleanup(&path);
    }
}
