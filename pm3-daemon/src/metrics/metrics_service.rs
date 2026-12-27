//! Per-second CPU and memory samples, kept for 24 hours per process in a
//! columnar ring file next to the process's logs:
//! `~/.pm3/processes/NAME/metrics.pm3m`.
//!
//! Layout, little endian:
//!
//! ```text
//! header   16 bytes   b"PM3M", version (1), 3 reserved, slots (u32), step seconds (u32)
//! ts       u32 x slots   unix second of the sample in this slot, 0 = empty
//! cpu_x10  u16 x slots   CPU % x 10
//! mem_kib  u32 x slots   resident memory, KiB
//! ```
//!
//! A sample taken at second `t` goes to slot `t % slots` and is valid while
//! that slot's `ts` is `t`. Old samples are overwritten in place, so a file
//! never grows past 864 KiB (sparse until filled) and needs no cleanup.
//! One thread owns all files; reads go through it too.

use crate::utils::pm3_safe_dir::pm3_home_dir_safe;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::select;
use tokio::sync::{mpsc, oneshot};

pub struct MetricsService;

#[derive(Debug, Clone)]
pub struct MetricsLog {
    pub external_id: u64,
    pub cpu_usage: f32,
    pub memory_usage: u64,
}

/// One stored sample, as served to the CLI over the encrypted TCP channel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MetricsPoint {
    pub ts: i64,
    pub cpu_x10: u16,
    pub mem_kib: u32,
}

/// Seconds of history kept.
pub const SLOTS: u32 = 86_400;
const MAGIC: &[u8; 4] = b"PM3M";
const VERSION: u8 = 1;
const HEADER_LEN: u64 = 16;
const TS_COL: u64 = HEADER_LEN;
const CPU_COL: u64 = TS_COL + SLOTS as u64 * 4;
const MEM_COL: u64 = CPU_COL + SLOTS as u64 * 2;
const FILE_LEN: u64 = MEM_COL + SLOTS as u64 * 4;
pub const FILE_NAME: &str = "metrics.pm3m";

#[derive(Debug)]
enum StoreMsg {
    Batch(Vec<Sample>),
    /// `full`: these are all the processes now (after restore/revive).
    Sync {
        processes: Vec<(u64, String)>,
        full: bool,
    },
    /// A deleted process: its file is removed.
    Forget(u64),
    History {
        id: u64,
        since: i64,
        reply: oneshot::Sender<anyhow::Result<Vec<MetricsPoint>>>,
    },
    #[cfg_attr(not(feature = "http-api"), allow(dead_code))]
    List {
        reply: oneshot::Sender<Vec<(u64, String)>>,
    },
    Shutdown,
}

/// A sample on its way to the store.
#[derive(Debug, Clone, Copy)]
struct Sample {
    id: u64,
    point: MetricsPoint,
}

static GLOBAL_TX: OnceLock<mpsc::Sender<MetricsLog>> = OnceLock::new();
static STORE_TX: OnceLock<mpsc::Sender<StoreMsg>> = OnceLock::new();

fn store_tx() -> anyhow::Result<&'static mpsc::Sender<StoreMsg>> {
    STORE_TX
        .get()
        .ok_or_else(|| anyhow::anyhow!("metrics service not initialized"))
}

impl MetricsService {
    pub fn init(processes: Vec<(u64, String)>) -> mpsc::Receiver<MetricsLog> {
        let (tx, rx) = mpsc::channel(256);
        let _ = GLOBAL_TX.set(tx);
        let home = pm3_home_dir_safe();
        remove_legacy_database(&home);
        let _ = STORE_TX.set(spawn_store(home.join("processes"), processes));
        rx
    }

    pub fn get_metrics_handle() -> mpsc::Sender<MetricsLog> {
        GLOBAL_TX
            .get()
            .expect("MetricsService::init() not called")
            .clone()
    }

    async fn send(msg: StoreMsg) -> anyhow::Result<()> {
        store_tx()?
            .send(msg)
            .await
            .map_err(|_| anyhow::anyhow!("metrics store stopped"))
    }

    pub async fn sync_new_process(process: (u64, String)) -> anyhow::Result<()> {
        Self::send(StoreMsg::Sync {
            processes: vec![process],
            full: false,
        })
        .await
    }

    pub async fn sync_processes(processes: Vec<(u64, String)>) -> anyhow::Result<()> {
        Self::send(StoreMsg::Sync {
            processes,
            full: true,
        })
        .await
    }

    pub async fn forget(external_id: u64) -> anyhow::Result<()> {
        Self::send(StoreMsg::Forget(external_id)).await
    }

    /// Samples for one process (by runner id) with `ts >= since`, oldest first.
    pub async fn history(external_id: u64, since: i64) -> anyhow::Result<Vec<MetricsPoint>> {
        let (reply, rx) = oneshot::channel();
        Self::send(StoreMsg::History {
            id: external_id,
            since,
            reply,
        })
        .await?;
        rx.await
            .map_err(|_| anyhow::anyhow!("metrics store stopped"))?
    }

    /// Every process the store knows, as (id, name).
    #[cfg_attr(not(feature = "http-api"), allow(dead_code))]
    pub async fn processes() -> anyhow::Result<Vec<(u64, String)>> {
        let (reply, rx) = oneshot::channel();
        Self::send(StoreMsg::List { reply }).await?;
        rx.await
            .map_err(|_| anyhow::anyhow!("metrics store stopped"))
    }

    pub async fn dispatch(mut rx: mpsc::Receiver<MetricsLog>) {
        let Ok(store) = store_tx().cloned() else {
            return;
        };
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut batch: Vec<Sample> = Vec::with_capacity(64);

        loop {
            select! {
                _ = tick.tick() => {
                    if !batch.is_empty() {
                        let _ = store.send(StoreMsg::Batch(std::mem::take(&mut batch))).await;
                    }
                }
                msg = rx.recv() => match msg {
                    Some(log) => batch.push(Sample {
                        id: log.external_id,
                        point: MetricsPoint {
                            ts: now_unix_secs(),
                            cpu_x10: (log.cpu_usage * 10.0).round().clamp(0.0, 65535.0) as u16,
                            mem_kib: ((log.memory_usage + 512) / 1024).min(u32::MAX as u64) as u32,
                        },
                    }),
                    None => {
                        if !batch.is_empty() {
                            let _ = store.send(StoreMsg::Batch(std::mem::take(&mut batch))).await;
                        }
                        let _ = store.send(StoreMsg::Shutdown).await;
                        break;
                    }
                }
            }
        }
    }
}

/// Metrics history before 0.3.0 lived in SQLite; it is not carried over.
fn remove_legacy_database(home: &Path) {
    let mut removed = false;
    for name in [
        "metrics.db",
        "metrics.db-wal",
        "metrics.db-shm",
        "metrics.db-journal",
    ] {
        removed |= std::fs::remove_file(home.join(name)).is_ok();
    }
    if removed {
        println!(
            "[pm3] removed the old SQLite metrics database (metrics now live in processes/NAME/{FILE_NAME})"
        );
    }
}

/// One process's ring file.
pub struct RingFile {
    file: File,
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

fn header() -> [u8; HEADER_LEN as usize] {
    let mut h = [0u8; HEADER_LEN as usize];
    h[..4].copy_from_slice(MAGIC);
    h[4] = VERSION;
    h[8..12].copy_from_slice(&SLOTS.to_le_bytes());
    h[12..16].copy_from_slice(&1u32.to_le_bytes());
    h
}

impl RingFile {
    /// Opens the file for writing, creating it (or replacing one with another
    /// layout) as needed.
    pub fn open_or_create(path: &Path) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        let mut current = [0u8; HEADER_LEN as usize];
        let valid = file.metadata()?.len() == FILE_LEN
            && read_at(&file, &mut current, 0).is_ok()
            && current == header();
        if !valid {
            file.set_len(0)?;
            // Sparse: only written pages take disk space.
            file.set_len(FILE_LEN)?;
            write_at(&file, &header(), 0)?;
        }
        Ok(Self { file })
    }

    /// Opens an existing file for reading; `None` if there is none (yet).
    pub fn open_existing(path: &Path) -> io::Result<Option<Self>> {
        let file = match File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut current = [0u8; HEADER_LEN as usize];
        if file.metadata()?.len() != FILE_LEN
            || read_at(&file, &mut current, 0).is_err()
            || current != header()
        {
            return Ok(None);
        }
        Ok(Some(Self { file }))
    }

    pub fn write(&self, p: &MetricsPoint) -> io::Result<()> {
        let Ok(ts) = u32::try_from(p.ts) else {
            return Ok(());
        };
        let slot = (ts % SLOTS) as u64;
        write_at(&self.file, &p.cpu_x10.to_le_bytes(), CPU_COL + slot * 2)?;
        write_at(&self.file, &p.mem_kib.to_le_bytes(), MEM_COL + slot * 4)?;
        // Written last: a slot counts only once its values are in place.
        write_at(&self.file, &ts.to_le_bytes(), TS_COL + slot * 4)
    }

    /// Reads `count` consecutive slots of one column starting at slot
    /// `first`, wrapping around the end of the ring.
    fn read_column(&self, col: u64, width: u64, first: u32, count: u32) -> io::Result<Vec<u8>> {
        let mut out = vec![0u8; (count as u64 * width) as usize];
        let head = count.min(SLOTS - first);
        let (a, b) = out.split_at_mut((head as u64 * width) as usize);
        read_at(&self.file, a, col + first as u64 * width)?;
        if !b.is_empty() {
            read_at(&self.file, b, col)?;
        }
        Ok(out)
    }

    /// Samples with `since <= ts <= now`, oldest first.
    pub fn read(&self, since: i64, now: i64) -> io::Result<Vec<MetricsPoint>> {
        let since = since.max(now - SLOTS as i64 + 1).max(1);
        if since > now || now > u32::MAX as i64 {
            return Ok(Vec::new());
        }
        let count = (now - since + 1) as u32;
        let first = (since as u32) % SLOTS;
        let ts = self.read_column(TS_COL, 4, first, count)?;
        let cpu = self.read_column(CPU_COL, 2, first, count)?;
        let mem = self.read_column(MEM_COL, 4, first, count)?;
        let mut points = Vec::new();
        for i in 0..count as usize {
            let expected = since as u32 + i as u32;
            let at = u32::from_le_bytes([ts[i * 4], ts[i * 4 + 1], ts[i * 4 + 2], ts[i * 4 + 3]]);
            if at != expected {
                continue;
            }
            points.push(MetricsPoint {
                ts: at as i64,
                cpu_x10: u16::from_le_bytes([cpu[i * 2], cpu[i * 2 + 1]]),
                mem_kib: u32::from_le_bytes([
                    mem[i * 4],
                    mem[i * 4 + 1],
                    mem[i * 4 + 2],
                    mem[i * 4 + 3],
                ]),
            });
        }
        Ok(points)
    }
}

struct Store {
    name: String,
    path: PathBuf,
    ring: Option<RingFile>,
}

fn spawn_store(dir: PathBuf, initial: Vec<(u64, String)>) -> mpsc::Sender<StoreMsg> {
    let (tx, mut rx) = mpsc::channel::<StoreMsg>(64);
    let spawned = std::thread::Builder::new()
        .name("pm3-metrics".into())
        .spawn(move || {
            let path_of = |name: &str| dir.join(name).join(FILE_NAME);
            let store = |name: String| Store {
                path: path_of(&name),
                name,
                ring: None,
            };
            let mut stores: HashMap<u64, Store> = initial
                .into_iter()
                .map(|(id, name)| (id, store(name)))
                .collect();

            while let Some(msg) = rx.blocking_recv() {
                match msg {
                    StoreMsg::Batch(rows) => {
                        for row in rows {
                            let Some(s) = stores.get_mut(&row.id) else {
                                // A sample of a process deleted meanwhile.
                                continue;
                            };
                            if s.ring.is_none() {
                                match RingFile::open_or_create(&s.path) {
                                    Ok(ring) => s.ring = Some(ring),
                                    Err(e) => {
                                        eprintln!("[pm3] metrics file {}: {e}", s.path.display());
                                        continue;
                                    }
                                }
                            }
                            if let Some(ring) = &s.ring
                                && let Err(e) = ring.write(&row.point)
                            {
                                eprintln!("[pm3] metrics write for {}: {e}", s.name);
                                s.ring = None;
                            }
                        }
                    }
                    StoreMsg::Sync { processes, full } => {
                        if full {
                            stores.clear();
                        }
                        for (id, name) in processes {
                            let same = stores.get(&id).is_some_and(|s| s.name == name);
                            if !same {
                                stores.insert(id, store(name));
                            }
                        }
                    }
                    StoreMsg::Forget(id) => {
                        if let Some(s) = stores.remove(&id) {
                            drop(s.ring);
                            match std::fs::remove_file(&s.path) {
                                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                                    eprintln!("[pm3] cannot remove {}: {e}", s.path.display());
                                }
                                _ => {}
                            }
                        }
                    }
                    StoreMsg::History { id, since, reply } => {
                        let result = match stores.get(&id) {
                            None => Err(anyhow::anyhow!("no metrics for process {id}")),
                            Some(s) => match RingFile::open_existing(&s.path) {
                                Ok(Some(ring)) => ring
                                    .read(since, now_unix_secs())
                                    .map_err(anyhow::Error::from),
                                Ok(None) => Ok(Vec::new()),
                                Err(e) => Err(e.into()),
                            },
                        };
                        let _ = reply.send(result);
                    }
                    StoreMsg::List { reply } => {
                        let mut all: Vec<(u64, String)> =
                            stores.iter().map(|(id, s)| (*id, s.name.clone())).collect();
                        all.sort();
                        let _ = reply.send(all);
                    }
                    StoreMsg::Shutdown => break,
                }
            }
        });
    if let Err(e) = spawned {
        eprintln!("[pm3] cannot start the metrics thread: {e}");
    }
    tx
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_else(|_| Duration::from_secs(0))
        .as_secs() as i64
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

    #[test]
    fn samples_round_trip_and_gaps_are_skipped() {
        let path = temp_file();
        let ring = RingFile::open_or_create(&path).unwrap();
        let now = 1_700_000_000;
        ring.write(&p(now - 2, 125, 2048)).unwrap();
        ring.write(&p(now, 7, 1024)).unwrap();
        assert_eq!(
            ring.read(now - 10, now).unwrap(),
            [p(now - 2, 125, 2048), p(now, 7, 1024)]
        );
        assert_eq!(ring.read(now - 1, now).unwrap(), [p(now, 7, 1024)]);
        // Reopening keeps the data; the file has its fixed size.
        drop(ring);
        let ring = RingFile::open_existing(&path).unwrap().unwrap();
        assert_eq!(ring.read(now - 2, now).unwrap().len(), 2);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), FILE_LEN);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn old_samples_are_overwritten_and_reads_wrap_around() {
        let path = temp_file();
        let ring = RingFile::open_or_create(&path).unwrap();
        let day = SLOTS as i64;
        // Slot of `base` is the last one, so a read across it wraps.
        let base = day * 20_000 - 1;
        ring.write(&p(base - day, 1, 1)).unwrap(); // same slot, a day older
        ring.write(&p(base, 2, 2)).unwrap();
        ring.write(&p(base + 1, 3, 3)).unwrap();
        assert_eq!(
            ring.read(base - 5, base + 1).unwrap(),
            [p(base, 2, 2), p(base + 1, 3, 3)]
        );
        // A day-old sample in a slot that was not overwritten is not returned.
        ring.write(&p(base + 5 - day, 9, 9)).unwrap();
        assert!(ring.read(base + 5, base + 5).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_file_with_another_layout_is_replaced() {
        let path = temp_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"not a metrics file").unwrap();
        assert!(RingFile::open_existing(&path).unwrap().is_none());
        let ring = RingFile::open_or_create(&path).unwrap();
        assert!(ring.read(1, 100).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
