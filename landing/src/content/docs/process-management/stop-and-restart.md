---
title: Stopping and restarting
description: Stop, restart, reload and reset processes, clusters, instances and projects.
order: 3
---

# Stopping and restarting

## Stop

```sh
pm3 stop api
pm3 stop api worker 3
pm3 stop web:2        # one instance of a cluster
pm3 stop @shop        # every entity of a project
pm3 stop all
```

`pm3 stop` takes one or more names or IDs, instances, projects, or `all`; see [Selecting processes](#selecting-processes). A stopped process stays in `pm3 list` with status `○ stopped`, is not restarted automatically, and can be started again with `pm3 restart`.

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

On Linux, PM3 sends `SIGTERM` to the process's whole **process group**, so child processes are signalled too. It waits up to **5 seconds** (`pm3 start --kill-timeout`, or `kill-timeout` in the [saved definition](/docs/process-management/save-and-revive/#the-saved-files) or the [project file](/docs/process-management/infra-file/#every-entity)) for them to exit, then kills whatever is left. Other commands keep working while it waits. Remaining output is drained into the log files.

Handle `SIGTERM` in your app to close connections and flush buffers cleanly.

The same kill timeout applies when the whole daemon stops — `systemctl stop`, a restart of the service or a reboot. All processes are stopped at once, and each gets its own kill timeout. See [systemd and multiple users](/docs/configuration/systemd/#managing-the-service).

`pm3` waits up to 2 minutes for the daemon to answer a `stop`, `restart`, `delete`, `revive`, `down` or `scale`. If many processes take long to exit, raise it with `--timeout`, for example `pm3 stop all --timeout 5m`.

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

## Reload

```sh
pm3 reload web
pm3 reload @shop
```

`pm3 restart` restarts every target at once. `pm3 reload` restarts them one at a time: each process or instance is restarted, and the next one only when it is ready, `healthy` if it has a [health check](/docs/process-management/health/), otherwise running for its `min-uptime`. If one does not get ready, the reload stops, and the rest keep running the old version. For a cluster behind a proxy, this keeps the service up during a deploy. See [Reload one at a time](/docs/process-management/clusters/#reload-one-at-a-time).

A stop of an entity that belongs to a [project](/docs/process-management/projects/) lasts until the next `pm3 up`, which starts it again as its file says. To stop a whole project and keep it down, use `pm3 down`.

A restart you ask for is recorded as the reason `pm3 restart`, shown in `pm3 describe` and written to the log. Restarts by pm3 itself — after a crash, over the [memory limit](/docs/process-management/start/#memory-limit), on a [schedule](/docs/process-management/start/#restart-on-a-schedule) or when a [health check](/docs/process-management/health/) fails — are recorded the same way.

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
| `api` | The process named `api`. For a cluster, every instance. |
| `3` | The process with ID 3. |
| `web:2` or `2:2` | Instance 2 of the cluster `web`, which has ID 2. |
| `@shop` | Every entity of the project `shop`. |
| `shop/api` | The entity `api` of the project `shop`. |
| `all` | Every process. If you combine `all` with other names, `all` wins. |

An instance that does not exist is an error: `web has no instance 7`. For a [job](/docs/process-management/jobs/#starting-and-stopping-the-schedule), `pm3 stop` turns its schedule off and stops a run that is going on, and `pm3 start` turns the schedule on again.

A name that matches no process is reported on its own line, with a suggestion if it looks like a typo of an existing name.
