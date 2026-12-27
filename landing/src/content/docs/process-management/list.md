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
| `ID` | Numeric ID. Use it, or the name, in other commands. It stays the same across `pm3 save`, `pm3 revive` and daemon restarts. |
| `NAME` | The process name. |
| `PID` | Operating system process ID while running, otherwise `-`. |
| `STATUS` | `RUNNING`, `STOPPED`, `RESTARTING`, `ERRORED` or `EXITED`, with an exit code in parentheses where there is one. |
| `↺` | How many times PM3 restarted the process after it exited on its own. |
| `CPU%` | Current CPU usage. |
| `MEM` | Current memory usage. |
| `USER` | The account the process runs as. |
| `UPTIME` | How long it has been running. |

## Statuses

- **RUNNING** — the process is alive.
- **STOPPED** — you stopped it with `pm3 stop` (or it was saved as stopped).
- **RESTARTING** — the process exited on its own and PM3 is about to start it again. The code of the last exit is shown in parentheses, for example `RESTARTING (1)`. Restarts wait 100 ms, doubling on each quick exit up to 15 s.
- **ERRORED** — the process exited quickly (within a second of starting) 15 times in a row, so PM3 stopped trying. Fix the cause, then run `pm3 restart NAME` or `pm3 start NAME`.
- **EXITED** — the process ended by itself and automatic restarts are turned off for it. The exit code is shown in parentheses.

## Details of one process

```sh
pm3 describe api
```

`pm3 describe` (alias `show`) prints the status, PID, restart count, last exit code, CPU and memory of one process, together with its command line, working directory, the names of its environment variables (not their values), its `.env` file, restart settings and log files.

## Checking the daemon

`pm3 ping` asks the daemon to reply. If it fails, your service is not running; see [systemd and multiple users](/docs/configuration/systemd/#managing-the-service).
