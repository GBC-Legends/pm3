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
| `STATUS` | `RUNNING`, `STOPPED`, `RESTARTING`, `ERRORED`, or `EXITED (code)`. |
| `↺` | How many times PM3 restarted the process after it exited on its own. |
| `CPU%` | Current CPU usage. |
| `MEM` | Current memory usage. |
| `USER` | The account the process runs as. |
| `UPTIME` | How long it has been running. |

## Statuses

- **RUNNING** — the process is alive.
- **STOPPED** — you stopped it with `pm3 stop` (or it was saved as stopped).
- **RESTARTING** — the process exited on its own and PM3 is about to start it again. Restarts wait 100 ms, doubling on each quick exit up to 15 s.
- **ERRORED** — the process exited quickly (within a second of starting) 15 times in a row, so PM3 stopped trying. Fix the cause, then run `pm3 restart NAME`.
- **EXITED** — the process ended by itself and automatic restarts are turned off for it. The exit code is shown in parentheses.

## Checking the daemon

`pm3 ping` asks the daemon to reply. If it fails, your service is not running; see [systemd and multiple users](/docs/configuration/systemd/#managing-the-service).
