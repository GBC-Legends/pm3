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

The output is a bordered table with one row per process and the totals in its last row:

```text
┌────┬────────┬───────────────┬─────┬──────┬─────────┬────────┬──────┬──────┐
│ ID │ NAME   │ STATUS        │ RST │  CPU │     MEM │ UPTIME │  PID │ USER │
├────┼────────┼───────────────┼─────┼──────┼─────────┼────────┼──────┼──────┤
│  1 │ api    │ ● running     │   0 │ 3.1% │ 84.0 MB │ 2h 4m  │ 4121 │ app  │
│  2 │ worker │ × errored (1) │  15 │    - │       - │ -      │    - │ app  │
│  3 │ cron   │ ○ stopped     │   0 │    - │       - │ -      │    - │ -    │
├────┴────────┴───────────────┴─────┴──────┴─────────┴────────┴──────┴──────┤
│ 1 running · 1 errored · 1 stopped   CPU 3.1%   MEM 84.0 MB                │
└───────────────────────────────────────────────────────────────────────────┘
```

| Column | Meaning |
| --- | --- |
| `ID` | Numeric ID. Use it, or the name, in other commands. It stays the same across `pm3 save`, `pm3 revive` and daemon restarts. |
| `NAME` | The process name. |
| `STATUS` | The state, with the last exit code in parentheses where there is one. See [Statuses](#statuses). |
| `RST` | How many times PM3 restarted the process after it exited on its own. Yellow when it is above zero. |
| `CPU` | Current CPU usage of the whole [process tree](#cpu-and-memory). Yellow from 50 %, red from 85 %. |
| `MEM` | Current memory usage of the whole process tree. Yellow from 512 MB, red from 2 GB. |
| `UPTIME` | How long it has been running. |
| `PID` | Operating system process ID while running, otherwise `-`. |
| `USER` | The account the process runs as. |

The last row counts processes per status and adds up the CPU and memory of the running ones. Without a terminal, or with `NO_COLOR` set, the table is the same, without colours.

When the table is wider than the terminal, `PID` and `USER` are left out first; if it is still too wide, long names are cut with `…`. The frame always stays closed.

The frame uses box drawing characters that the console fonts of Windows and PuTTY have, so the table reads the same in a Linux terminal and over SSH from Windows. With `TERM=dumb`, a locale without UTF-8 (such as `LANG=C`), or `PM3_GLYPHS=ascii`, pm3 prints a plain ASCII table instead (`+----+`, `|`). `PM3_GLYPHS=unicode` forces box drawing.

For scripts, `pm3 list --json` prints an array with one object per process (`id`, `name`, `status`, `pid`, `uptime_secs`, `cpu_percent`, `mem_bytes`, `user`, `exit_code`, `restarts`, `last_exit`).

## CPU and memory

CPU and memory are counted for the **whole process tree**: the program pm3 started and every process below it — its children, their children, and the other members of its process group. So `npm start` or a shell script that starts your app shows what the app really uses, not the few megabytes of the wrapper. The daemon reads them for all processes in one pass over `/proc` each second.

The same numbers are in [`pm3 metrics`](/docs/reference/cli/#metrics) and [`pm3 monit`](/docs/monitoring/monit/), and are what [`max-memory`](/docs/process-management/start/#memory-limit) compares with. `pm3 describe` also shows the part of the first process:

```text
┌────────┬───────────────────────────────────────────────┐
│ cpu    │ 12.0% (first process 0.1%)                    │
│ memory │ 120.4 MiB for 3 processes (first one 3.3 MiB) │
└────────┴───────────────────────────────────────────────┘
```

Memory is the sum of the resident memory (RSS) of each process. Workers forked from one parent share some of their memory, and that part is counted once per worker, so the total can be higher than what the tree really takes.

## Statuses

- **● running** — the process is alive.
- **○ stopped** — you stopped it with `pm3 stop` (or it was saved as stopped), or it exited with one of its [`--stop-exit-codes`](/docs/process-management/start/#automatic-restarts), shown in parentheses.
- **◊ restarting** — the process exited on its own and PM3 is about to start it again. The code of the last exit is shown in parentheses, for example `◊ restarting (1)`. Restarts wait 100 ms, doubling on each quick exit up to 15 s, and never less than `--restart-delay`.
- **× errored** — the process exited quickly (within a second of starting) 15 times in a row, or the number set with `--max-restarts`, so PM3 stopped trying. Fix the cause — `pm3 logs NAME --err` shows why it exited — then run `pm3 restart NAME`. `pm3 reset NAME` sets the counters back to zero.
- **○ exited** — the process ended by itself and automatic restarts are turned off for it (`pm3 start --no-autorestart`). The exit code is shown in parentheses.

## Details of one process

```sh
pm3 describe api
```

`pm3 describe` (alias `show`) prints the status, PID, restart count, last exit, the reason and time of the last restart, CPU and memory of one process, together with its command line, working directory, the names of its environment variables (not their values), its `.env` file, restart settings, memory limit, schedule and log files. See [Inspecting a process](/docs/process-management/start/#inspecting-a-process) for an example.

## Checking the daemon

`pm3 ping` asks the daemon to reply. If the daemon is not running, any command says so and prints the commands to start it and to read its log; see [systemd and multiple users](/docs/configuration/systemd/#managing-the-service).
