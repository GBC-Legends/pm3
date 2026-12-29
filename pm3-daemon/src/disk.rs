//! Disk guard: every 30 s the daemon looks at the file systems it writes to
//! (its home, the database base dir, the engine store, data and backup dirs,
//! log dirs) and acts on `disk { warn; free; critical }` of `pm3.kdl`:
//!
//! - `warn` (85%): a notice in `pm3 ls` and an alert;
//! - `free` (92%): log archives older than `.1` are deleted, local copies of
//!   backups that every `to` has are deleted (the newest stays), no engine is
//!   installed;
//! - `critical` (97%): no backup is kept locally unless it is sent, a
//!   critical alert.
//!
//! Also: `logs-max-total` (1G) caps all logs with their archives; a process
//! that writes more than 50 MB of logs a minute is named; a database whose
//! data would fill its disk within 7 days is named.

use crate::notices::{self, Level};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

const TICK: Duration = Duration::from_secs(30);
/// 50 MB a minute.
const FLOOD_PER_TICK: u64 = 25 << 20;

/// The worst level of any file system: 0 fine, 1 warn, 2 free, 3 critical.
static WORST: AtomicU8 = AtomicU8::new(0);
/// Log bytes written per process index since the last tick.
static WROTE: Mutex<Option<HashMap<u64, u64>>> = Mutex::new(None);

pub fn wrote(idx: u64, n: usize) {
    if let Ok(mut g) = WROTE.lock() {
        *g.get_or_insert_with(HashMap::new).entry(idx).or_default() += n as u64;
    }
}

/// At `free` or worse somewhere: no engine is installed.
pub fn low() -> bool {
    WORST.load(Ordering::Relaxed) >= 2
}

/// One file system, as statvfs sees it.
#[derive(Debug, Clone, Copy)]
pub struct Fs {
    pub total: u64,
    pub avail: u64,
    /// Percent used, of blocks or of inodes, whichever is more.
    pub pct: u8,
    pub inodes: bool,
}

/// The nearest directory of `p` that exists.
fn existing(p: &Path) -> Option<PathBuf> {
    let mut at = Some(p);
    while let Some(d) = at {
        if d.exists() {
            return Some(d.to_path_buf());
        }
        at = d.parent();
    }
    None
}

#[cfg(unix)]
pub fn usage(p: &Path) -> Option<Fs> {
    use std::os::unix::ffi::OsStrExt;
    let p = existing(p)?;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let unit = s.f_frsize as u64;
    let total = s.f_blocks as u64 * unit;
    let free = s.f_bfree as u64 * unit;
    let avail = s.f_bavail as u64 * unit;
    // As df: what is used, of what non-root users could have.
    let used = total.saturating_sub(free);
    let blocks = if used + avail == 0 {
        0
    } else {
        (used * 100).div_ceil(used + avail)
    };
    let files = s.f_files as u64;
    let inodes = if files == 0 {
        0
    } else {
        ((files - s.f_ffree as u64) * 100).div_ceil(files)
    };
    Some(Fs {
        total,
        avail,
        pct: blocks.max(inodes).min(100) as u8,
        inodes: inodes > blocks,
    })
}

#[cfg(not(unix))]
pub fn usage(_p: &Path) -> Option<Fs> {
    None
}

#[cfg(unix)]
fn device(p: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(existing(p)?).ok().map(|m| m.dev())
}

#[cfg(not(unix))]
fn device(_p: &Path) -> Option<u64> {
    None
}

/// Says no when writing `need` bytes under `dir` would take its disk past
/// `free` (or leave less than 1% of it).
pub fn ensure_room(dir: &Path, need: u64, what: &str) -> anyhow::Result<()> {
    let Some(fs) = usage(dir) else {
        return Ok(());
    };
    let limits = crate::daemon_config::settings().disk;
    let after_used = fs.total.saturating_sub(fs.avail).saturating_add(need);
    let after = (after_used * 100).checked_div(fs.total).unwrap_or(0);
    if need > fs.avail.saturating_sub(fs.total / 100) || after >= limits.free as u64 {
        anyhow::bail!(
            "no room for {what} in {}: it needs about {}, {} is free (disk {}% full; pm3 stops at {}%)",
            dir.display(),
            human(need),
            human(fs.avail),
            fs.pct,
            limits.free
        );
    }
    Ok(())
}

/// Whether the disk of `dir` is at `critical`.
#[cfg_attr(not(feature = "backups"), allow(dead_code))]
pub fn critical_at(dir: &Path) -> Option<u8> {
    let fs = usage(dir)?;
    (fs.pct >= crate::daemon_config::settings().disk.critical).then_some(fs.pct)
}

/// `1.4G`, `310M`, `12K`.
pub fn human(b: u64) -> String {
    for (unit, power) in [("T", 4), ("G", 3), ("M", 2), ("K", 1)] {
        let scale = (1u64 << (10 * power)) as f64;
        let v = b as f64 / scale;
        if v >= 1.0 {
            return if v < 10.0 {
                format!("{v:.1}{unit}")
            } else {
                format!("{v:.0}{unit}")
            };
        }
    }
    format!("{b}B")
}

/// The log files of every process: `(name, dir)`.
fn log_dirs() -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = crate::logging::logging_service::IDX_TO_META
        .get()
        .and_then(|m| m.lock().ok())
        .map(|m| {
            m.values()
                .filter_map(|meta| {
                    meta.stdout_path
                        .parent()
                        .map(|d| (meta.proc_name.clone(), d.to_path_buf()))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out.dedup_by(|a, b| a.1 == b.1);
    out
}

/// `stdout.3.log.gz`: (path, archive number, size, mtime).
fn archives(dir: &Path) -> Vec<(PathBuf, u32, u64)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_suffix(".log.gz") else {
            continue;
        };
        let Some(n) = rest.rsplit('.').next().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let size = e.metadata().map(|m| m.len()).unwrap_or(0);
        out.push((e.path(), n, size));
    }
    out
}

fn dir_logs_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n.ends_with(".log") || n.ends_with(".log.gz")
        })
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

/// Deletes archives older than `.1` in dirs on `dev` (any, when `None`).
fn drop_old_archives(dirs: &[(String, PathBuf)], dev: Option<u64>) -> u64 {
    let mut freed = 0;
    for (_, d) in dirs {
        if dev.is_some() && device(d) != dev {
            continue;
        }
        for (p, n, size) in archives(d) {
            if n > 1 && std::fs::remove_file(&p).is_ok() {
                freed += size;
            }
        }
    }
    freed
}

/// Keeps all logs under `logs-max-total`: the oldest archives go first.
fn cap_logs(dirs: &[(String, PathBuf)]) {
    let cap = crate::daemon_config::settings()
        .logs_max_total
        .unwrap_or(pm3_common::watch::DEFAULT_LOGS_MAX_TOTAL);
    let mut total: u64 = dirs.iter().map(|(_, d)| dir_logs_size(d)).sum();
    if total <= cap {
        notices::clear("logs:total");
        return;
    }
    let mut all: Vec<(PathBuf, u32, u64)> = dirs.iter().flat_map(|(_, d)| archives(d)).collect();
    // The highest numbers are the oldest; the biggest of them first.
    all.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)));
    for (p, _, size) in all {
        if total <= cap {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total = total.saturating_sub(size);
        }
    }
    if total > cap {
        notices::raise(
            "logs:total",
            "pm3",
            Level::Warn,
            &format!(
                "logs take {}, over logs-max-total {}",
                human(total),
                human(cap)
            ),
            Some(
                "lower max-log-size of the noisiest process, or raise logs-max-total in ~/.pm3/pm3.kdl",
            ),
        );
    } else {
        notices::clear("logs:total");
    }
}

/// Every directory the daemon writes to, with what it is.
fn watched() -> Vec<(String, PathBuf)> {
    let home = pm3_common::paths::pm3_home_dir();
    let mut out = vec![
        ("pm3 home".to_string(), home.clone()),
        ("databases".to_string(), crate::databases::base_dir()),
        (
            "engines".to_string(),
            crate::engines::store::Store::new(&home)
                .write_root()
                .to_path_buf(),
        ),
    ];
    for rt in crate::databases::runtimes() {
        out.push((rt.name.clone(), rt.data.clone()));
        out.push((rt.name.clone(), rt.state.join("backups")));
    }
    for (name, d) in log_dirs() {
        out.push((name, d));
    }
    out
}

struct Growth {
    /// (unix s, bytes) samples of a database's data.
    samples: Vec<(i64, u64)>,
}

/// The bytes of a file, or of a directory and all in it.
pub fn tree_size(p: &Path) -> u64 {
    match std::fs::metadata(p) {
        Ok(m) if m.is_dir() => dir_size(p, 0),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

fn dir_size(dir: &Path, depth: u32) -> u64 {
    let mut total = 0;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(m) = e.metadata() else { continue };
        if m.is_dir() {
            if depth < 16 {
                total += dir_size(&e.path(), depth + 1);
            }
        } else {
            total += m.len();
        }
    }
    total
}

/// Starts the guard (once, at daemon start).
pub fn start() {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut growth: HashMap<String, Growth> = HashMap::new();
        let mut n: u64 = 0;
        loop {
            tick.tick().await;
            n += 1;
            let sample_growth = n % 20 == 1;
            let result = tokio::task::spawn_blocking(move || check(sample_growth)).await;
            match result {
                Ok(sizes) => {
                    for (name, size, avail) in sizes {
                        forecast(&mut growth, &name, size, avail);
                    }
                }
                Err(e) => eprintln!("[pm3] disk check failed: {e}"),
            }
        }
    });
}

/// One look at the disks; returns database sizes when asked to sample them.
fn check(sample_growth: bool) -> Vec<(String, u64, u64)> {
    let limits = crate::daemon_config::settings().disk;
    let dirs = log_dirs();
    // Group the watched dirs by file system.
    let mut by_dev: HashMap<u64, (PathBuf, Fs)> = HashMap::new();
    for (_, d) in watched() {
        let (Some(dev), Some(fs)) = (device(&d), usage(&d)) else {
            continue;
        };
        by_dev.entry(dev).or_insert((existing(&d).unwrap_or(d), fs));
    }
    let mut worst = 0u8;
    let mut seen_keys = Vec::new();
    for (dev, (path, mut fs)) in by_dev {
        let key = format!("disk:{dev}");
        seen_keys.push(key.clone());
        let level = if fs.pct >= limits.critical {
            3
        } else if fs.pct >= limits.free {
            2
        } else if fs.pct >= limits.warn {
            1
        } else {
            0
        };
        if level >= 2 {
            #[cfg_attr(not(feature = "backups"), allow(unused_mut))]
            let mut freed = drop_old_archives(&dirs, Some(dev));
            #[cfg(feature = "backups")]
            for rt in crate::databases::runtimes() {
                if device(&rt.state) == Some(dev) {
                    freed += crate::databases::backup::drop_sent(&rt);
                }
            }
            if freed > 0 {
                eprintln!(
                    "[pm3] disk of {} {}% full: freed {} (old log archives, sent backups)",
                    path.display(),
                    fs.pct,
                    human(freed)
                );
                if let Some(again) = usage(&path) {
                    fs = again;
                }
            }
        }
        worst = worst.max(level);
        if level == 0 {
            notices::clear(&key);
            continue;
        }
        let what = if fs.inodes { "inodes" } else { "disk" };
        let text = format!(
            "{what} {}% full ({}, {} free)",
            fs.pct,
            path.display(),
            human(fs.avail)
        );
        let (lvl, hint) = match level {
            3 => (
                Level::Critical,
                "backups are kept only once sent; free space now",
            ),
            2 => (
                Level::Warn,
                "pm3 removed old log archives and sent backups; no engine is installed until there is room",
            ),
            _ => (Level::Warn, "free some space before pm3 has to"),
        };
        notices::raise(&key, "pm3", lvl, &text, Some(hint));
    }
    WORST.store(worst, Ordering::Relaxed);
    // File systems no longer watched (a database removed).
    for n in notices::active() {
        if n.key.starts_with("disk:") && !seen_keys.contains(&n.key) {
            notices::clear(&n.key);
        }
    }
    cap_logs(&dirs);
    flood();
    crate::rules::sweep();
    // `alerts { disk "90%" }` of a database: the disk its data is on.
    for rt in crate::databases::runtimes() {
        let key = format!("alert:{}:disk", rt.name);
        let pct = crate::rules::rules_of(&rt.name).disk.and_then(|limit| {
            usage(&rt.data)
                .filter(|fs| fs.pct >= limit)
                .map(|fs| (limit, fs))
        });
        match pct {
            Some((limit, fs)) => notices::raise(
                &key,
                &rt.name,
                Level::Warn,
                &format!(
                    "the disk of its data is {}% full (rule: {limit}%), {} free",
                    fs.pct,
                    human(fs.avail)
                ),
                Some("free space or move the data (data= of the database)"),
            ),
            None => {
                if notices::is_active(&key) {
                    notices::clear(&key);
                }
            }
        }
    }

    let mut sizes = Vec::new();
    if sample_growth {
        for rt in crate::databases::runtimes() {
            if let Some(fs) = usage(&rt.data) {
                sizes.push((rt.name.clone(), dir_size(&rt.data, 0), fs.avail));
            }
        }
    }
    sizes
}

/// Names processes that write more than 50 MB of logs a minute.
fn flood() {
    let wrote = WROTE
        .lock()
        .ok()
        .and_then(|mut g| g.take())
        .unwrap_or_default();
    let names: HashMap<u64, String> = crate::logging::logging_service::IDX_TO_META
        .get()
        .and_then(|m| m.lock().ok())
        .map(|m| {
            m.iter()
                .map(|(i, meta)| (*i, meta.proc_name.clone()))
                .collect()
        })
        .unwrap_or_default();
    let mut per_name: HashMap<String, u64> = HashMap::new();
    for (idx, b) in wrote {
        if let Some(n) = names.get(&idx) {
            *per_name.entry(n.clone()).or_default() += b;
        }
    }
    for n in notices::active() {
        if let Some(name) = n.key.strip_prefix("flood:")
            && per_name.get(name).copied().unwrap_or(0) < FLOOD_PER_TICK / 5
        {
            notices::clear(&n.key);
        }
    }
    for (name, b) in per_name {
        if b >= FLOOD_PER_TICK {
            notices::raise(
                &format!("flood:{name}"),
                &name,
                Level::Warn,
                &format!("writes {} of logs a minute", human(b * 2)),
                Some(&format!("pm3 logs {name}")),
            );
        }
    }
}

/// Names a database whose data would fill its disk within 7 days.
fn forecast(all: &mut HashMap<String, Growth>, name: &str, size: u64, avail: u64) {
    let now = pm3_common::time::now_unix_ms() / 1000;
    let g = all.entry(name.to_string()).or_insert(Growth {
        samples: Vec::new(),
    });
    g.samples.push((now, size));
    // A day of samples, every 10 minutes.
    g.samples.retain(|(t, _)| now - t <= 86_400);
    let key = format!("growth:{name}");
    let (t0, s0) = g.samples[0];
    let span = now - t0;
    if span < 3600 || size <= s0 {
        notices::clear(&key);
        return;
    }
    let per_s = (size - s0) as f64 / span as f64;
    let days = avail as f64 / per_s / 86_400.0;
    if days < 7.0 {
        notices::raise(
            &key,
            name,
            Level::Warn,
            &format!(
                "data grows {}/day: its disk is full in {:.1} days",
                human((per_s * 86_400.0) as u64),
                days
            ),
            Some("free space or move the data (data= of the database)"),
        );
    } else {
        notices::clear(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives_are_found_and_capped() {
        let d = std::env::temp_dir().join(format!("pm3-disk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (n, size) in [
            ("stdout.log", 10),
            ("stdout.1.log.gz", 5),
            ("stdout.2.log.gz", 5),
            ("stderr.3.log.gz", 5),
            ("x.txt", 99),
        ] {
            std::fs::write(d.join(n), vec![b'x'; size]).unwrap();
        }
        let mut a: Vec<u32> = archives(&d).into_iter().map(|a| a.1).collect();
        a.sort();
        assert_eq!(a, vec![1, 2, 3]);
        assert_eq!(dir_logs_size(&d), 25);
        let freed = drop_old_archives(&[("x".into(), d.clone())], None);
        assert_eq!(freed, 10);
        assert!(d.join("stdout.1.log.gz").exists() && !d.join("stdout.2.log.gz").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn statvfs_reads_a_disk() {
        let fs = usage(Path::new("/tmp/surely/not/here")).unwrap();
        assert!(fs.total > 0 && fs.pct <= 100);
    }
}
