---
title: Logs
description: Stream, search, clear and rotate process logs, with timestamps in the files and a log directory of your choice.
order: 1
---

# Logs

PM3 captures everything your processes write to standard output and standard error.

## Where logs are stored

Each process has its own directory under your PM3 home:

```text
~/.pm3/processes/NAME/stdout.log
~/.pm3/processes/NAME/stderr.log
```

Instance K of a [cluster](/docs/process-management/clusters/), for K from 1, has its own files in `~/.pm3/processes/NAME/instances/K/`; instance 0 uses the cluster's directory.

They are plain text files, so `tail`, `grep` and `less` work on them directly. Rotated output is kept next to them as gzip archives; see [Log rotation](#log-rotation). `pm3 describe NAME` shows where the files of a process are.

### Another log directory

`--log-dir DIR` on `pm3 start`, or `log-dir` in the [saved file](/docs/process-management/save-and-revive/#the-saved-files) or a [project file](/docs/process-management/infra-file/#the-file), puts `stdout.log`, `stderr.log` and their `.gz` archives in that directory instead:

```sh
pm3 start server.js --name api --log-dir /srv/api/logs
```

In a project file the path is relative to the file: `log-dir "./logs"`. The directory, or at least its parent, must exist; this is checked by `pm3 start` and `pm3 up`. Two processes cannot share one log directory, since both would write `stdout.log`.

### Timestamps in the files

By default a log line is exactly what the program printed. With `--log-timestamps` on `pm3 start`, or `log-timestamps #true` in the file, every line starts with the local time it was written, in ISO 8601 with the offset:

```text
2026-12-27T14:03:05.123+03:00 server listening
```

The files then show when each line was written, and [`pm3 logs --since`](#searching-logs) can pick lines by their time.

pm3 also writes a line of its own into the stdout log when it restarts a process, with the [reason](/docs/process-management/start/#automatic-restarts):

```text
[pm3] restarted: memory 812.0 MiB over max-memory 500M for 3 samples in a row
```

## Streaming logs

```sh
pm3 logs              # every process
pm3 logs api          # one process
pm3 logs api worker   # several processes
pm3 logs web          # every instance of a cluster
pm3 logs web:1        # one instance
pm3 logs @shop        # every entity of a project
pm3 logs api -n 100   # the last 100 lines, then follow
```

`pm3 logs` prints the most recent lines of the current log files — 25 per stream by default, or the number given with `-n`/`--lines`, up to 10 000 — and then keeps following new output, as whole lines, until you press `Ctrl+C`. `pm3 logs all` is the same as `pm3 logs` with no names.

The daemon writes out its buffered output before the past lines are read, so what a process printed a moment ago is already there.

If you [delete](/docs/process-management/delete/) the only process a `pm3 logs` session follows, the session ends.

Each line starts with the process name in a colour of its own, which stays the same between runs. Lines from standard error are marked with a red `║` and printed in red; standard output gets a dim `│`:

```text
api      │ listening on 0.0.0.0:3000
worker   │ connected to queue
worker   ║ retrying job 812: timeout
web:0    │ listening on 0.0.0.0:3000
web:1    │ listening on 0.0.0.0:3001
```

The instances of a cluster are named `web:0`, `web:1` and so on.

### Options

| Option | Description |
| --- | --- |
| `-n`, `--lines N` | Past lines to show per stream. Default 25, at most 10 000. |
| `--err` | Only standard error. |
| `--out` | Only standard output. |
| `-t`, `--timestamp` | Prefix live lines with the time they were written, `HH:MM:SS` in UTC. Past lines read from the files have no time and show `--:--:--`. |
| `--nostream` | Print the past lines and exit instead of following. |
| `--raw` | Print the lines only, without the name prefix. |
| `--since DURATION` | Search: lines of the last `30s`, `15m`, `2h`, `7d`. See [Searching logs](#searching-logs). |
| `--grep TEXT` | Search: lines that contain `TEXT`. |
| `--run RUN` | One run of a job: `last`, `-2` for the one before it, or its number. See [One run of a job](#one-run-of-a-job). |
| `-i`, `--ignore-case` | With `--grep`: ignore case. |

```sh
pm3 logs api --err --nostream -n 50   # why did it crash?
pm3 logs -t                           # live output with times
pm3 logs api --raw --nostream | grep ERROR
```

Colours are turned off with `--no-color`, `NO_COLOR=1`, or when the output is not a terminal.

## Searching logs

```sh
pm3 logs api --since 2h --grep error
pm3 logs api --grep timeout -i
pm3 logs --since 30m
```

With `--since` or `--grep`, `pm3 logs` searches instead of following: it reads the current files **and** the gzip archives of each process, oldest first, prints the lines that match and exits.

- `--grep TEXT` keeps lines that contain `TEXT`; `-i` ignores case.
- `--since DURATION` keeps lines of the last `30s`, `15m`, `2h` or `7d`.
- `--err` and `--out` search one stream; `--raw` leaves out the name prefix.

The CLI reads the files itself; it asks the daemon only where they are, so a `log-dir` works too. A line at the end tells how many lines matched.

`--since` is exact for a process with [timestamps in its files](#timestamps-in-the-files). Without them, a line has no time, so `--since` takes whole files by the time they were last written, and pm3 warns that the result is approximate.

With `--json` you get `{"ok":true,"matches":[...],"approximate":[...]}`: each match has `name`, `stream` and `line`, and `approximate` names the processes whose files have no timestamps.

## One run of a job

A [job](/docs/process-management/jobs/) writes all its runs into one log, and pm3 marks off each run with a header and a footer line:

```text
[pm3] ── run #42 · 2026-12-28 03:00:00 +03:00 · schedule ──
dumping shop
[pm3] ── run #42 succeeded · 4m 12s · exit 0 ──
```

`--run` prints one run, from its header to its footer, from the current file or the archives:

```sh
pm3 logs backup --run last
pm3 logs backup --run -2
pm3 logs backup --run 42
```

`--run` takes one job and reads its standard output log; it does not go with `--since` or `--grep`. See [The log of a job](/docs/process-management/jobs/#the-log-of-a-job).

## Clearing logs

```sh
pm3 flush api
pm3 flush             # every process
```

`pm3 flush` empties the log files of the given processes, or of all processes when you give no names, and prints one line per process. `pm3 clear` is an alias.

## Log rotation

Logs are rotated by size. When `stdout.log` or `stderr.log` would grow past the limit — 10 MiB by default — PM3 compresses it into `stdout.1.log.gz` (or `stderr.1.log.gz`) and starts a fresh file. Older archives move up to `stdout.5.log.gz`, and the oldest is deleted.

```text
~/.pm3/processes/api/
├─ stdout.log
├─ stdout.1.log.gz     newest archive
├─ …
└─ stdout.5.log.gz     oldest archive
```

Read archives with `zless` or `zcat`, or search them with [`pm3 logs --grep`](#searching-logs). `pm3 logs` without `--since` or `--grep` reads only the current files. With a [`log-dir`](#another-log-directory) the archives are in that directory.

Set another limit, in whole megabytes, with `--max-size` when you start the process:

```sh
pm3 start --name api --max-size 50 server.js
```

In a project file, write `max-log-size "50M"`.

For a saved process you can also change `max-log-size` in its [saved file](/docs/process-management/save-and-revive/#the-saved-files), check it with `pm3 check` and run `pm3 revive`.

## Shutdown and buffered output

When PM3 stops a process, or the daemon itself shuts down, it reads the remaining output until the process closes its pipes and waits for the log files to be written. Output still buffered inside your app is only saved if the app flushes it in its `SIGTERM` handler. A hard kill (`SIGKILL`), power loss or a full disk can still lose the last lines.

## Daemon logs

The daemon's own messages go to the systemd journal:

```sh
sudo journalctl -u pm3-ubuntu -f
```
