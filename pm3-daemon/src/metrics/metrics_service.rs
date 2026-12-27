//! Per-second CPU and memory samples, kept for 24 hours per process in the
//! ring files of [`super::ring`]. One thread owns all files; reads go
//! through it too.

use crate::utils::pm3_safe_dir::pm3_home_dir_safe;
use std::collections::HashMap;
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

pub use super::ring::{FILE_NAME, MetricsPoint, RingFile};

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
