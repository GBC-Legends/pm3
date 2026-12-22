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

They are plain text files, so `tail`, `grep` and `less` work on them directly.

## Streaming logs

```sh
pm3 logs              # every process
pm3 logs api          # one process
pm3 logs api worker   # several processes
pm3 logs api --lines 100
```

`pm3 logs` prints the most recent lines — 25 by default, or the number given with `--lines` — and then keeps following new output until you press `Ctrl+C`. `pm3 logs all` is the same as `pm3 logs` with no names.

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

Start a process with `--max-size` to cap each log file, in megabytes:

```sh
pm3 start server.js --name api --max-size 50
```

When `stdout.log` or `stderr.log` grows past the limit, PM3 renames it to `stdout.old.log` or `stderr.old.log` — replacing any previous `.old.log` — and starts a fresh file. At most about twice the limit is kept per stream.

Without `--max-size`, log files grow without limit; use `pm3 flush` or an external tool such as `logrotate` to keep them in check.

## Shutdown and buffered output

When PM3 stops a process, or the daemon itself shuts down, it reads the remaining output until the process closes its pipes and waits for the log files to be written. Output still buffered inside your app is only saved if the app flushes it in its `SIGTERM` handler. A hard kill (`SIGKILL`), power loss or a full disk can still lose the last lines.

## Daemon logs

The daemon's own messages go to the systemd journal:

```sh
sudo journalctl -u pm3-ubuntu -f
```
