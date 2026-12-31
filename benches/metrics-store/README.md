# Metrics store: tiered file vs SQLite

pm3 keeps the CPU/RAM samples of each process, one sample a second. Up to 0.2
they went to SQLite; from 0.3 each process had a fixed-size ring file of 24 h
of seconds. Since 0.8.1 that file (`~/.pm3/processes/NAME/metrics.pm3m`, 2.3 MB)
holds tiers: seconds for 24 h (10 B a point), minutes for 30 days and 15
minutes for 400 days (18 B a point: average, maximum and count). The slot of a
point is `ts / step % slots` in its tier. This crate measures it against SQLite
on the same workload.

- `ring`: the daemon's own code (`pm3-daemon/src/metrics/ring.rs`, included
  verbatim), with the default tiers.
- `sqlite`: the store of pm3 0.2: WAL, `synchronous=NORMAL`, a `WITHOUT ROWID`
  table keyed by `(process_id, ts)`, one `INSERT OR REPLACE` transaction per
  batch, retention by `DELETE` every 30 minutes, a read-only connection per
  read. It keeps only the 24 h of seconds; the ring keeps a year more.

Each store runs in its own child process; figures come from `/proc/self`
(CPU, RSS, `write_bytes`) and the files on disk. Reads ask for one-second
points, as SQLite has them.

```sh
cargo run --release -- --procs 20 --hours 24      # replay: a day as fast as possible
cargo run --release -- --procs 20 --realtime 600  # paced like the daemon, side by side
```

Run on WSL2 (Debian, ext4, 32 CPUs), 31 December 2026, while other builds ran
(load average 8 to 18): the replay timings of both stores are noisy. Point it
at a disk with `TMPDIR=...`: on tmpfs `write_bytes` stays 0.

## Steady state: paced like the daemon (20 processes, 600 s)

One batch a second, both stores at once. This is the number that matters for
disks and SSD wear: the kernel writes dirty pages back every ~30 s, so the ring
file rewrites the same pages again and again, while SQLite writes WAL frames,
checkpoints and index pages.

| | ring | SQLite |
|---|---:|---:|
| disk writes | **4.3 KB/s** | 106.5 KB/s |
| per day | **360 MB** | 8 983 MB |
| per sample | 218 B | 5 451 B |
| CPU | 0.15 ms/s | 0.38 ms/s |

**25× less written to disk**, with a year of history instead of a day.

## Replay: a day of samples as fast as possible

| 20 processes, 24 h | ring | SQLite |
|---|---:|---:|
| CPU per batch (20 samples) | **6.8 µs** | 121 µs |
| batch latency p50 / p99 | **4.8 / 25 µs** | 55 / 3 978 µs |
| total write time | **0.60 s** | 22.5 s |
| size on disk, allocated | **17.2 MB** (10 B/sample) | 36.6 MB (22 B/sample) |
| size of the files | 44.5 MB (2.2 MB each, sparse) | 36.6 MB |
| read last 60 s, p50 | **3.8 µs** | 48 µs |
| read last 1 h, p50 | **36 µs** | 328 µs |
| read last 24 h, p50 | **4.3 ms** | 6.9 ms |
| peak RSS | 8.4 MB | 8.2 MB |

| 20 processes, 48 h (retention working) | ring | SQLite |
|---|---:|---:|
| size on disk, allocated | **17.7 MB** (fixed) | 37.3 MB |
| retention cost | **0** (slots are overwritten) | 875 ms of `DELETE` |
| read last 24 h, p50 | **0.98 ms** | 12.0 ms |

| 100 processes, 24 h | ring | SQLite |
|---|---:|---:|
| CPU per batch (100 samples) | **41 µs** | 1 150 µs |
| batch latency p99 | **141 µs** | 20 753 µs |
| total write time | **3.5 s** | 193 s |
| size on disk, allocated | **86 MB** | 165 MB |

The replay's `write_bytes` (17 MB vs 8 850 MB) flatters the ring: replayed
that fast, each page is dirtied once before writeback. The paced run above is
the honest disk figure.

## Why it wins

The job is narrow: fixed-rate samples, three numbers each, fixed windows,
reads of recent ranges. A file of rings fits it exactly:

- **No index.** The slot is `ts / step % slots`, so reads and writes are one
  `pread`/`pwrite` at a known offset.
- **No retention.** New points overwrite old slots; the file never grows and
  nothing is deleted.
- **Cheap tiers.** A minute or a quarter is summed in memory and written once
  when it ends: one write a minute per coarse tier, not one a second. After a
  restart it is rebuilt from the seconds on disk.
- **No journal.** A torn write loses at most one point, which is detected by
  its timestamp. SQLite pays for atomic multi-row transactions this data
  does not need.
- **Sparse.** The file is sized for a year but takes disk space as it fills:
  17 MB for 20 processes after a day here.
- **No dependency.** The daemon dropped SQLite (bundled C) entirely in 0.3.

What it gives up: no ad-hoc queries, and the tiers are fixed for a file: a
change of tiers rewrites it (in about 30 ms for a day of seconds). Rows rather
than the columns of 0.3–0.8.0 make a full day of seconds slower to read
(1–4 ms here instead of 0.3 ms), the price of one layout for every tier.
