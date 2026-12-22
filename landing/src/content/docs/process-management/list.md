---
title: Listing processes
description: See every process the daemon manages with pm3 list.
order: 2
---

# Listing processes

```sh
pm3 list
```

`pm3 ls` and `pm3 status` are aliases.

The output is a table with one row per process:

| Column | Meaning |
| --- | --- |
| `ID` | Numeric ID. Use it, or the name, in other commands. |
| `NAME` | The process name. |
| `PID` | Operating system process ID while running, otherwise `-`. |
| `STATUS` | `RUNNING`, `STOPPED`, or `EXITED (code)` when the process ended on its own. |
| `CPU%` | Current CPU usage. |
| `MEM` | Current memory usage. |
| `USER` | The account the process runs as. |
| `UPTIME` | How long it has been running. |

## Statuses

- **RUNNING** — the process is alive.
- **STOPPED** — you stopped it with `pm3 stop` (or it was saved as stopped).
- **EXITED** — the process ended by itself. The exit code is shown in parentheses. Start it again with `pm3 restart NAME`.

## Checking the daemon

`pm3 ping` asks the daemon to reply. If it fails, your service is not running; see [systemd and multiple users](/docs/configuration/systemd/#managing-the-service).
