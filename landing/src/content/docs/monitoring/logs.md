---
title: Logs
description: Stream, clear and rotate process logs.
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

They are plain text files, so `tail`, `grep` and `less` work on them directly. Rotated output is kept next to them as gzip archives; see [Log rotation](#log-rotation).

## Streaming logs

```sh
pm3 logs              # every process
pm3 logs api          # one process
pm3 logs api worker   # several processes
pm3 logs api -n 100   # the last 100 lines, then follow
```

`pm3 logs` prints the most recent lines of the current log files — 25 per stream by default, or the number given with `-n`/`--lines`, up to 10 000 — and then keeps following new output, as whole lines, until you press `Ctrl+C`. `pm3 logs all` is the same as `pm3 logs` with no names.

The daemon writes out its buffered output before the past lines are read, so what a process printed a moment ago is already there.

If you [delete](/docs/process-management/delete/) the only process a `pm3 logs` session follows, the session ends.

Each line starts with the process name in a colour of its own, which stays the same between runs. Lines from standard error are marked with a red `┃` and printed in red; standard output gets a dim `│`:

```text
api      │ listening on 0.0.0.0:3000
worker   │ connected to queue
worker   ┃ retrying job 812: timeout
```

### Options

| Option | Description |
| --- | --- |
| `-n`, `--lines N` | Past lines to show per stream. Default 25, at most 10 000. |
| `--err` | Only standard error. |
| `--out` | Only standard output. |
| `-t`, `--timestamp` | Prefix live lines with the time they were written, `HH:MM:SS` in UTC. Past lines read from the files have no time and show `--:--:--`. |
| `--nostream` | Print the past lines and exit instead of following. |
| `--raw` | Print the lines only, without the name prefix. |

```sh
pm3 logs api --err --nostream -n 50   # why did it crash?
pm3 logs -t                           # live output with times
pm3 logs api --raw --nostream | grep ERROR
```

Colours are turned off with `--no-color`, `NO_COLOR=1`, or when the output is not a terminal.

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

Read archives with `zless` or `zcat`. `pm3 logs` reads only the current files.

Set another limit, in whole megabytes, with `--max-size` when you start the process:

```sh
pm3 start --name api --max-size 50 server.js
```

For a saved process you can also change `max-log-size-mb` in its [saved file](/docs/process-management/save-and-revive/#the-saved-files), check it with `pm3 check` and run `pm3 revive`.

## Shutdown and buffered output

When PM3 stops a process, or the daemon itself shuts down, it reads the remaining output until the process closes its pipes and waits for the log files to be written. Output still buffered inside your app is only saved if the app flushes it in its `SIGTERM` handler. A hard kill (`SIGKILL`), power loss or a full disk can still lose the last lines.

## Daemon logs

The daemon's own messages go to the systemd journal:

```sh
sudo journalctl -u pm3-ubuntu -f
```
