# Metrics store: ring file vs SQLite

pm3 keeps 24 hours of CPU/RAM samples per process, one sample a second.
Up to 0.2 they went to SQLite; since 0.3 each process has a fixed-size
columnar ring file (`~/.pm3/processes/NAME/metrics.pm3m`, 864 KiB: 86 400
slots × 10 bytes, slot = `ts % 86400`). This crate measures both on the same
workload.

- `ring`: the daemon's own code (`pm3-daemon/src/metrics/ring.rs`, included
  verbatim).
- `sqlite`: the store of pm3 0.2: WAL, `synchronous=NORMAL`, a `WITHOUT ROWID`
  table keyed by `(process_id, ts)`, one `INSERT OR REPLACE` transaction per
  batch, retention by `DELETE` every 30 minutes, a read-only connection per
  read.

Each store runs in its own child process; figures come from `/proc/self`
(CPU, RSS, `write_bytes`) and the files on disk.

```sh
cargo run --release -- --procs 20 --hours 24      # replay: a day as fast as possible
cargo run --release -- --procs 20 --realtime 600  # paced like the daemon, side by side
```

Run on WSL2 (Debian, ext4, 32 CPUs), December 2026. Point it at a disk with
`TMPDIR=...`: on tmpfs `write_bytes` stays 0.

## Steady state: paced like the daemon (20 processes, 600 s)

One batch a second, both stores at once. This is the number that matters for
disks and SSD wear: the kernel writes dirty pages back every ~30 s, so the ring
file rewrites the same pages again and again, while SQLite writes WAL frames,
checkpoints and index pages.

| | ring | SQLite |
|---|---:|---:|
| disk writes | **7.7 KB/s** | 106.6 KB/s |
| per day | **652 MB** | 8 996 MB |
| per sample | 396 B | 5 459 B |
| CPU | 0.17 ms/s | 0.33 ms/s |

**14× less written to disk.**

## Replay: a day of samples as fast as possible

| 20 processes, 24 h | ring | SQLite |
|---|---:|---:|
| CPU per batch (20 samples) | **11 µs** | 59 µs |
| batch latency p50 / p99 | **11 / 19 µs** | 44 / 2 921 µs |
| total write time | **0.96 s** | 10.9 s |
| size on disk | **16.5 MB** (10 B/sample) | 36.6 MB (22 B/sample) |
| read last 60 s, p50 | **1.7 µs** | 35 µs |
| read last 1 h, p50 | **10 µs** | 297 µs |
| read last 24 h, p50 | **0.30 ms** | 6.6 ms |
| peak RSS | 6.8 MB | 8.0 MB |

| 20 processes, 48 h (retention working) | ring | SQLite |
|---|---:|---:|
| size on disk | **16.5 MB** (fixed) | 37.3 MB |
| retention cost | **0** (slots are overwritten) | 457 ms of `DELETE` |

| 100 processes, 24 h | ring | SQLite |
|---|---:|---:|
| CPU per batch (100 samples) | **56 µs** | 408 µs |
| batch latency p99 | **106 µs** | 4 542 µs |
| total write time | **4.8 s** | 70 s |
| size on disk | **82 MB** | 165 MB |

The replay's `write_bytes` (16 MB vs 8 850 MB) flatters the ring: replayed
that fast, each page is dirtied once before writeback. The paced run above is
the honest disk figure.

## Why it wins

The job is narrow: fixed-rate samples, three numbers each, a fixed window,
reads of recent ranges. A ring file fits it exactly:

- **No index.** The slot is `ts % 86400`, so reads and writes are one
  `pread`/`pwrite` per column at a known offset.
- **No retention.** New samples overwrite day-old slots; the file never grows
  and nothing is deleted.
- **No journal.** A torn write loses at most one sample, which is detected by
  its timestamp column. SQLite pays for atomic multi-row transactions this data
  does not need.
- **Columnar.** A CPU chart reads only the timestamp and CPU columns: 6 of 10
  bytes per sample.
- **No dependency.** The daemon dropped SQLite (bundled C) entirely; the
  binary went from 2.18 to 1.41 MiB with the other 0.3 changes.

What it gives up: no ad-hoc queries, a fixed 24 h window and 1 s resolution
(changing them means a new file version), and 864 KiB allocated per process
from the first sample.
