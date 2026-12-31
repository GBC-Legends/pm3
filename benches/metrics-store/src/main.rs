//! pm3's metrics store (one fixed-size file of tiers per process, see
//! `pm3-daemon/src/metrics/ring.rs`) against the SQLite store it replaced in
//! 0.3.0 (same schema, pragmas, batching and retention as pm3 0.2/stage 5).
//! The ring keeps the default tiers of 0.8.1: 1s/24h, 1m/30d, 15m/400d.
//!
//! The daemon writes one batch per second: one sample per process. This
//! replays `--hours` of that (24 h by default: a full history) as fast as
//! possible, then runs the reads `pm3 metrics` / `pm3 monit` make. Each store
//! runs in its own child process so memory figures are its own.
//!
//! `--realtime SECS` instead paces the writes like the daemon (one batch a
//! second, both stores side by side) to see the steady-state disk traffic:
//! the kernel writes a dirty page back about every 30 s, so fast replays
//! undercount it for stores that rewrite the same pages.
//!
//! Linux only (reads /proc/self). Run:
//!   cargo run --release -- --procs 20 --hours 24
//!   cargo run --release -- --procs 20 --realtime 600

#[path = "../../../pm3-daemon/src/metrics/ring.rs"]
#[allow(dead_code)]
mod ring;

use ring::{FILE_NAME, MetricsPoint, Tier, TieredFile};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const DAY: i64 = 86_400;
/// The daemon's default tiers.
const TIERS: [Tier; 3] = [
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
/// Start of the replayed period (a fixed, slot-aligned unix time).
const T0: i64 = 1_800_000_000 - 1_800_000_000 % DAY;

struct Args {
    procs: u64,
    hours: i64,
    store: Option<String>,
    dir: Option<PathBuf>,
    realtime: Option<i64>,
}

fn args() -> Args {
    let mut a = Args {
        procs: 20,
        hours: 24,
        store: None,
        dir: None,
        realtime: None,
    };
    let v: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < v.len() {
        let next = || v.get(i + 1).cloned().expect("missing value");
        match v[i].as_str() {
            "--procs" => a.procs = next().parse().expect("--procs N"),
            "--hours" => a.hours = next().parse().expect("--hours N"),
            "--store" => a.store = Some(next()),
            "--dir" => a.dir = Some(PathBuf::from(next())),
            "--realtime" => a.realtime = Some(next().parse().expect("--realtime SECS")),
            other => panic!("unknown argument {other}"),
        }
        i += 2;
    }
    a
}

/// Deterministic, plausible samples: CPU wanders, memory grows slowly.
fn sample(id: u64, ts: i64) -> MetricsPoint {
    let x = (ts as u64).wrapping_mul(2654435761).wrapping_add(id * 40503);
    MetricsPoint {
        ts,
        cpu_x10: (x % 400) as u16,
        mem_kib: 50_000 + (id as u32) * 1000 + ((ts - T0) / 60) as u32 % 20_000,
    }
}

trait Store {
    fn write_batch(&mut self, ts: i64, procs: u64);
    /// Called every 30 minutes, as the old daemon's cleanup tick.
    fn retention(&mut self, _now: i64) {}
    fn read(&mut self, id: u64, since: i64, now: i64) -> usize;
}

struct Ring {
    dir: PathBuf,
    files: Vec<TieredFile>,
}

impl Ring {
    fn path(dir: &Path, id: u64) -> PathBuf {
        dir.join(format!("proc{id}")).join(FILE_NAME)
    }
    fn new(dir: &Path, procs: u64) -> Self {
        let files = (0..procs)
            .map(|id| TieredFile::open(&Self::path(dir, id), &TIERS, T0).unwrap())
            .collect();
        Self {
            dir: dir.to_path_buf(),
            files,
        }
    }
}

impl Store for Ring {
    fn write_batch(&mut self, ts: i64, procs: u64) {
        for id in 0..procs {
            self.files[id as usize].push(&sample(id, ts)).unwrap();
        }
    }
    fn read(&mut self, id: u64, since: i64, now: i64) -> usize {
        // As the daemon serves a request: open, read, close.
        let ring = TieredFile::open_existing(&Self::path(&self.dir, id), &TIERS)
            .unwrap()
            .unwrap();
        ring.query(since, now, 1, now).unwrap().1.len()
    }
}

struct Sqlite {
    path: PathBuf,
    conn: Connection,
}

impl Sqlite {
    fn new(dir: &Path, procs: u64) -> Self {
        let path = dir.join("metrics.db");
        let conn = Connection::open(&path).unwrap();
        // Verbatim from pm3 0.2 (stage 5 tuning included).
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA journal_size_limit = 4194304;
            PRAGMA synchronous = NORMAL;
            PRAGMA cache_size = -512;
            PRAGMA temp_store = MEMORY;
            PRAGMA busy_timeout = 5000;
            PRAGMA foreign_keys = ON;
            CREATE TABLE IF NOT EXISTS processes (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                external_id  INTEGER NOT NULL UNIQUE,
                name         TEXT NOT NULL UNIQUE
            );
            CREATE UNIQUE INDEX IF NOT EXISTS idx_processes_external_id ON processes(external_id);
            CREATE UNIQUE INDEX IF NOT EXISTS idx_processes_name ON processes(name);
            CREATE TABLE IF NOT EXISTS metrics (
                process_id INTEGER NOT NULL,
                ts         INTEGER NOT NULL,
                cpu_x10    INTEGER NOT NULL,
                mem_kib    INTEGER NOT NULL,
                PRIMARY KEY (process_id, ts),
                FOREIGN KEY (process_id) REFERENCES processes(id) ON DELETE CASCADE
            ) WITHOUT ROWID;
            "#,
        )
        .unwrap();
        for id in 0..procs {
            conn.execute(
                "INSERT INTO processes(external_id, name) VALUES (?1, ?2)",
                params![id as i64, format!("proc{id}")],
            )
            .unwrap();
        }
        Self { path, conn }
    }
}

impl Store for Sqlite {
    fn write_batch(&mut self, ts: i64, procs: u64) {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT OR REPLACE INTO metrics(process_id, ts, cpu_x10, mem_kib) VALUES (?1, ?2, ?3, ?4)",
                )
                .unwrap();
            for id in 0..procs {
                let p = sample(id, ts);
                // processes.id is external_id + 1 here.
                stmt.execute(params![id as i64 + 1, p.ts, p.cpu_x10, p.mem_kib])
                    .unwrap();
            }
        }
        tx.commit().unwrap();
    }
    fn retention(&mut self, now: i64) {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        {
            let ids: Vec<i64> = {
                let mut s = tx.prepare("SELECT id FROM processes").unwrap();
                s.query_map([], |r| r.get(0))
                    .unwrap()
                    .map(Result::unwrap)
                    .collect()
            };
            let mut del = tx
                .prepare("DELETE FROM metrics WHERE process_id = ?1 AND ts < ?2")
                .unwrap();
            for id in ids {
                del.execute(params![id, now - DAY]).unwrap();
            }
        }
        tx.commit().unwrap();
    }
    fn read(&mut self, id: u64, since: i64, _now: i64) -> usize {
        // As pm3 0.2 served a request: a fresh read-only connection.
        let conn = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .unwrap();
        let pid: i64 = conn
            .query_row(
                "SELECT id FROM processes WHERE external_id = ?1",
                [id as i64],
                |r| r.get(0),
            )
            .unwrap();
        let mut stmt = conn
            .prepare("SELECT ts, cpu_x10, mem_kib FROM metrics WHERE process_id = ?1 AND ts >= ?2 ORDER BY ts ASC")
            .unwrap();
        stmt.query_map(params![pid, since], |r| {
            Ok(MetricsPoint {
                ts: r.get(0)?,
                cpu_x10: r.get(1)?,
                mem_kib: r.get(2)?,
            })
        })
        .unwrap()
        .count()
    }
}

fn proc_status(field: &str) -> u64 {
    let text = std::fs::read_to_string("/proc/self/status").unwrap();
    text.lines()
        .find(|l| l.starts_with(field))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn io_write_bytes() -> u64 {
    let text = std::fs::read_to_string("/proc/self/io").unwrap();
    text.lines()
        .find_map(|l| l.strip_prefix("write_bytes: "))
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0)
}

/// User + system CPU time of this process (from /proc/self/stat), seconds.
fn cpu_secs() -> f64 {
    let text = std::fs::read_to_string("/proc/self/stat").unwrap();
    let rest = &text[text.rfind(')').unwrap() + 2..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    let ticks: u64 = f[11].parse::<u64>().unwrap() + f[12].parse::<u64>().unwrap();
    ticks as f64 / 100.0
}

/// (apparent bytes, allocated bytes) of every file under `dir`.
fn disk_usage(dir: &Path) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    let mut total = (0, 0);
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let meta = entry.metadata().unwrap();
        if meta.is_dir() {
            let (a, b) = disk_usage(&entry.path());
            total.0 += a;
            total.1 += b;
        } else {
            total.0 += meta.len();
            total.1 += meta.blocks() * 512;
        }
    }
    total
}

fn percentile(sorted: &[Duration], p: f64) -> Duration {
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

fn us(d: Duration) -> String {
    format!("{:.1}", d.as_secs_f64() * 1e6)
}

/// Writes one batch per wall-clock second for `secs` seconds, after a full
/// day of history (so pages are in their steady state).
fn child_realtime(kind: &str, dir: &Path, procs: u64, secs: i64) {
    let mut store: Box<dyn Store> = match kind {
        "ring" => Box::new(Ring::new(dir, procs)),
        "sqlite" => Box::new(Sqlite::new(dir, procs)),
        _ => panic!("store"),
    };
    for s in 0..DAY {
        store.write_batch(T0 + s, procs);
        if s > 0 && s % 1800 == 0 {
            store.retention(T0 + s);
        }
    }
    std::process::Command::new("sync").status().unwrap();
    std::thread::sleep(Duration::from_secs(35));
    let (cpu0, io0) = (cpu_secs(), io_write_bytes());
    let start = Instant::now();
    for s in 0..secs {
        let ts = T0 + DAY + s;
        store.write_batch(ts, procs);
        if ts % 1800 == 0 {
            store.retention(ts);
        }
        let next = Duration::from_secs(s as u64 + 1);
        if let Some(wait) = next.checked_sub(start.elapsed()) {
            std::thread::sleep(wait);
        }
    }
    // Let the last dirty pages reach the disk accounting.
    std::process::Command::new("sync").status().unwrap();
    let (cpu, io) = (cpu_secs() - cpu0, io_write_bytes() - io0);
    println!("realtime_secs={secs}");
    println!("cpu_ms_per_second={:.3}", cpu * 1e3 / secs as f64);
    println!("disk_write_kb_per_second={:.1}", io as f64 / 1024.0 / secs as f64);
    println!("disk_write_mb_per_day={:.0}", io as f64 / 1048576.0 / secs as f64 * DAY as f64);
    println!(
        "disk_write_bytes_per_sample={:.0}",
        io as f64 / (secs as f64 * procs as f64)
    );
}

/// Runs one store and prints `key=value` lines for the parent.
fn child(kind: &str, dir: &Path, procs: u64, hours: i64) {
    let rss0 = proc_status("VmRSS:");
    let mut store: Box<dyn Store> = match kind {
        "ring" => Box::new(Ring::new(dir, procs)),
        "sqlite" => Box::new(Sqlite::new(dir, procs)),
        _ => panic!("store"),
    };
    let seconds = hours * 3600;
    let (cpu0, io0, t0) = (cpu_secs(), io_write_bytes(), Instant::now());
    let mut lat = Vec::with_capacity(seconds as usize);
    let mut retention = Duration::ZERO;
    for s in 0..seconds {
        let ts = T0 + s;
        let start = Instant::now();
        store.write_batch(ts, procs);
        lat.push(start.elapsed());
        if s > 0 && s % 1800 == 0 {
            let r = Instant::now();
            store.retention(ts);
            retention += r.elapsed();
        }
    }
    let wall = t0.elapsed();
    let (cpu, io) = (cpu_secs() - cpu0, io_write_bytes() - io0);
    lat.sort();
    let now = T0 + seconds - 1;
    println!("batches={seconds}");
    println!("write_wall_s={:.2}", wall.as_secs_f64());
    println!("write_cpu_s={cpu:.2}");
    println!("batch_cpu_us={:.1}", cpu / seconds as f64 * 1e6);
    println!("batch_p50_us={}", us(percentile(&lat, 0.5)));
    println!("batch_p99_us={}", us(percentile(&lat, 0.99)));
    println!("batch_max_us={}", us(*lat.last().unwrap()));
    println!("retention_total_ms={:.1}", retention.as_secs_f64() * 1e3);
    println!("write_bytes_mb={:.1}", io as f64 / 1048576.0);
    println!(
        "write_bytes_per_sample={:.0}",
        io as f64 / (seconds as f64 * procs as f64)
    );
    let (apparent, allocated) = disk_usage(dir);
    println!("disk_apparent_mb={:.2}", apparent as f64 / 1048576.0);
    println!("disk_allocated_mb={:.2}", allocated as f64 / 1048576.0);
    println!(
        "disk_bytes_per_sample={:.1}",
        allocated as f64 / (seconds.min(DAY) as f64 * procs as f64)
    );
    for (name, back) in [("60s", 60), ("1h", 3600), ("24h", DAY)] {
        let mut times = Vec::new();
        let mut n = 0;
        let reps = if back == DAY { 30 } else { 300 };
        for r in 0..reps {
            let start = Instant::now();
            n = store.read(r % procs, now - back + 1, now);
            times.push(start.elapsed());
        }
        times.sort();
        println!("read_{name}_points={n}");
        println!("read_{name}_p50_us={}", us(percentile(&times, 0.5)));
    }
    println!("rss_growth_mb={:.2}", (proc_status("VmRSS:") - rss0) as f64 / 1024.0);
    println!("peak_rss_mb={:.2}", proc_status("VmHWM:") as f64 / 1024.0);
}

fn main() {
    let a = args();
    if let (Some(kind), Some(dir)) = (&a.store, &a.dir) {
        match a.realtime {
            Some(secs) => child_realtime(kind, dir, a.procs, secs),
            None => child(kind, dir, a.procs, a.hours),
        }
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let run = |kind: &str| {
        let dir = std::env::temp_dir().join(format!(
            "pm3-metrics-bench-{kind}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(["--store", kind, "--dir"])
            .arg(&dir)
            .args(["--procs", &a.procs.to_string(), "--hours", &a.hours.to_string()]);
        if let Some(secs) = a.realtime {
            cmd.args(["--realtime", &secs.to_string()]);
        }
        (dir, cmd.stdout(std::process::Stdio::piped()).spawn().unwrap())
    };
    let kinds = ["ring", "sqlite"];
    let mut results: Vec<(String, Vec<(String, String)>)> = Vec::new();
    // Real-time runs go side by side; replays one after the other.
    let mut pending = Vec::new();
    for kind in kinds {
        eprintln!("running {kind}: {} processes ...", a.procs);
        let child = run(kind);
        if a.realtime.is_some() {
            pending.push((kind, child));
        } else {
            results.push((kind.to_string(), collect(child)));
        }
    }
    for (kind, child) in pending {
        results.push((kind.to_string(), collect(child)));
    }
    let what = match a.realtime {
        Some(secs) => format!("{} processes, real time {secs} s", a.procs),
        None => format!("{} processes, {} h replayed", a.procs, a.hours),
    };
    println!("| metric ({what}) | ring | sqlite |");
    println!("|---|---:|---:|");
    for (k, v) in &results[0].1 {
        let other = results[1]
            .1
            .iter()
            .find(|(k2, _)| k2 == k)
            .map(|(_, v)| v.as_str())
            .unwrap_or("-");
        println!("| {k} | {v} | {other} |");
    }
}

fn collect((dir, child): (PathBuf, std::process::Child)) -> Vec<(String, String)> {
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "child failed");
    let _ = std::fs::remove_dir_all(&dir);
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}
