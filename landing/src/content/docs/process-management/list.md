---
title: Listing processes
description: See every project, process, cluster and job the daemon manages with pm3 list.
order: 2
---

# Listing processes

```sh
pm3 list
```

`pm3 ls` and `pm3 status` are aliases.

The output is a tree. Each [project](/docs/process-management/projects/) has a header line with its name, its file, how many of its processes are up, its jobs and its CPU and memory. Its processes, clusters and jobs are listed below it, and the instances of each cluster below the cluster. A project of a single process, job or cluster needs no tree: like the entities started by hand, it is one plain row after the projects, named `project/name` when the two names differ (`solo/bot`). The totals are in the last row:

```text
┌─────┬─────────────┬─────────┬───────────────┬─────┬───────┬──────────┬──────────────┬───────────┬───────┐
│ ID  │ NAME        │ TYPE    │ STATUS        │ RST │   CPU │      MEM │ UPTIME       │ PORT      │   PID │
├─────┴─────────────┴─────────┴───────────────┴─────┴───────┴──────────┴──────────────┴───────────┴───────┤
│ shop  /srv/shop/infra.pm3.kdl                                  5/5 up · 1 job   CPU 18.0%  MEM 398.7 MB │
├─────┬─────────────┬─────────┬───────────────┬─────┬───────┬──────────┬──────────────┬───────────┬───────┤
│ 1   │ ├─ api      │ process │ ● running     │   0 │  3.1% │  88.2 MB │ 2d 4h        │           │ 31204 │
│ 2   │ ├─ web      │ cluster │ ● 4/4 healthy │   2 │ 14.9% │ 310.5 MB │ 2d 4h        │ 3000-3003 │       │
│ 2:0 │ │  ├─ web:0 │         │ ● healthy     │   0 │  3.8% │  77.9 MB │ 2d 4h        │ 3000      │ 31210 │
│ 2:1 │ │  ├─ web:1 │         │ ● healthy     │   2 │  3.6% │  76.1 MB │ 41m 12s      │ 3001      │ 31877 │
│ 2:2 │ │  ├─ web:2 │         │ ● healthy     │   0 │  3.9% │  78.4 MB │ 2d 4h        │ 3002      │ 31214 │
│ 2:3 │ │  └─ web:3 │         │ ● healthy     │   0 │  3.6% │  78.1 MB │ 2d 4h        │ 3003      │ 31216 │
│ 3   │ └─ backup   │ job     │ √ ok 03:00    │     │     - │        - │ next 20h 44m │           │     - │
├─────┼─────────────┼─────────┼───────────────┼─────┼───────┼──────────┼──────────────┼───────────┼───────┤
│ 9   │ bus_times   │ process │ ○ stopped     │   0 │     - │        - │ -            │           │     - │
│ 10  │ scratch     │ process │ × exited (1)  │   3 │     - │        - │ -            │           │     - │
├─────┴─────────────┴─────────┴───────────────┴─────┴───────┴──────────┴──────────────┴───────────┴───────┤
│ 2 projects · 5 running · 1 failed · 1 stopped · 1 job                           CPU 18.0%  MEM 398.7 MB │
└─────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

| Column | Meaning |
| --- | --- |
| `ID` | Numeric ID. Use it, or the name, in other commands. It stays the same across `pm3 save`, `pm3 revive` and daemon restarts. A cluster has one ID; its instances are `ID:0`, `ID:1` and so on. |
| `NAME` | The name, in the tree of its project. Instances are named `web:0`, `web:1`. |
| `TYPE` | `process`, `cluster` or `job`. |
| `STATUS` | The state. See [Statuses](#statuses). |
| `RST` | How many times PM3 restarted the process after it exited on its own; for a cluster, the sum of its instances. Yellow when it is above zero. |
| `CPU` | Current CPU usage of the whole [process tree](#cpu-and-memory); for a cluster, of all its instances. Yellow from 50 %, red from 85 %. |
| `MEM` | Current memory usage of the whole process tree. Yellow from 512 MB, red from 2 GB. |
| `UPTIME` | How long it has been running. For a job, how long the current run has been going, or the time to the next run: `next 20h 44m`. |
| `PORT` | The port of a process or an instance; the range of a cluster. |
| `PID` | Operating system process ID while running, otherwise `-`. |

The last row counts processes and instances per state, then jobs, and adds up the CPU and memory of everything running. Without a terminal, or with `NO_COLOR` set, the table is the same, without colours.

When the table is wider than the terminal, `TYPE`, `RST`, `PORT` and `PID` are left out, and the type and port go after the name: `web  cluster ×4`, `web:0  :3000`, `backup  job`. The file of each project is dropped from its header. If it is still too wide, long names are cut with `…`. The frame always stays closed.

The frame uses box drawing characters that the console fonts of Windows and PuTTY have, so the table reads the same in a Linux terminal and over SSH from Windows. With `TERM=dumb`, a locale without UTF-8 (such as `LANG=C`), or `PM3_GLYPHS=ascii`, pm3 prints a plain ASCII table instead (`+----+`, `|`). `PM3_GLYPHS=unicode` forces box drawing.

## Choosing what to show

```sh
pm3 ls @shop           # one project
pm3 ls shop/api web    # some entities, by name or ID
pm3 ls --compact       # clusters without their instances
pm3 ls --projects      # one line per project
pm3 ls --flat          # no tree: one line per process or instance
```

- `--compact` shows each cluster on one line. An instance that is not running as it should, because it stopped, crashed, or is unhealthy or still starting, is still shown below it.
- `--projects` shows one line per project: its name, file, how many processes are up, its jobs, CPU and memory.
- `--flat` shows the table of pm3 0.6, one line per process or instance, with the user each runs as:

```text
┌─────┬────────┬───────────────┬─────┬──────┬─────────┬─────────┬──────┬──────┐
│  ID │ NAME   │ STATUS        │ RST │  CPU │     MEM │ UPTIME  │  PID │ USER │
├─────┼────────┼───────────────┼─────┼──────┼─────────┼─────────┼──────┼──────┤
│   1 │ api    │ ● running     │   0 │ 3.1% │ 84.0 MB │ 2h 4m   │ 4121 │ app  │
│ 2:0 │ web:0  │ ● running     │   0 │ 3.8% │ 77.9 MB │ 2h 4m   │ 4130 │ app  │
│ 2:1 │ web:1  │ ● running     │   1 │ 3.6% │ 76.1 MB │ 41m 12s │ 4877 │ app  │
│   3 │ worker │ × errored (1) │  15 │    - │       - │ -       │    - │ app  │
│   4 │ cron   │ ○ stopped     │   0 │    - │       - │ -       │    - │ -    │
├─────┴────────┴───────────────┴─────┴──────┴─────────┴─────────┴──────┴──────┤
│ 3 running · 1 errored · 1 stopped   CPU 10.5%   MEM 238.0 MB                │
└─────────────────────────────────────────────────────────────────────────────┘
```

When a cluster runs more or fewer instances than its project file says, after a [`pm3 scale`](/docs/process-management/clusters/#scale), its status is marked with `*`, and a note under the table says what the next `pm3 up` will do.

## JSON output

For scripts, `pm3 ls --json` prints an object:

```json
{
  "projects": [
    {
      "name": "shop", "file": "/srv/shop/infra.pm3.kdl",
      "up": 5, "total": 5, "jobs": 1, "cpu_percent": 18.0, "mem_bytes": 418067251,
      "entities": [ ... ]
    }
  ],
  "entities": [ ... ]
}
```

`projects[].entities` are the entities of each project, and the top-level `entities` those without a project. A process or a job has `id`, `name`, `kind`, `project`, `status`, `health`, `port`, `active`, `pid`, `uptime_secs`, `cpu_percent`, `mem_bytes`, `user`, `exit_code`, `restarts` and `last_exit`. A job also has `last_run` (`result`: `ok`, `failed` or `running`, and `started_at`) and `next_run`, in Unix seconds. A cluster has `id`, `name`, `kind`, `status`, `base_port`, `declared_instances` (what its file says, when that differs), its total `cpu_percent` and `mem_bytes`, and `instances`, one object per instance as for a process, with its `instance` number.

`pm3 ls --flat --json` prints an array with one object per process or instance, as 0.6 did, with `kind`, `project`, `instance`, `port`, `health` and `active` added:

```sh
pm3 ls --flat --json | jq -r '.[] | select(.status != "running") | .name'
```

## CPU and memory

CPU and memory are counted for the **whole process tree**: the program pm3 started and every process below it — its children, their children, and the other members of its process group. So `npm start` or a shell script that starts your app shows what the app really uses, not the few megabytes of the wrapper. The daemon reads them for all processes in one pass over `/proc` each second.

The same numbers are in [`pm3 metrics`](/docs/reference/cli/#metrics) and [`pm3 monit`](/docs/monitoring/monit/), and are what [`max-memory`](/docs/process-management/start/#memory-limit) compares with. `pm3 describe` also shows the part of the first process:

```text
┌────────┬───────────────────────────────────────────────┐
│ cpu    │ 12.0% (first process 0.1%)                    │
│ memory │ 120.4 MiB for 3 processes (first one 3.3 MiB) │
└────────┴───────────────────────────────────────────────┘
```

Memory of a single process is its resident memory (RSS), the figure `ps` and `top` show. For a tree of several processes it is the sum of their proportional set size (PSS): a page that several processes share is split among them, so the shared buffers of a database or the memory forked workers share count once, not once per process. A process whose PSS cannot be read counts its RSS.

## Statuses

- **● running** — the process is alive.
- **○ stopped** — you stopped it with `pm3 stop` (or it was saved as stopped), or it exited with one of its [`--stop-exit-codes`](/docs/process-management/start/#automatic-restarts), shown in parentheses.
- **◊ restarting** — the process exited on its own and PM3 is about to start it again. The code of the last exit is shown in parentheses, for example `◊ restarting (1)`. Restarts wait 100 ms, doubling on each quick exit up to 15 s, and never less than `--restart-delay`.
- **× errored** — the process exited quickly (within a second of starting) 15 times in a row, or the number set with `--max-restarts`, so PM3 stopped trying. Fix the cause — `pm3 logs NAME --err` shows why it exited — then run `pm3 restart NAME`. `pm3 reset NAME` sets the counters back to zero.
- **○ exited** — the process ended by itself and automatic restarts are turned off for it (`pm3 start --no-autorestart`, or `restart "never"`). The exit code is shown in parentheses; a code other than 0 is shown as `× exited (1)` and counts as failed.

With a [health check](/docs/process-management/health/#states), a running process shows its health instead: **● healthy**, **× unhealthy** or **◊ starting**.

A cluster shows how many of its instances are healthy, or running when it has no health check: **● 4/4 healthy**; **◊ 3/4 running** when only some are; **× 0/4 running** when none is and one failed.

A [job](/docs/process-management/jobs/) shows its last run: **√ ok 03:00** or **× failed 03:00**, with the local time it started; **◊ running** while a run is going on; **○ never** before its first run.

## Details of one process

```sh
pm3 describe api
```

`pm3 describe` (alias `show`) prints the status, PID, restart count, last exit, the reason and time of the last restart, CPU and memory of one process, together with its command line, working directory, the names of its environment variables (not their values), its `.env` file, restart settings, memory limit, schedule and log files. See [Inspecting a process](/docs/process-management/start/#inspecting-a-process) for an example.

## Checking the daemon

`pm3 ping` asks the daemon to reply. If the daemon is not running, any command says so and prints the commands to start it and to read its log; see [systemd and multiple users](/docs/configuration/systemd/#managing-the-service).
