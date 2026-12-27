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

The output is a table with one row per process and a footer with the totals:

```text
 ID  NAME     STATUS          ↺  CPU       MEM          UPTIME   PID    USER
  1  api      ● running       0  ▂  3.1%   ▅  84.0 MB   2h 4m    4121   deploy
  2  worker   ✖ errored (1)  15  -         -            -        -      deploy
  3  cron     ○ stopped       0  -         -            -        -      -
1 running · 1 errored · 1 stopped   CPU 3.1%   MEM 84.0 MB
```

| Column | Meaning |
| --- | --- |
| `ID` | Numeric ID. Use it, or the name, in other commands. It stays the same across `pm3 save`, `pm3 revive` and daemon restarts. |
| `NAME` | The process name. |
| `STATUS` | The state, with the last exit code in parentheses where there is one. See [Statuses](#statuses). |
| `↺` | How many times PM3 restarted the process after it exited on its own. |
| `CPU` | Current CPU usage, with a small bar. |
| `MEM` | Current memory usage, with a bar relative to the largest process. |
| `UPTIME` | How long it has been running. |
| `PID` | Operating system process ID while running, otherwise `-`. |
| `USER` | The account the process runs as. |

`PID` and `USER` are left out when the terminal is narrower than 96 columns. The footer counts processes per status and adds up the CPU and memory of the running ones.

For scripts, `pm3 list --json` prints an array with one object per process (`id`, `name`, `status`, `pid`, `uptime_secs`, `cpu_percent`, `mem_bytes`, `user`, `exit_code`, `restarts`, `last_exit`).

## Statuses

- **● running** — the process is alive.
- **○ stopped** — you stopped it with `pm3 stop` (or it was saved as stopped).
- **↻ restarting** — the process exited on its own and PM3 is about to start it again. The code of the last exit is shown in parentheses, for example `↻ restarting (1)`. Restarts wait 100 ms, doubling on each quick exit up to 15 s.
- **✖ errored** — the process exited quickly (within a second of starting) 15 times in a row, so PM3 stopped trying. Fix the cause — `pm3 logs NAME --err` shows why it exited — then run `pm3 restart NAME`.
- **◌ exited** — the process ended by itself and automatic restarts are turned off for it (`pm3 start --no-autorestart`). The exit code is shown in parentheses.

## Details of one process

```sh
pm3 describe api
```

`pm3 describe` (alias `show`) prints the status, PID, restart count, last exit code, CPU and memory of one process, together with its command line, working directory, the names of its environment variables (not their values), its `.env` file, restart settings and log files.

## Checking the daemon

`pm3 ping` asks the daemon to reply. If the daemon is not running, any command says so and prints the commands to start it and to read its log; see [systemd and multiple users](/docs/configuration/systemd/#managing-the-service).
