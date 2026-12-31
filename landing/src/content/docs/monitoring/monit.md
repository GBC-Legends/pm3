---
title: Terminal monitor
description: Watch processes, CPU, memory and logs live with pm3 monit.
order: 2
---

# Terminal monitor

```sh
pm3 monit
```

`pm3 monit` (or `pm3 monitor`) opens a full-screen dashboard in your terminal. It shows:

- **The header** — the server's CPU, memory and the disk of `~/.pm3`, coloured as they fill.
- **Processes** — first the server itself, then every process, cluster and job with its status, CPU and memory, as the same tree as [`pm3 ls`](/docs/process-management/list/): each project of two or more entities under its name, with its entities below it; then one row for each project of a single entity and each process without a project. The selected one drives the other panels.
- **CPU** and **Memory** — charts for the selected process over the chosen [window](#windows), with the current value in the title. They count the whole [process tree](/docs/process-management/list/#cpu-and-memory): the program and every process it started.
- **Details** — status, PID, uptime, restarts, CPU, memory, user and last exit code.
- **Logs** — the last 200 lines and then new output as it arrives. Long lines wrap; timestamps are dimmed, level words such as `ERROR` and `WARN` are coloured, and lines from stderr are marked with a red bar on the left.

## The server row

The first row is the machine pm3 runs on. With it selected, the charts show the CPU of all cores together (100% is every core busy) and the memory in use against the total, and the details show the host, cores, load, memory, swap, uptime and each disk with its use; the disk of `~/.pm3` is marked and turns yellow and red at the [disk levels](/docs/monitoring/alerts/). The log panel shows the logs of every process, as with `a`. `s`, `r` and `d` do nothing on it.

## Windows

`t` switches the charts between five windows, and `1` to `5` pick one:

| Key | Window | A point every |
| --- | --- | --- |
| `1` | live, the last minute | second, as it arrives |
| `2` | 1 hour | 30 seconds |
| `3` | 24 hours | 10 minutes |
| `4` | 30 days | 6 hours |
| `5` | 1 year | 3 days |

Past the live window the average is drawn as a line and the peak of each point as a fainter line above it, from the [metrics history](/docs/monitoring/metrics-history/). The title says the window; a gap means the daemon was not running or the process did not exist then.

## Projects and clusters

A cluster is shown folded, as one line with its number of instances: `web ×4 +`. Press `Enter` or `→` to show its instances below it, and `←` or `Enter` again to hide them. An instance that is not running as it should, because it stopped, crashed, or is unhealthy or still starting, is shown even when its cluster is folded.

With a cluster selected, the charts and the log panel show all its instances, and `s`, `r` and `d` act on the whole cluster. Select an instance to see only that one; `s` and `r` then act on it. Hiding the instances while one is selected moves the selection to its cluster.

## Keys

| Key | Action |
| --- | --- |
| `?` | Show the keys; any key closes the help |
| `↑` / `k` | Select the previous process |
| `↓` / `j` | Select the next process |
| `Enter` / `→` / `←` | Show or hide the instances of a cluster |
| `o` | Sort the process list: by id, CPU, memory or name |
| `t` | Switch the charts to the next window: live, 1h, 24h, 30d, 1y |
| `1` … `5` | Pick a window |
| `s` | Stop the selected process |
| `r` | Restart the selected process |
| `d` | Delete the selected process |
| `/` | Filter the log panel: type text and press `Enter`; matching is case-insensitive. `Esc` clears the filter |
| `e` | Show stdout and stderr, only stdout, or only stderr |
| `PageUp` / `PageDown` | Scroll the log panel by a page; new output does not move the view |
| `End` / `G` | Back to live output |
| `Home` / `g` | Jump to the oldest loaded line |
| `a` | Show the logs of every process, with the process name on each line; press again for the selected one |
| `w` | Turn line wrapping off or on |
| `c` | Clear the log panel (the log files are not touched) |
| `q` / `Esc` | Quit |

`s`, `r` and `d` ask first: press `y` to go ahead, any other key to cancel.

## How it gets its data

The monitor talks only to **your** daemon, over the same local, encrypted channel as every other `pm3` command, so two accounts on the same host never see each other's processes or metrics. It opens no extra network port. To watch another account's processes, run it as that account:

```sh
sudo -H -u ubuntu pm3 monit
```

The daemon keeps a year of CPU and memory for each process and for the server, in a fixed-size file each; see [Metrics history](/docs/monitoring/metrics-history/). To read that history without the full-screen view, use [`pm3 metrics`](/docs/reference/cli/#metrics).
