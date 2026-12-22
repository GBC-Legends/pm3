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

- **Processes** — every process with its status; the selected one drives the other panels.
- **CPU** and **Memory** — live charts for the selected process.
- **Details** — information about the selected process.
- **Logs** — its output as it arrives.

## Keys

| Key | Action |
| --- | --- |
| `↑` / `k` | Select the previous process |
| `↓` / `j` | Select the next process |
| `s` | Stop the selected process |
| `r` | Restart the selected process |
| `c` | Clear the log panel (the log files are not touched) |
| `PageUp` / `PageDown` | Scroll the log panel |
| `q` / `Esc` | Quit |

## How it gets its data

The monitor talks only to **your** daemon, over the same local, encrypted channel as every other `pm3` command, so two accounts on the same host never see each other's processes or metrics. It opens no extra network port. To watch another account's processes, run it as that account:

```sh
sudo -H -u ubuntu pm3 monit
```

The daemon keeps one CPU and memory sample per second for each process for 24 hours. To read that history without the full-screen view, use [`pm3 metrics`](/docs/reference/cli/#metrics).
