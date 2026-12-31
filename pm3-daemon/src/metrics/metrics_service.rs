//! The metrics history: CPU and memory of each process copy, and of the
//! server, in the tiered files of [`super::ring`] (seconds for a day, minutes
//! for 30 days, 15 minutes for 400 days unless `pm3.kdl` or the entity says
//! otherwise). One thread owns all files; reads go through it too.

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

pub use super::ring::{Bucket, FILE_NAME, Found, MetricsPoint, Tier, TieredFile};

/// The id the server's own history is kept under.
pub const SERVER_ID: u64 = u64::MAX;

/// A process copy whose history is kept.
#[derive(Debug, Clone, PartialEq)]
pub struct Tracked {
    pub id: u64,
    /// `NAME`, or `NAME/instances/K`: its directory in `processes/`.
    pub name: String,
    pub tiers: Vec<Tier>,
}

/// The tiers of a file: an entity's own, else pm3.kdl's, else the defaults.
pub fn ring_tiers(own: Option<&[pm3_common::watch::Tier]>) -> Vec<Tier> {
    let tiers = match own {
        Some(t) => t,
        None => crate::daemon_config::settings().metrics.tiers(),
    };
    tiers
        .iter()
        .map(|t| Tier {
            step: t.step_s,
            slots: t.slots() as u32,
        })
        .collect()
}

fn label(tiers: &[Tier]) -> String {
    let t: Vec<pm3_common::watch::Tier> = tiers
        .iter()
        .map(|t| pm3_common::watch::Tier {
            step_s: t.step,
            keep_s: t.keep(),
        })
        .collect();
    pm3_common::watch::tiers_label(&t)
}

/// The answer to a read: the step of its points, and the points.
pub type Series = (u32, Vec<Bucket>);

enum StoreMsg {
    Batch(Vec<Sample>),
    /// `full`: these are all the processes now (after restore/revive).
    Sync {
        processes: Vec<Tracked>,
        full: bool,
    },
    /// A deleted process: its file is removed.
    Forget(u64),
    Query {
        id: u64,
        since: i64,
        until: i64,
        step: u32,
        reply: oneshot::Sender<anyhow::Result<Series>>,
    },
    #[cfg_attr(not(feature = "http-api"), allow(dead_code))]
    List {
        reply: oneshot::Sender<Vec<(u64, String)>>,
    },
    /// Write the points in progress and stop.
    Shutdown(oneshot::Sender<()>),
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
    pub fn init(processes: Vec<Tracked>) -> mpsc::Receiver<MetricsLog> {
        let (tx, rx) = mpsc::channel(256);
        let _ = GLOBAL_TX.set(tx);
        let home = pm3_home_dir_safe();
        remove_legacy_database(&home);
        let _ = STORE_TX.set(spawn_store(home, processes));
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

    /// A new copy, or one whose tiers changed (its file is rebuilt).
    pub async fn sync_new_process(process: Tracked) -> anyhow::Result<()> {
        Self::send(StoreMsg::Sync {
            processes: vec![process],
            full: false,
        })
        .await
    }

    pub async fn sync_processes(processes: Vec<Tracked>) -> anyhow::Result<()> {
        Self::send(StoreMsg::Sync {
            processes,
            full: true,
        })
        .await
    }

    pub async fn forget(external_id: u64) -> anyhow::Result<()> {
        Self::send(StoreMsg::Forget(external_id)).await
    }

    /// Points of one copy (by runner id; [`SERVER_ID`] for the server) in
    /// `[since, until]` at about `step` seconds each, oldest first.
    pub async fn query(id: u64, since: i64, until: i64, step: u32) -> anyhow::Result<Series> {
        let (reply, rx) = oneshot::channel();
        Self::send(StoreMsg::Query {
            id,
            since,
            until,
            step,
            reply,
        })
        .await?;
        rx.await
            .map_err(|_| anyhow::anyhow!("metrics store stopped"))?
    }

    /// One-second samples of one copy since `since` (the HTTP API).
    #[cfg_attr(not(feature = "http-api"), allow(dead_code))]
    pub async fn history(external_id: u64, since: i64) -> anyhow::Result<Vec<MetricsPoint>> {
        let (_, points) = Self::query(external_id, since, now_unix_secs(), 1).await?;
        Ok(points
            .into_iter()
            .map(|b| MetricsPoint {
                ts: b.ts,
                cpu_x10: b.cpu_avg,
                mem_kib: b.mem_avg,
            })
            .collect())
    }

    /// Every process the store knows, as (id, name).
    #[cfg_attr(not(feature = "http-api"), allow(dead_code))]
    pub async fn processes() -> anyhow::Result<Vec<(u64, String)>> {
        let (reply, rx) = oneshot::channel();
        Self::send(StoreMsg::List { reply }).await?;
        rx.await
            .map_err(|_| anyhow::anyhow!("metrics store stopped"))
    }

    /// Writes the points in progress (at most 5 s).
    pub async fn shutdown() {
        let (reply, rx) = oneshot::channel();
        if Self::send(StoreMsg::Shutdown(reply)).await.is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(5), rx).await;
        }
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
    tiers: Vec<Tier>,
    file: Option<TieredFile>,
    /// Its file could not be rebuilt for the new tiers (no room, most
    /// often): nothing is written until a try, once a minute, succeeds.
    blocked: Option<i64>,
}

impl Store {
    fn new(home: &Path, t: Tracked) -> Self {
        let path = if t.id == SERVER_ID {
            home.join("server").join(FILE_NAME)
        } else {
            home.join("processes").join(&t.name).join(FILE_NAME)
        };
        Self {
            name: t.name,
            path,
            tiers: t.tiers,
            file: None,
            blocked: None,
        }
    }

    fn flush(&self) {
        if let Some(f) = &self.file
            && let Err(e) = f.flush()
        {
            eprintln!("[pm3] metrics of {}: {e}", self.name);
        }
    }

    /// Rebuilds a file of another layout for this store's tiers; false when
    /// it could not be.
    fn migrate(&mut self, now: i64) -> bool {
        let found = match super::ring::inspect(&self.path) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("[pm3] metrics file {}: {e}", self.path.display());
                return false;
            }
        };
        let from = match &found {
            Found::V1 => "the 0.8.0 layout (1s/24h)".to_string(),
            Found::V2(t) if *t != self.tiers => label(t),
            _ => return true,
        };
        let need = super::ring::file_len(&self.tiers);
        if let Some(dir) = self.path.parent()
            && let Err(e) = crate::disk::ensure_room(dir, need, "a metrics file")
        {
            eprintln!("[pm3] metrics of {} keep {from} for now: {e:#}", self.name);
            return false;
        }
        let started = std::time::Instant::now();
        match TieredFile::rebuild(&self.path, &self.tiers, now) {
            Ok(points) => {
                println!(
                    "[pm3] metrics of {}: {from} -> {}, {points} points kept ({} ms)",
                    self.name,
                    label(&self.tiers),
                    started.elapsed().as_millis()
                );
                true
            }
            Err(e) => {
                eprintln!(
                    "[pm3] metrics of {}: cannot rebuild {}: {e}",
                    self.name,
                    self.path.display()
                );
                false
            }
        }
    }

    /// Marks the store blocked while its file cannot be rebuilt.
    fn try_migrate(&mut self, now: i64) -> bool {
        let ok = self.migrate(now);
        self.blocked = (!ok).then_some(now);
        ok
    }

    fn push(&mut self, p: &MetricsPoint) {
        if let Some(since) = self.blocked
            && (p.ts < since.saturating_add(60) || !self.try_migrate(p.ts))
        {
            return;
        }
        if self.file.is_none() {
            if !self.try_migrate(p.ts) {
                return;
            }
            match TieredFile::open(&self.path, &self.tiers, p.ts) {
                Ok(f) => self.file = Some(f),
                Err(e) => {
                    eprintln!("[pm3] metrics file {}: {e}", self.path.display());
                    return;
                }
            }
        }
        if let Some(f) = &mut self.file
            && let Err(e) = f.push(p)
        {
            eprintln!("[pm3] metrics write for {}: {e}", self.name);
            self.file = None;
        }
    }

    fn query(&self, since: i64, until: i64, step: u32) -> anyhow::Result<Series> {
        let now = now_unix_secs();
        if let Some(f) = &self.file {
            return Ok(f.query(since, until, step, now)?);
        }
        match TieredFile::open_existing(&self.path, &self.tiers)? {
            Some(f) => Ok(f.query(since, until, step, now)?),
            None => Ok((step.max(1), Vec::new())),
        }
    }
}

fn spawn_store(home: PathBuf, initial: Vec<Tracked>) -> mpsc::Sender<StoreMsg> {
    let (tx, mut rx) = mpsc::channel::<StoreMsg>(64);
    let spawned = std::thread::Builder::new()
        .name("pm3-metrics".into())
        .spawn(move || {
            let server = Tracked {
                id: SERVER_ID,
                name: "server".into(),
                tiers: ring_tiers(None),
            };
            let mut stores: HashMap<u64, Store> = initial
                .into_iter()
                .chain([server.clone()])
                .map(|t| (t.id, Store::new(&home, t)))
                .collect();
            // Files of 0.8.0, or of other tiers, are rebuilt before the
            // first read.
            let now = now_unix_secs();
            for s in stores.values_mut() {
                s.try_migrate(now);
            }

            while let Some(msg) = rx.blocking_recv() {
                match msg {
                    StoreMsg::Batch(rows) => {
                        for row in rows {
                            // A sample of a process deleted meanwhile is dropped.
                            if let Some(s) = stores.get_mut(&row.id) {
                                s.push(&row.point);
                            }
                        }
                    }
                    StoreMsg::Sync { processes, full } => {
                        let now = now_unix_secs();
                        if full {
                            stores.retain(|id, s| {
                                let keep = *id == SERVER_ID
                                    || processes.iter().any(|p| p.id == *id && p.name == s.name);
                                if !keep {
                                    s.flush();
                                }
                                keep
                            });
                        }
                        for t in processes {
                            let same = stores
                                .get(&t.id)
                                .is_some_and(|s| s.name == t.name && s.tiers == t.tiers);
                            if same {
                                continue;
                            }
                            let id = t.id;
                            if let Some(old) = stores.remove(&id) {
                                old.flush();
                            }
                            let mut s = Store::new(&home, t);
                            s.try_migrate(now);
                            stores.insert(id, s);
                        }
                    }
                    StoreMsg::Forget(id) => {
                        if let Some(s) = stores.remove(&id) {
                            drop(s.file);
                            match std::fs::remove_file(&s.path) {
                                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                                    eprintln!("[pm3] cannot remove {}: {e}", s.path.display());
                                }
                                _ => {}
                            }
                        }
                    }
                    StoreMsg::Query {
                        id,
                        since,
                        until,
                        step,
                        reply,
                    } => {
                        let result = match stores.get(&id) {
                            None => Err(anyhow::anyhow!("no metrics for process {id}")),
                            Some(s) => s.query(since, until, step),
                        };
                        let _ = reply.send(result);
                    }
                    StoreMsg::List { reply } => {
                        let mut all: Vec<(u64, String)> = stores
                            .iter()
                            .filter(|(id, _)| **id != SERVER_ID)
                            .map(|(id, s)| (*id, s.name.clone()))
                            .collect();
                        all.sort();
                        let _ = reply.send(all);
                    }
                    StoreMsg::Shutdown(done) => {
                        for s in stores.values() {
                            s.flush();
                        }
                        let _ = done.send(());
                        break;
                    }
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
