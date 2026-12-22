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

The monitor talks to **your** daemon: it reads the address of your daemon's local metrics endpoint from `~/.pm3`, so two accounts on the same host never see each other's metrics. To watch another account's processes, run it as that account:

```sh
sudo -H -u ubuntu pm3 monit
```

The metrics endpoint listens on `127.0.0.1` by default. Its address is set in [`~/.pm3/pm3.env`](/docs/configuration/pm3-env/).
