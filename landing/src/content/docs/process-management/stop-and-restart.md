---
title: Stopping and restarting
description: Stop and restart processes by name, ID, or all at once.
order: 3
---

# Stopping and restarting

## Stop

```sh
pm3 stop api
pm3 stop api worker 3
pm3 stop all
```

`pm3 stop` takes one or more names or IDs, or `all`. A stopped process stays in `pm3 list` with status `STOPPED`, is not restarted automatically, and can be started again with `pm3 restart`.

### How a process is stopped

On Linux, PM3 sends `SIGTERM` to the process's whole **process group**, so child processes are signalled too. It waits up to **5 seconds** (`kill-timeout-ms` in the [saved definition](/docs/process-management/save-and-revive/#the-saved-files)) for them to exit, then kills whatever is left. Other commands keep working while it waits. Remaining output is drained into the log files.

Handle `SIGTERM` in your app to close connections and flush buffers cleanly.

## Restart

```sh
pm3 restart api
pm3 restart all
```

`pm3 restart` stops the process if it is running and starts it again with the same command, arguments and working directory. Its [`.env`](/docs/configuration/environment/) file is read again, so edits to it take effect. It also starts processes that are `STOPPED`, `EXITED` or `ERRORED`.

`pm3 reload` is an alias of `pm3 restart`. It does not provide a zero-downtime reload.

## Selecting processes

| Selector | Matches |
| --- | --- |
| `api` | The process named `api`. |
| `3` | The process with ID 3. |
| `all` | Every process. If you combine `all` with other names, `all` wins and a warning is printed. |
