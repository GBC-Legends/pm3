---
title: CLI reference
description: Every pm3 command, its aliases and options.
order: 1
---

# CLI reference

`pm3` sends commands to the daemon of the account that runs it. On failure it prints `pm3: ERROR` to standard error and exits with status 1.

In the commands below, `TARGET` is a process name, a process ID, or `all`.

## Processes

| Command | Aliases | Description |
| --- | --- | --- |
| `pm3 start PROGRAM [ARGS...]` | | Start a program. See [Starting processes](/docs/process-management/start/). |
| `pm3 stop TARGET...` | | Stop processes. |
| `pm3 restart TARGET...` | `reload` | Restart processes, or start stopped ones. |
| `pm3 delete TARGET...` | `remove`, `rm` | Stop processes and remove them from the list. |
| `pm3 list` | `ls`, `status` | Show all processes. |

### pm3 start options

| Option | Description |
| --- | --- |
| `--name NAME` | Process name. Defaults to the file name without its extension. |
| `--interpreter PATH` | Run the program with this interpreter instead of the one picked from the extension. |
| `-m`, `--max-size MB` | Rotate each log file when it grows past this many megabytes. |
| `--` | Ends `pm3` options; everything after it goes to the program. |

## Logs and monitoring

| Command | Aliases | Description |
| --- | --- | --- |
| `pm3 logs [TARGET...] [--lines N]` | | Print the last N lines (default 25) and follow new output. |
| `pm3 flush [TARGET...]` | `clear` | Empty log files. All processes when no target is given. |
| `pm3 monit` | `monitor` | Open the [terminal monitor](/docs/monitoring/monit/). |
| `pm3 metrics NAME [--since SECS]` | | Print recent CPU and memory samples for one process. |

### Metrics

```sh
pm3 metrics api
pm3 metrics 2 --since 3600
```

`pm3 metrics` takes one process name or ID and prints the samples from the last `--since` seconds (default 60), oldest first. The daemon records one sample per second and keeps 24 hours of history.

```text
TIME(unix)  CPU%    MEM(MiB)
1766400000     0.7       38.4
1766400001     1.2       38.5
```

`TIME(unix)` is a Unix timestamp in seconds, `CPU%` is CPU usage and `MEM(MiB)` is memory in mebibytes.

## Persistence

| Command | Aliases | Description |
| --- | --- | --- |
| `pm3 save` | `dump` | Save the current process list to `~/.pm3/configs`. |
| `pm3 revive` | `resurrect` | Replace the current list with the saved one. |

## Daemon

| Command | Description |
| --- | --- |
| `pm3 ping` | Check that the daemon is reachable. |

The daemon itself is managed with systemd; see [systemd and multiple users](/docs/configuration/systemd/#managing-the-service).

## Installer

```sh
sudo sh install.sh [--user USER] [--version TAG] [--from-dir DIR] [--uninstall] [--yes]
```

See [Installation](/docs/getting-started/installation/#installer-options).
