//! Size-based log rotation.
//!
//! When `stdout.log` would grow past its limit it is renamed to a uniquely
//! named `stdout.<nanos>.rotating` file and a fresh `stdout.log` is opened, so
//! the log writer never waits for compression. A single background task then
//! gzips each pending file into `stdout.1.log.gz`, shifting older archives up to
//! `stdout.<LOG_ARCHIVES>.log.gz` and deleting the oldest. A pending file left by
//! a daemon that stopped mid-way is picked up the next time the process starts.

use crate::logging::logging_service::{IDX_TO_META, LoggingService};
use pm3_common::config::{LOG_ARCHIVES, max_log_bytes};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::fs::{self, OpenOptions};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

const PENDING_SUFFIX: &str = ".rotating";

static ARCHIVER: OnceLock<mpsc::UnboundedSender<PathBuf>> = OnceLock::new();

/// An open log file and its size, tracked here so writes need no `stat`.
#[derive(Debug)]
pub struct LogFile {
    pub file: tokio::fs::File,
    pub size: u64,
}

impl LogFile {
    pub async fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .await?;
        let size = file.metadata().await?.len();
        Ok(Self { file, size })
    }
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "log".to_string())
}

/// `stdout.log` -> `stdout.<n>.log.gz`
pub fn archive_path(path: &Path, n: u32) -> PathBuf {
    path.with_file_name(format!("{}.{n}.log.gz", stem(path)))
}

fn pending_path(path: &Path) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    // Zero-padded, so name order is rotation order.
    path.with_file_name(format!("{}.{nanos:024}{PENDING_SUFFIX}", stem(path)))
}

/// Pending files of the log file `path`, oldest first.
fn pending_files(path: &Path) -> io::Result<Vec<PathBuf>> {
    let Some(dir) = path.parent() else {
        return Ok(Vec::new());
    };
    let prefix = format!("{}.", stem(path));
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        // A process that never wrote anything has no log directory yet.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&prefix) && name.ends_with(PENDING_SUFFIX) {
            found.push(entry.path());
        }
    }
    found.sort();
    Ok(found)
}

fn gzip(src: &Path, dst: &Path) -> io::Result<()> {
    use flate2::{Compression, write::GzEncoder};
    let mut input = io::BufReader::new(std::fs::File::open(src)?);
    let output = io::BufWriter::new(std::fs::File::create(dst)?);
    let mut encoder = GzEncoder::new(output, Compression::default());
    io::copy(&mut input, &mut encoder)?;
    let mut output = encoder.finish()?;
    io::Write::flush(&mut output)?;
    Ok(())
}

/// Compresses every pending file of `path` into the archive series. Each step
/// leaves a consistent state: the pending file is removed only after its
/// archive is in place, so an interrupted run is simply redone.
pub fn archive_pending(path: &Path) -> io::Result<()> {
    for pending in pending_files(path)? {
        let first = archive_path(path, 1);
        let tmp = first.with_extension("gz.tmp");
        gzip(&pending, &tmp)?;
        match std::fs::remove_file(archive_path(path, LOG_ARCHIVES)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        for n in (1..LOG_ARCHIVES).rev() {
            match std::fs::rename(archive_path(path, n), archive_path(path, n + 1)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        std::fs::rename(&tmp, &first)?;
        std::fs::remove_file(&pending)?;
    }
    Ok(())
}

/// Asks the background archiver to process pending files of `path`.
pub fn queue_archive(path: &Path) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let tx = ARCHIVER.get_or_init(|| {
        let (tx, mut rx) = mpsc::unbounded_channel::<PathBuf>();
        runtime.spawn(async move {
            // One file at a time: compression is CPU work and rare.
            while let Some(path) = rx.recv().await {
                let shown = path.display().to_string();
                match tokio::task::spawn_blocking(move || archive_pending(&path)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => eprintln!("[pm3] log archive of {shown} failed: {e}"),
                    Err(e) => eprintln!("[pm3] log archive task failed: {e}"),
                }
            }
        });
        tx
    });
    let _ = tx.send(path.to_path_buf());
}

impl LoggingService {
    fn rotate_bytes(idx: u64) -> u64 {
        let size = IDX_TO_META
            .get()
            .and_then(|m| m.lock().ok())
            .and_then(|m| m.get(&idx).map(|meta| meta.max_log_size))
            .flatten();
        max_log_bytes(size)
    }

    async fn rotate_log_file(path: &Path, file_slot: &mut Option<LogFile>) -> anyhow::Result<()> {
        *file_slot = None;
        match fs::rename(path, pending_path(path)).await {
            Ok(()) => queue_archive(path),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        *file_slot = Some(LogFile::open(path).await?);
        Ok(())
    }

    /// Appends `data` (one flush of buffered output, far smaller than the
    /// limit) to the log file, rotating first if it would grow past the limit.
    /// Lines are never split between two files.
    pub async fn write_with_rotation(
        idx: u64,
        path: &Path,
        file_slot: &mut Option<LogFile>,
        data: &[u8],
    ) -> anyhow::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        if file_slot.is_none() {
            *file_slot = Some(LogFile::open(path).await?);
        }
        let size = file_slot.as_ref().map_or(0, |log| log.size);
        if size > 0 && size.saturating_add(data.len() as u64) > Self::rotate_bytes(idx) {
            Self::rotate_log_file(path, file_slot).await?;
        }
        crate::disk::wrote(idx, data.len());
        if let Some(log) = file_slot.as_mut() {
            log.file.write_all(data).await?;
            log.file.flush().await?;
            log.size += data.len() as u64;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pm3-rotate-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn gunzip(path: &Path) -> String {
        let mut out = String::new();
        flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap())
            .read_to_string(&mut out)
            .unwrap();
        out
    }

    #[test]
    fn archives_shift_and_the_oldest_is_dropped() {
        let dir = temp_dir();
        let log = dir.join("stdout.log");
        for i in 0..LOG_ARCHIVES + 2 {
            std::fs::write(pending_path(&log), format!("run {i}\n")).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        archive_pending(&log).unwrap();
        let newest = LOG_ARCHIVES + 1;
        assert_eq!(gunzip(&archive_path(&log, 1)), format!("run {newest}\n"));
        assert_eq!(
            gunzip(&archive_path(&log, LOG_ARCHIVES)),
            format!("run {}\n", newest + 1 - LOG_ARCHIVES)
        );
        assert!(!archive_path(&log, LOG_ARCHIVES + 1).exists());
        assert!(pending_files(&log).unwrap().is_empty());
        // stderr's files are a different series.
        assert!(pending_files(&dir.join("stderr.log")).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
