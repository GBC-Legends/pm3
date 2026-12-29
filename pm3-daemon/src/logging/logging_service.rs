use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::fs;
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::logging::logging_instance::{LogMsg, LoggingInstance};
use crate::logging::logging_rotator::LogFile;
use crate::logging::logging_subscription::{LoggingSubscription, LoggingSubscriptionAction};
use crate::logging::{LogChunk, ProcLogMeta, StreamKind};
use crate::models::pm3_config::PmProcessConfig;
use crate::utils::pm3_safe_dir;

pub struct LoggingService;

static GLOBAL_TX: OnceLock<Mutex<Option<mpsc::Sender<LogMsg>>>> = OnceLock::new();
static READERS: OnceLock<Mutex<JoinSet<std::io::Result<()>>>> = OnceLock::new();
pub static IDX_TO_META: OnceLock<Mutex<HashMap<u64, ProcLogMeta>>> = OnceLock::new();

/// Chunks of at most 8 KiB read from application pipes and not yet buffered.
const LOG_QUEUE_LEN: usize = 64;
/// A process's buffered output is written out once it reaches this size.
const MAX_BUF_PER_PROC: usize = 64 * 1024;
const FLUSH_SECS: u64 = 15;
const BASE_BUF_CAP: usize = 4096;
const CHUNK_SIZE: usize = 8192;
/// `pm3 logs` looks back at most this far into a log file.
const MAX_TAIL_BYTES: u64 = 16 * 1024 * 1024;
/// A line still unfinished after this long is sent to readers as it is.
const PARTIAL_WAIT: Duration = Duration::from_millis(200);

type FileCache = HashMap<u64, (Option<LogFile>, Option<LogFile>)>;
type BufCache = HashMap<u64, (Vec<u8>, Vec<u8>)>;
type Activity15s = HashMap<u64, (u64, u64)>;

/// Output not yet sent to `pm3 logs` readers because its last line is not
/// finished, with the time that line started.
#[derive(Default)]
struct Partial {
    bytes: Vec<u8>,
    since: Option<Instant>,
}
type Partials = HashMap<(u64, StreamKind), Partial>;
/// Streams whose last byte written was not a newline.
type MidLine = HashSet<(u64, StreamKind)>;

/// Output as it goes into the files: a line from pm3 starts on a line of its
/// own, and with `log-timestamps` each line starts with the local time.
fn shape_output(mid_line: &mut MidLine, msg: &LogMsg, timestamps: bool) -> Vec<u8> {
    let key = (msg.idx, msg.stream);
    let mut at_start = !mid_line.contains(&key);
    let mut out = Vec::with_capacity(msg.bytes.len() + 40);
    if msg.note && !at_start {
        out.push(b'\n');
        at_start = true;
    }
    if timestamps {
        let stamp = format!("{} ", pm3_common::time::local_iso8601(unix_ms() as i64));
        for line in msg.bytes.split_inclusive(|&b| b == b'\n') {
            if at_start {
                out.extend_from_slice(stamp.as_bytes());
            }
            out.extend_from_slice(line);
            at_start = line.ends_with(b"\n");
        }
    } else {
        out.extend_from_slice(&msg.bytes);
        if !msg.bytes.is_empty() {
            at_start = msg.bytes.ends_with(b"\n");
        }
    }
    if at_start {
        mid_line.remove(&key);
    } else {
        mid_line.insert(key);
    }
    out
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Sends whole lines (one or more) of process `idx` to its readers as
/// `<idx> <stream>@<unix_ms> <text>`.
fn offer_lines(subs: &mut [LoggingSubscription], idx: u64, stream: StreamKind, bytes: &[u8]) {
    let line = format!(
        "{idx} {}@{} {}",
        stream.name(),
        unix_ms(),
        String::from_utf8_lossy(bytes)
    );
    for sub in subs.iter_mut().filter(|sub| sub.programs.contains(&idx)) {
        sub.offer(idx, &line);
    }
}

/// Adds output to the reader-side buffer and sends every finished line. An
/// unfinished line waits for the rest, unless it is already a chunk long.
fn frame_output(
    subs: &mut [LoggingSubscription],
    partials: &mut Partials,
    idx: u64,
    stream: StreamKind,
    bytes: &[u8],
    now: Instant,
) {
    let partial = partials.entry((idx, stream)).or_default();
    partial.bytes.extend_from_slice(bytes);
    if let Some(pos) = partial.bytes.iter().rposition(|&b| b == b'\n') {
        let rest = partial.bytes.split_off(pos + 1);
        let lines = std::mem::replace(&mut partial.bytes, rest);
        offer_lines(subs, idx, stream, &lines);
        partial.since = None;
    }
    if partial.bytes.len() >= CHUNK_SIZE {
        offer_lines(subs, idx, stream, &partial.bytes);
        partial.bytes.clear();
        partial.since = None;
    }
    if !partial.bytes.is_empty() && partial.since.is_none() {
        partial.since = Some(now);
    }
}

/// Sends lines that stayed unfinished for `PARTIAL_WAIT`; returns when the
/// next one is due.
fn flush_partials(
    subs: &mut [LoggingSubscription],
    partials: &mut Partials,
    now: Instant,
) -> Option<Instant> {
    let mut next: Option<Instant> = None;
    for (&(idx, stream), partial) in partials.iter_mut() {
        let Some(since) = partial.since else { continue };
        if since + PARTIAL_WAIT <= now {
            offer_lines(subs, idx, stream, &partial.bytes);
            partial.bytes.clear();
            partial.since = None;
        } else {
            let due = since + PARTIAL_WAIT;
            next = Some(next.map_or(due, |n| n.min(due)));
        }
    }
    partials.retain(|_, p| !p.bytes.is_empty());
    next
}

impl LoggingService {
    pub fn init() -> (
        mpsc::Receiver<LogMsg>,
        mpsc::Sender<LoggingSubscriptionAction>,
        mpsc::Receiver<LoggingSubscriptionAction>,
    ) {
        if GLOBAL_TX.get().is_some() {
            panic!("LoggingService::init() called more than once");
        }

        let (tx, rx) = mpsc::channel::<LogMsg>(LOG_QUEUE_LEN);
        let (logs_tx, logs_rx) = mpsc::channel::<LoggingSubscriptionAction>(2);
        let _ = GLOBAL_TX.set(Mutex::new(Some(tx)));
        let _ = READERS.set(Mutex::new(JoinSet::new()));
        let _ = IDX_TO_META.set(Mutex::new(HashMap::new()));

        (rx, logs_tx, logs_rx)
    }

    fn reset_or_shrink(buf: &mut Vec<u8>) {
        buf.clear();
        if buf.capacity() > 2 * MAX_BUF_PER_PROC {
            buf.shrink_to(BASE_BUF_CAP);
        }
    }

    /// The directory of a process's logs: its `log-dir`, or
    /// `~/.pm3/processes/NAME`; instance k > 0 of a cluster uses
    /// `instances/k` inside it. A database keeps them with its state:
    /// `<state>/logs`.
    pub fn log_dir(cfg: &PmProcessConfig) -> PathBuf {
        let k = cfg.instance.filter(|k| *k > 0);
        match (&cfg.log_dir, k) {
            (Some(dir), None) => dir.clone(),
            (Some(dir), Some(k)) => dir.join("instances").join(k.to_string()),
            (None, _) if cfg.kind == pm3_common::config::Kind::Database => {
                crate::databases::state_dir(&crate::databases::project_of(cfg), &cfg.proc_name)
                    .join("logs")
            }
            (None, _) => pm3_safe_dir::pm3_home_dir_safe()
                .join("processes")
                .join(cfg.state_name()),
        }
    }

    /// Where a process's current stdout and stderr logs are.
    pub fn log_paths(cfg: &PmProcessConfig) -> (PathBuf, PathBuf) {
        let logs_dir = Self::log_dir(cfg);
        (logs_dir.join("stdout.log"), logs_dir.join("stderr.log"))
    }

    /// Writes a line from pm3 into a process's stdout log (and to whoever
    /// follows it).
    pub async fn note(idx: u64, text: &str) {
        let tx = GLOBAL_TX
            .get()
            .and_then(|tx| tx.lock().ok().and_then(|tx| tx.clone()));
        if let Some(tx) = tx {
            let _ = tx
                .send(LogMsg {
                    idx,
                    stream: StreamKind::Stdout,
                    bytes: format!("{text}\n").into_bytes(),
                    note: true,
                })
                .await;
        }
    }

    fn timestamps(idx: u64) -> bool {
        IDX_TO_META
            .get()
            .and_then(|m| m.lock().ok())
            .and_then(|m| m.get(&idx).map(|meta| meta.timestamps))
            .unwrap_or(false)
    }

    fn init_paths(idx: u64, cfg: &PmProcessConfig) -> std::io::Result<(PathBuf, PathBuf)> {
        let mut map = IDX_TO_META
            .get()
            .ok_or_else(|| std::io::Error::other("log service is not initialized"))?
            .lock()
            .map_err(|_| std::io::Error::other("log path registry poisoned"))?;

        let (stdout_path, stderr_path) = Self::log_paths(cfg);

        map.insert(
            idx,
            ProcLogMeta {
                proc_name: cfg.proc_name.clone(),
                stdout_path: stdout_path.clone(),
                stderr_path: stderr_path.clone(),
                max_log_size: cfg.max_log_size,
                timestamps: cfg.log_timestamps,
            },
        );
        Ok((stdout_path, stderr_path))
    }

    fn ensure_paths(idx: u64) -> Option<(PathBuf, PathBuf)> {
        let map = IDX_TO_META.get()?.lock().ok()?;
        map.get(&idx)
            .map(|meta| (meta.stdout_path.clone(), meta.stderr_path.clone()))
    }

    fn forget_paths(idx: u64) {
        if let Some(mut map) = IDX_TO_META.get().and_then(|m| m.lock().ok()) {
            map.remove(&idx);
        }
    }

    async fn ensure_exists_or_reopen(
        idx: u64,
        stdout_path: &PathBuf,
        stderr_path: &PathBuf,
        file_cache: &mut FileCache,
    ) {
        let out_exists = tokio::fs::try_exists(stdout_path).await.unwrap_or(false);
        let err_exists = tokio::fs::try_exists(stderr_path).await.unwrap_or(false);

        if !out_exists || !err_exists {
            eprintln!(
                "[pm3][{}][warn] log file missing (stdout_exists={}, stderr_exists={}) -> reopening",
                idx, out_exists, err_exists
            );
            if let Some((out_f, err_f)) = file_cache.get_mut(&idx) {
                if !out_exists {
                    *out_f = None;
                }
                if !err_exists {
                    *err_f = None;
                }
            }
        }
    }

    async fn ensure_file_handles(
        idx: u64,
        stdout_path: &PathBuf,
        stderr_path: &PathBuf,
        file_cache: &mut FileCache,
    ) -> bool {
        let entry = file_cache.entry(idx).or_insert((None, None));
        if entry.0.is_some() && entry.1.is_some() {
            return true;
        }

        if let Some(parent) = stdout_path.parent()
            && let Err(e) = fs::create_dir_all(parent).await
        {
            eprintln!("create_dir_all error ({}): {}", idx, e);
            return false;
        }

        for (slot, path, stream) in [
            (&mut entry.0, stdout_path, "stdout"),
            (&mut entry.1, stderr_path, "stderr"),
        ] {
            if slot.is_none() {
                match LogFile::open(path).await {
                    Ok(f) => *slot = Some(f),
                    Err(e) => {
                        eprintln!("open {stream} log error ({}): {}", idx, e);
                        return false;
                    }
                }
            }
        }

        true
    }

    /// Writes a process's buffered output. `check_missing` (on the periodic
    /// tick) first reopens log files that were deleted or moved away.
    async fn flush_proc(
        idx: u64,
        buf_cache: &mut BufCache,
        file_cache: &mut FileCache,
        check_missing: bool,
    ) -> anyhow::Result<()> {
        let Some((out_buf, err_buf)) = buf_cache.get_mut(&idx) else {
            return Ok(());
        };

        if out_buf.is_empty() && err_buf.is_empty() {
            return Ok(());
        }

        let Some((stdout_path, stderr_path)) = Self::ensure_paths(idx) else {
            // Late output of a deleted process.
            buf_cache.remove(&idx);
            return Ok(());
        };

        if check_missing {
            Self::ensure_exists_or_reopen(idx, &stdout_path, &stderr_path, file_cache).await;
        }

        if !Self::ensure_file_handles(idx, &stdout_path, &stderr_path, file_cache).await {
            anyhow::bail!("cannot open log files for process {idx}");
        }

        let Some((out_f_opt, err_f_opt)) = file_cache.get_mut(&idx) else {
            anyhow::bail!("missing log handles for process {idx}");
        };

        if !out_buf.is_empty() {
            if let Err(e) = Self::write_with_rotation(idx, &stdout_path, out_f_opt, out_buf).await {
                eprintln!("stdout write/rotate error ({}): {} -> will reopen", idx, e);
                *out_f_opt = None;
                return Err(e);
            }

            Self::reset_or_shrink(out_buf);
        }

        if !err_buf.is_empty() {
            if let Err(e) = Self::write_with_rotation(idx, &stderr_path, err_f_opt, err_buf).await {
                eprintln!("stderr write/rotate error ({}): {} -> will reopen", idx, e);
                *err_f_opt = None;
                return Err(e);
            }

            Self::reset_or_shrink(err_buf);
        }
        Ok(())
    }

    async fn flush_all(
        buf_cache: &mut BufCache,
        file_cache: &mut FileCache,
        check_missing: bool,
    ) -> anyhow::Result<()> {
        let procs: Vec<u64> = buf_cache.keys().cloned().collect();
        let mut failure = None;
        for proc_idx in procs {
            if let Err(error) =
                Self::flush_proc(proc_idx, buf_cache, file_cache, check_missing).await
            {
                eprintln!("[pm3] log flush failed for {proc_idx}: {error:#}");
                failure = Some(error);
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn close_idle_fds(file_cache: &mut FileCache, activity_15s: &mut Activity15s) {
        let procs: Vec<u64> = activity_15s.keys().cloned().collect();

        for proc_idx in procs {
            let (out_b, err_b) = activity_15s.get(&proc_idx).copied().unwrap_or((0, 0));

            if out_b == 0 && err_b == 0 {
                file_cache.remove(&proc_idx);
                activity_15s.remove(&proc_idx);
                continue;
            }

            if let Some((out_f, err_f)) = file_cache.get_mut(&proc_idx) {
                if out_b == 0 {
                    *out_f = None;
                }
                if err_b == 0 {
                    *err_f = None;
                }
            }

            activity_15s.insert(proc_idx, (0, 0));
        }
    }

    /// Where the last `lines` lines of a `size`-byte file start, looking back
    /// at most `MAX_TAIL_BYTES`. Only newlines are counted, so memory stays at
    /// one chunk however long the tail is.
    async fn tail_start(file: &mut File, size: u64, lines: usize) -> std::io::Result<u64> {
        let floor = size.saturating_sub(MAX_TAIL_BYTES);
        let mut pos = size;
        let mut newlines = 0usize;
        let mut chunk = vec![0u8; CHUNK_SIZE];
        while pos > floor {
            let n = CHUNK_SIZE.min((pos - floor) as usize);
            pos -= n as u64;
            file.seek(std::io::SeekFrom::Start(pos)).await?;
            file.read_exact(&mut chunk[..n]).await?;
            for i in (0..n).rev() {
                let at = pos + i as u64;
                // A trailing newline ends the last line; it does not start one.
                if chunk[i] == b'\n' && at + 1 != size {
                    newlines += 1;
                    if newlines == lines {
                        return Ok(at + 1);
                    }
                }
            }
        }
        Ok(floor)
    }

    /// Sends the last `lines` lines of one log file as `"<idx> <stream> <text>"`.
    /// Lines longer than a chunk arrive in pieces, as live output does.
    /// Returns false once the receiver is gone.
    async fn send_file_tail(
        idx: u64,
        stream: &str,
        path: &PathBuf,
        lines: usize,
        tx: &mpsc::Sender<anyhow::Result<LogChunk>>,
    ) -> bool {
        let Ok(mut file) = File::open(path).await else {
            return true;
        };
        let Ok(size) = file.metadata().await.map(|m| m.len()) else {
            return true;
        };
        if size == 0 {
            return true;
        }
        let Ok(start) = Self::tail_start(&mut file, size, lines).await else {
            return true;
        };
        if file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
            return true;
        }
        // Stop at the size seen now: anything written later arrives live.
        let mut reader = tokio::io::BufReader::new(file).take(size - start);
        let mut line = Vec::with_capacity(BASE_BUF_CAP);
        let mut skip_partial = start > 0 && start == size.saturating_sub(MAX_TAIL_BYTES);
        loop {
            line.clear();
            match (&mut reader)
                .take(CHUNK_SIZE as u64)
                .read_until(b'\n', &mut line)
                .await
            {
                Ok(0) | Err(_) => return true,
                Ok(_) => {}
            }
            if skip_partial {
                // The tail was cut by MAX_TAIL_BYTES mid-line.
                skip_partial = !line.ends_with(b"\n");
                continue;
            }
            let text = format!("{idx} {stream} {}", String::from_utf8_lossy(&line));
            if tx.send(Ok(LogChunk::Line(text))).await.is_err() {
                return false;
            }
        }
    }

    /// Sends the recent stdout, then stderr, of process `idx`. Runs in the
    /// reader's own task, so a large tail never stalls log writing.
    pub async fn send_tail(
        idx: u64,
        lines: usize,
        tx: &mpsc::Sender<anyhow::Result<LogChunk>>,
    ) -> bool {
        if lines == 0 {
            return true;
        }
        let Some((stdout_path, stderr_path)) = Self::ensure_paths(idx) else {
            return true;
        };
        Self::send_file_tail(idx, "stdout", &stdout_path, lines, tx).await
            && Self::send_file_tail(idx, "stderr", &stderr_path, lines, tx).await
    }

    pub async fn dispatch(
        mut rx: mpsc::Receiver<LogMsg>,
        logs_rx: mpsc::Receiver<LoggingSubscriptionAction>,
        mut shutdown: tokio::sync::oneshot::Receiver<()>,
    ) -> anyhow::Result<()> {
        let mut tick = tokio::time::interval(Duration::from_secs(FLUSH_SECS));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        let mut subs_channel_listener = logs_rx;
        let mut subscriptions_open = true;
        let mut closing = false;

        let mut file_cache: FileCache = HashMap::new();
        let mut buf_cache: BufCache = HashMap::new();
        let mut activity_15s: Activity15s = HashMap::new();
        let mut subs: Vec<LoggingSubscription> = Vec::new();
        let mut partials: Partials = HashMap::new();
        let mut partial_due: Option<Instant> = None;
        let mut mid_line: MidLine = HashSet::new();

        loop {
            tokio::select! {
                _ = &mut shutdown, if !closing => {
                    // Reject new messages, but drain everything already accepted.
                    rx.close();
                    closing = true;
                }
                msg = rx.recv() => {
                    match msg {
                        Some(mut msg) => {
                            let timestamps = Self::timestamps(msg.idx);
                            if msg.note || timestamps {
                                msg.bytes = shape_output(&mut mid_line, &msg, timestamps);
                            } else if msg.bytes.ends_with(b"\n") {
                                mid_line.remove(&(msg.idx, msg.stream));
                            } else if !msg.bytes.is_empty() {
                                mid_line.insert((msg.idx, msg.stream));
                            }
                            let n = msg.bytes.len() as u64;

                            let act = activity_15s.entry(msg.idx).or_insert((0,0));
                            match msg.stream {
                                StreamKind::Stdout => act.0 += n,
                                StreamKind::Stderr => act.1 += n,
                            }

                            let entry = buf_cache.entry(msg.idx).or_default();

                            match msg.stream {
                                StreamKind::Stdout => entry.0.extend_from_slice(&msg.bytes),
                                StreamKind::Stderr => entry.1.extend_from_slice(&msg.bytes),
                            }

                            let total = entry.0.len() + entry.1.len();
                            if total >= MAX_BUF_PER_PROC
                                && let Err(error) = Self::flush_proc(msg.idx, &mut buf_cache, &mut file_cache, false).await {
                                    eprintln!("[pm3] log flush failed: {error:#}");
                                }

                            // Frame lines only while someone follows this process.
                            if subs.iter().any(|sub| sub.programs.contains(&msg.idx)) {
                                let now = Instant::now();
                                frame_output(&mut subs, &mut partials, msg.idx, msg.stream, &msg.bytes, now);
                                if partial_due.is_none() && partials.get(&(msg.idx, msg.stream)).is_some_and(|p| !p.bytes.is_empty()) {
                                    partial_due = Some(now + PARTIAL_WAIT);
                                }
                            } else if !partials.is_empty() {
                                partials.remove(&(msg.idx, msg.stream));
                            }
                        }
                        None => {
                            Self::flush_all(&mut buf_cache, &mut file_cache, false).await?;
                            for (out, err) in file_cache.values_mut() {
                                for log in [out, err].into_iter().flatten() {
                                    log.file.flush().await?;
                                    log.file.sync_all().await?;
                                }
                            }
                            break;
                        }
                    }
                }
                sub = subs_channel_listener.recv(), if subscriptions_open => {
                    let Some(sub) = sub else {
                        subscriptions_open = false;
                        continue;
                    };

                    match sub {
                        LoggingSubscriptionAction::Subscribe { id, tx, programs } => {
                            println!("Subscription: id={}, programs={:?}", id, programs);
                            subs.push(LoggingSubscription { id, tx, programs, dropped: 0 });
                        }
                        LoggingSubscriptionAction::Unsubscribe { id } => {
                            println!("Unsubscribe: id={}", id);
                            subs.retain(|sub| sub.id != id);
                        }
                        LoggingSubscriptionAction::FlushNow { programs, done } => {
                            for idx in programs {
                                if let Err(error) = Self::flush_proc(idx, &mut buf_cache, &mut file_cache, false).await {
                                    eprintln!("[pm3] log flush failed for {idx}: {error:#}");
                                }
                            }
                            let _ = done.send(());
                        }
                        LoggingSubscriptionAction::Forget { idx } => {
                            if let Err(error) = Self::flush_proc(idx, &mut buf_cache, &mut file_cache, false).await {
                                eprintln!("[pm3] log flush failed for {idx}: {error:#}");
                            }
                            buf_cache.remove(&idx);
                            file_cache.remove(&idx);
                            activity_15s.remove(&idx);
                            partials.retain(|(i, _), _| *i != idx);
                            mid_line.retain(|(i, _)| *i != idx);
                            Self::forget_paths(idx);
                            // Dropping a reader's sender ends its stream.
                            subs.retain_mut(|sub| !(sub.programs.remove(&idx) && sub.programs.is_empty()));
                        }
                        LoggingSubscriptionAction::Truncate { id, programs, oneshot_tx } => {
                            println!("Truncate: id={}", id);
                            let mut programs_with_ids = HashSet::with_capacity(programs.len());
                            let mut cnt = 0;

                            for program in &programs {
                                let idx = match program.parse::<u64>() {
                                    Ok(idx) => idx,
                                    Err(_) => continue,
                                };

                                programs_with_ids.insert(idx);
                            }

                            for idx in programs_with_ids {
                                buf_cache.remove(&idx);

                                file_cache.remove(&idx);

                                if let Some((stdout_path, stderr_path)) = Self::ensure_paths(idx) {
                                    let _ = tokio::fs::OpenOptions::new()
                                        .write(true)
                                        .truncate(true)
                                        .open(&stdout_path)
                                        .await;

                                    let _ = tokio::fs::OpenOptions::new()
                                        .write(true)
                                        .truncate(true)
                                        .open(&stderr_path)
                                        .await;

                                    cnt += 1;
                                }
                            }

                            if cnt > 0 {
                                oneshot_tx.send(Ok(format!("Flushed {} log entries", cnt))).ok();
                            } else {
                                oneshot_tx.send(Ok("No log entries were flushed".to_string())).ok();
                            }
                        }
                    }
                }

                _ = async { tokio::time::sleep_until(partial_due.unwrap_or_else(Instant::now)).await }, if partial_due.is_some() => {
                    partial_due = flush_partials(&mut subs, &mut partials, Instant::now());
                }

                _ = tick.tick() => {
                    let _ = Self::flush_all(&mut buf_cache, &mut file_cache, true).await;
                    // Free the buffers of processes that wrote nothing this period.
                    buf_cache.retain(|idx, (out, err)| {
                        !out.is_empty() || !err.is_empty() || activity_15s.get(idx).is_some_and(|&(o, e)| o + e > 0)
                    });
                    Self::close_idle_fds(&mut file_cache, &mut activity_15s);
                }
            }
        }
        Ok(())
    }

    /// Called only after the runner has stopped creating processes and closed their pipes.
    pub async fn drain_readers() -> anyhow::Result<()> {
        let mut readers = std::mem::take(&mut *READERS.get().unwrap().lock().unwrap());
        let mut failure = None;
        while let Some(result) = readers.join_next().await {
            if let Err(error) = result
                .map_err(anyhow::Error::from)
                .and_then(|r| r.map_err(anyhow::Error::from))
            {
                failure = Some(error);
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    pub fn close_input() {
        GLOBAL_TX.get().unwrap().lock().unwrap().take();
    }

    pub fn get_logging_pair(idx: u64, cfg: &PmProcessConfig) -> std::io::Result<(Stdio, Stdio)> {
        let tx = GLOBAL_TX
            .get()
            .and_then(|tx| tx.lock().ok().and_then(|tx| tx.clone()))
            .ok_or_else(|| std::io::Error::other("log service is not running"))?;

        let (stdout_path, stderr_path) = Self::init_paths(idx, cfg)?;
        // A wrong log-dir is an error now, not later in the log writer.
        if let Some(dir) = stdout_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Finish any rotation a previous daemon left half-done.
        crate::logging::logging_rotator::queue_archive(&stdout_path);
        crate::logging::logging_rotator::queue_archive(&stderr_path);

        let mut readers = READERS
            .get()
            .ok_or_else(|| std::io::Error::other("log service is not initialized"))?
            .lock()
            .map_err(|_| std::io::Error::other("log reader registry poisoned"))?;
        while let Some(result) = readers.try_join_next() {
            if !matches!(result, Ok(Ok(()))) {
                eprintln!("[pm3] log pipe reader failed: {result:?}");
            }
        }
        let out = LoggingInstance::new(idx, StreamKind::Stdout, tx.clone(), &mut readers)?;
        let err = LoggingInstance::new(idx, StreamKind::Stderr, tx, &mut readers)?;

        Ok((out.into_stdio()?, err.into_stdio()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn tail_of(content: &[u8], lines: usize) -> Vec<String> {
        let path = std::env::temp_dir().join(format!(
            "pm3-tail-{}-{}.log",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::write(&path, content).unwrap();
        let (tx, mut rx) = mpsc::channel(1024);
        assert!(LoggingService::send_file_tail(7, "stdout", &path, lines, &tx).await);
        drop(tx);
        let _ = std::fs::remove_file(&path);
        let mut out = Vec::new();
        while let Some(Ok(LogChunk::Line(l))) = rx.recv().await {
            out.push(l);
        }
        out
    }

    #[tokio::test]
    async fn tail_sends_the_last_lines() {
        assert_eq!(
            tail_of(b"a\nb\nc\n", 2).await,
            ["7 stdout b\n", "7 stdout c\n"]
        );
        assert_eq!(tail_of(b"a\nb\nc", 2).await, ["7 stdout b\n", "7 stdout c"]);
        assert_eq!(
            tail_of(b"a\nb\n", 10).await,
            ["7 stdout a\n", "7 stdout b\n"]
        );
        assert!(tail_of(b"", 3).await.is_empty());
    }

    fn reader() -> (Vec<LoggingSubscription>, mpsc::Receiver<LogChunk>) {
        let (tx, rx) = mpsc::channel(64);
        let sub = LoggingSubscription {
            id: "t".into(),
            tx,
            programs: HashSet::from([1]),
            dropped: 0,
        };
        (vec![sub], rx)
    }

    fn texts(rx: &mut mpsc::Receiver<LogChunk>) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(LogChunk::Line(l)) = rx.try_recv() {
            let (head, text) = l.split_once(' ').unwrap().1.split_once(' ').unwrap();
            assert!(head.starts_with("stdout@"), "{l}");
            out.push(text.to_string());
        }
        out
    }

    #[test]
    fn readers_get_whole_lines_and_unfinished_ones_after_a_pause() {
        let (mut subs, mut rx) = reader();
        let mut partials = Partials::new();
        let t0 = Instant::now();
        let out = StreamKind::Stdout;
        frame_output(&mut subs, &mut partials, 1, out, b"hel", t0);
        assert!(texts(&mut rx).is_empty());
        frame_output(&mut subs, &mut partials, 1, out, b"lo\nwor", t0);
        frame_output(&mut subs, &mut partials, 1, out, b"ld\nx\ny\n", t0);
        assert_eq!(texts(&mut rx), ["hello\n", "world\nx\ny\n"]);

        frame_output(&mut subs, &mut partials, 1, out, b"prompt> ", t0);
        assert_eq!(
            flush_partials(&mut subs, &mut partials, t0),
            Some(t0 + PARTIAL_WAIT)
        );
        assert!(texts(&mut rx).is_empty());
        assert_eq!(
            flush_partials(&mut subs, &mut partials, t0 + PARTIAL_WAIT),
            None
        );
        assert_eq!(texts(&mut rx), ["prompt> "]);
        assert!(partials.is_empty());

        let long = vec![b'x'; CHUNK_SIZE + 1];
        frame_output(&mut subs, &mut partials, 1, out, &long, t0);
        assert_eq!(texts(&mut rx)[0].len(), CHUNK_SIZE + 1);
    }

    fn msg(bytes: &[u8], note: bool) -> LogMsg {
        LogMsg {
            idx: 1,
            stream: StreamKind::Stdout,
            bytes: bytes.to_vec(),
            note,
        }
    }

    #[test]
    fn timestamps_start_every_line_and_notes_their_own() {
        let mut mid = MidLine::new();
        let out = shape_output(&mut mid, &msg(b"a\nb", false), true);
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.split('\n').collect();
        assert_eq!(lines.len(), 2, "{text}");
        for (line, want) in lines.iter().zip(["a", "b"]) {
            let ts = pm3_common::time::parse_iso8601(line);
            assert!(ts.is_some(), "{line}");
            assert!(line.ends_with(&format!(" {want}")), "{line}");
        }
        // The rest of "b" gets no new stamp; the next line does.
        let out = shape_output(&mut mid, &msg(b"c\nd\n", false), true);
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("c\n2"), "{text}");
        assert!(!mid.contains(&(1, StreamKind::Stdout)));
        // A note after an unfinished line starts one of its own.
        let mut mid = MidLine::new();
        shape_output(&mut mid, &msg(b"prompt> ", false), false);
        let out = shape_output(&mut mid, &msg(b"[pm3] restarted: x\n", true), false);
        assert_eq!(out, b"\n[pm3] restarted: x\n");
    }

    #[tokio::test]
    async fn long_lines_come_in_chunks() {
        let mut content = vec![b'x'; CHUNK_SIZE * 2 + 5];
        content.push(b'\n');
        let tail = tail_of(&content, 1).await;
        assert_eq!(tail.len(), 3);
        assert!(tail[2].ends_with("xxxxx\n"));
    }
}
