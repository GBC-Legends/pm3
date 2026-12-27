//! The on-disk format of metrics: one columnar ring file per process.
//!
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
//!
//! This file has no dependencies on the rest of the daemon, so
//! `benches/metrics-store` measures exactly this code.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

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
