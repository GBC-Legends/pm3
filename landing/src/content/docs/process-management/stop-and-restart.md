---
title: Stopping and restarting
description: Stop, restart and reset processes by name, ID, or all at once.
order: 3
---

# Stopping and restarting

## Stop

```sh
pm3 stop api
pm3 stop api worker 3
pm3 stop all
```

`pm3 stop` takes one or more names or IDs, or `all`. A stopped process stays in `pm3 list` with status `○ stopped`, is not restarted automatically, and can be started again with `pm3 restart`.

Each process gets its own result line, with how long it took to stop:

```text
$ pm3 stop api web wrker
√ api (1) stopped in 412 ms
√ web (2) stopped · was not running
× wrker  no process named 'wrker'
    processes  api (1), web (2), worker (3)
    hint: did you mean 'worker'?
────────────────────────
2 stopped, 1 failed
```

The other targets are still handled when one of them fails, and `pm3` exits with status 1 if any did. With three or more targets a summary line follows. `--json` prints the same results as JSON.

### How a process is stopped

On Linux, PM3 sends `SIGTERM` to the process's whole **process group**, so child processes are signalled too. It waits up to **5 seconds** (`pm3 start --kill-timeout`, or `kill-timeout-ms` in the [saved definition](/docs/process-management/save-and-revive/#the-saved-files)) for them to exit, then kills whatever is left. Other commands keep working while it waits. Remaining output is drained into the log files.

Handle `SIGTERM` in your app to close connections and flush buffers cleanly.

The same kill timeout applies when the whole daemon stops — `systemctl stop`, a restart of the service or a reboot. All processes are stopped at once, and each gets its own `kill-timeout-ms`. See [systemd and multiple users](/docs/configuration/systemd/#managing-the-service).

`pm3` waits up to 2 minutes for the daemon to answer a `stop`, `restart`, `delete` or `revive`. If many processes take long to exit, raise it with `--timeout`, for example `pm3 stop all --timeout 5m`.

## Restart

```sh
pm3 restart api
pm3 restart all
```

`pm3 restart` stops the process if it is running and starts it again with the same command, arguments and working directory. Its [`.env`](/docs/configuration/environment/) file is read again, so edits to it take effect. It also starts processes that are stopped, exited or errored.

```text
$ pm3 restart api
√ api (1) restarted in 412 ms
```

`pm3 reload` is an alias of `pm3 restart`. It does not provide a zero-downtime reload.

A restart you ask for is recorded as the reason `pm3 restart`, shown in `pm3 describe` and written to the log. Restarts by pm3 itself — after a crash, over the [memory limit](/docs/process-management/start/#memory-limit) or on a [schedule](/docs/process-management/start/#restart-on-a-schedule) — are recorded the same way.

## Reset

```sh
pm3 reset api
pm3 reset all
```

`pm3 reset` sets the restart counters of the processes back to zero: the `RST` column of `pm3 list` and the count of quick crashes that leads to `errored`. It does not start, stop or restart anything.

```text
$ pm3 reset api
√ api (1) reset
```

Use it after you fixed the cause of a crash loop. A daemon older than 0.6 does not know `pm3 reset`; the error says to restart it after the update.

## Selecting processes

| Selector | Matches |
| --- | --- |
| `api` | The process named `api`. |
| `3` | The process with ID 3. |
| `all` | Every process. If you combine `all` with other names, `all` wins. |

A name that matches no process is reported on its own line, with a suggestion if it looks like a typo of an existing name.
