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
pm3 logs api --lines 100
```

`pm3 logs` prints the most recent lines of the current log files — 25 by default, or the number given with `--lines`, up to 10 000 per stream — and then keeps following new output, as whole lines, until you press `Ctrl+C`. `pm3 logs all` is the same as `pm3 logs` with no names.

If you [delete](/docs/process-management/delete/) the only process a `pm3 logs` session follows, the session ends.

Each line is prefixed with the process ID and name. Standard output is shown in green and standard error in red:

```text
[1:api] listening on 0.0.0.0:3000
[2:worker] connected to queue
```

## Clearing logs

```sh
pm3 flush api
pm3 flush             # every process
```

`pm3 flush` empties the log files of the given processes, or of all processes when you give no names. `pm3 clear` is an alias.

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
pm3 start server.js --name api --max-size 50
```

For a saved process you can also change `max-log-size-mb` in its [saved file](/docs/process-management/save-and-revive/#the-saved-files) and run `pm3 revive`.

## Shutdown and buffered output

When PM3 stops a process, or the daemon itself shuts down, it reads the remaining output until the process closes its pipes and waits for the log files to be written. Output still buffered inside your app is only saved if the app flushes it in its `SIGTERM` handler. A hard kill (`SIGKILL`), power loss or a full disk can still lose the last lines.

## Daemon logs

The daemon's own messages go to the systemd journal:

```sh
sudo journalctl -u pm3-ubuntu -f
```
