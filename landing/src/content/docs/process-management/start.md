---
title: Starting processes
description: Start executables and scripts with pm3 start, name them, pass arguments, set their environment, restart rules, memory limit, schedule and logs.
order: 1
---

# Starting processes

```sh
pm3 start [OPTIONS] PROGRAM [ARGS...]
```

`pm3 start` asks your daemon to launch a program and keep track of it. The process starts in the background and appears in `pm3 list`.

As with PM2, pm3's own options are recognised anywhere before `--`, before or after the program, and both `--name api` and `--name=api` work. Flags pm3 does not know go to the program:

```sh
pm3 start server.js --name api --verbose
```

Here `--name api` is for pm3, and `server.js` gets `--verbose`. `--port` is the one exception: it is pm3's only before the program. After the program it goes to the program, as in PM2 and in earlier releases of pm3:

```sh
pm3 start --port 3000 server.js    # pm3 sets PORT=3000
pm3 start server.js --port 3000    # server.js gets --port 3000
``` Everything after `--` goes to the program unchanged, which is how you pass it a flag pm3 also has:

```sh
pm3 start app.js --name api -- --name x    # app.js gets --name x
```

## What you see

```text
$ pm3 start --name api server.js
√ api (1) started in 9 ms
```

After the process is spawned, `pm3 start` watches it for about a second. If it exits in that time — a missing module, a port in use, a syntax error — you get the reason at once instead of a process that keeps restarting in the background:

```text
√ api (1) started in 9 ms
× pm3: api exited right after it started
  status       restarting
  exit code    1
  last stderr  Error: listen EADDRINUSE: address already in use :::3000
  stderr log   /home/deploy/.pm3/processes/api/stderr.log
  hint: full output: pm3 logs api --nostream -n 100
  hint: definition and environment: pm3 describe api
```

`--no-wait` returns as soon as the daemon has spawned the program.

Before anything is sent to the daemon, `pm3 start` checks that the program exists. If it is not found you get the directories it searched and, if a file of that name is in the current directory, the command to run it (`pm3 start ./worker`). See [Errors](/docs/reference/cli/#errors).

## Options

| Option | Description |
| --- | --- |
| `-n`, `--name NAME` | Process name. Defaults to the file name without its extension. |
| `--interpreter PROGRAM` | Run the script with this interpreter instead of the one picked from the extension. |
| `--cwd DIR` | Working directory. Defaults to the current directory. |
| `-e`, `--env KEY=VALUE` | Set a variable in the process's `.env`. Repeatable. |
| `--env-file FILE` | Add the variables of a `KEY=value` file to the process's `.env`. |
| `-m`, `--max-size MB` | Rotate each log file at this size, in whole MiB (1 to 65 535; default 10). |
| `--log-timestamps` | Start every line in the log files with the local time. See [Logs](/docs/monitoring/logs/#timestamps-in-the-files). |
| `--log-dir DIR` | Keep `stdout.log`, `stderr.log` and their archives in `DIR` instead of `~/.pm3/processes/NAME`. |
| `--no-autorestart` | Do not restart the program when it exits on its own. |
| `--max-restarts N` | Give up after this many quick crashes in a row (default 15). |
| `--restart-delay DURATION` | Wait at least this long before each automatic restart (`5s`; default `0`, at most `1h`). |
| `--stop-exit-codes CODE...` | Exit codes that mean "done": not restarted, shown as stopped (`0 2` or `0,2`). |
| `--max-memory SIZE` | Restart when the whole process tree stays above this memory (`500M`, `1G`). |
| `--cron SCHEDULE` | Restart on this schedule, in server time (`"0 3 * * *"`: every night at 3:00). |
| `--kill-timeout DURATION` | How long `pm3 stop` waits after `SIGTERM` before `SIGKILL` (`10s`, `500ms`; default `5s`). |
| `-i`, `--instances N` | Run `N` copies as a [cluster](/docs/process-management/clusters/), 1 to 1024. Instance k gets `PM3_INSTANCE=k`. |
| `-p`, `--port PORT` | Before the program only. The port it listens on: the process gets `PORT`, unless its `.env` already sets it; instance k of a cluster gets `port + k`. The port must be free when it starts. |
| `--no-wait` | Do not watch the first second for a crash. |

To run several copies of one program, each on its own port:

```sh
pm3 start -i 4 --port 3000 --name web web.js
```

See [Clusters](/docs/process-management/clusters/). To describe processes, clusters and jobs together, use a [project file](/docs/process-management/projects/).

## The working directory

The process runs in the directory **you ran `pm3 start` from**. Relative paths inside your app resolve from there, so start it from the app's own folder:

```sh
cd /srv/api
pm3 start server.js
```

`--cwd DIR` runs it in another directory instead. A relative `DIR` is resolved from the current directory, and it must exist:

```sh
pm3 start --cwd /srv/api /srv/api/server.js
```

Script paths are stored as absolute paths, so the saved definition does not depend on where you ran `pm3 start`.

## Naming processes

Without `--name`, the process is named after the file without its extension — `server.js` becomes `server`. Names may contain letters, digits, `.`, `_` and `-`.

```sh
pm3 start --name api server.js
```

Names must be unique: starting a process under the name of one that is running is refused, with a hint to `pm3 restart` it or to pick another name. If a stopped process has that name, `pm3 start` starts its existing definition again; `pm3 start api` (a name or id alone, with no file of that name in the current directory) does the same.

You can refer to a process by its **name** or its numeric **ID** in every other command.

## Scripts and interpreters

When the file has a known script extension, PM3 runs it with the matching interpreter:

| Extension | Interpreter |
| --- | --- |
| `.js`, `.mjs`, `.cjs` | `node` |
| `.ts`, `.tsx` | `ts-node` |
| `.py`, `.pyw` | `python3` |
| `.sh`, `.bash` | `bash` |
| `.zsh`, `.fish` | `zsh`, `fish` |
| `.rb` | `ruby` |
| `.php` | `php` |
| `.pl` | `perl` |
| `.lua` | `lua` |

Anything else is run directly, so binaries and scripts with a `#!` line work as long as they are executable. If the file is not executable, the error suggests `chmod +x`; if it has no `#!` line, start it through its interpreter.

Use `--interpreter` to pick a different one:

```sh
pm3 start --interpreter /opt/venvs/app/bin/python app.py
pm3 start --interpreter bun index.js
pm3 start --interpreter bash ./deploy-hook
```

The interpreter is looked up on **your** `PATH` when you run `pm3 start`, and its full path is stored. This matters for tools installed per shell session, such as nvm: the daemon runs under systemd and does not read `.bashrc`, so PM3 records the absolute path you had when you started the process. If the interpreter is not found, the error lists the `PATH` it searched.

## Passing arguments

Words after the program are passed to it, and so are flags pm3 does not know. Anything after `--` is passed as is, even if pm3 has an option of that name:

```sh
pm3 start ./bin/worker queue-a
pm3 start server.js --name api --port 3000 --host 0.0.0.0    # server.js gets --port 3000 --host 0.0.0.0
pm3 start ./bin/tool -- --env production --cwd /tmp
```

## Limiting log size

`--max-size` (or `-m`) sets the maximum size of each log file in whole megabytes, at least 1. When a log would grow past it, PM3 rotates the file into a gzip archive. The default is 10. See [Logs](/docs/monitoring/logs/#log-rotation).

```sh
pm3 start --name api --max-size 50 server.js
```

## Environment variables

Each process gets only the variables in its own file, `~/.pm3/processes/NAME/.env`. `pm3 start` creates it from a small base (`PATH`, `HOME`, `USER`, locale and a few more), the app defaults in [`~/.pm3/pm3.kdl`](/docs/configuration/pm3-env/), `PYTHONUNBUFFERED=1`, the variables of `--env-file` and the `--env` values, in that order, so `--env` wins:

```sh
pm3 start --name api --env-file .env.production -e PORT=3000 server.js
```

To change a variable later, edit the file and run `pm3 restart api`. See [Environment variables](/docs/configuration/environment/).

## Keeping processes across reboots

Starting a process does not save it. Run [`pm3 save`](/docs/process-management/save-and-revive/) when your list looks the way you want it after a reboot.

## Automatic restarts

When a process exits on its own, PM3 starts it again. The first restart waits 100 ms and the wait doubles after each quick exit, up to 15 seconds. A run that lasts longer than a second resets the count. After 15 quick exits in a row the process is marked `errored` and left alone until you run `pm3 restart`. `pm3 list` shows the number of restarts in the `RST` column.

Each part of this can be changed when you start the process:

```sh
pm3 start worker.js --max-restarts 5 --restart-delay 5s
pm3 start job.sh --stop-exit-codes 0 2
pm3 start once.sh --no-autorestart
```

- `--max-restarts N` sets how many quick exits in a row are allowed before the process is marked `errored`. `0` gives up after the first one.
- `--restart-delay DURATION` puts a floor under the wait: every restart waits at least this long, and longer while the back-off is above it. At most `1h`.
- `--stop-exit-codes 0 2` (or `0,2`) lists exit codes that mean the program is done. Such an exit is not restarted: the process is shown as `○ stopped` with its code. Other exits are restarted as usual.
- `--no-autorestart` turns restarts off: the process is shown as `exited` with its exit code instead.

`pm3 reset NAME` (or `all`) sets the restart counters back to zero. It starts and stops nothing; use it after you fixed the cause of a crash loop, so the `RST` column and the give-up count start fresh.

Every restart has a reason. `pm3 describe` shows the last one, and the process's stdout log gets a line with it:

```text
[pm3] restarted: exited with code 1
```

The reasons are `exited with code N`, `killed by signal SIGKILL (9)`, `memory … over max-memory …`, `cron "…"`, `unhealthy: …` from a [health check](/docs/process-management/health/), `pm3 up`, `pm3 restart` and `pm3 reload`.

The limits live in the process's saved definition, `~/.pm3/configs/NAME.kdl`: the `restart`, `max-restarts`, `min-uptime`, `restart-delay`, `stop-exit-codes` and `kill-timeout` lines. In a [project file](/docs/process-management/infra-file/#processes-and-clusters) they are settings of the same names. Edit the file after `pm3 save`, check it with `pm3 check` and run `pm3 revive` to apply it. See [Save and revive](/docs/process-management/save-and-revive/#the-saved-files).

## Memory limit

```sh
pm3 start server.js --name api --max-memory 500M
```

`--max-memory` restarts a process that uses too much memory. The size is written like `500M`, `1.5G`, `512k`, `200MB`, `2GiB` or a number of bytes, and must be at least `1M`.

The memory counted is that of the [whole process tree](/docs/process-management/list/#cpu-and-memory): the program and every process it started. When it stays above the limit for 3 samples in a row (one sample per second), PM3 restarts the process the normal way: `SIGTERM`, then `SIGKILL` after the kill timeout. The reason is shown in `pm3 describe` and written to the log, for example `memory 812.0 MiB over max-memory 500M for 3 samples in a row`.

## Restart on a schedule

```sh
pm3 start server.js --name api --cron "0 3 * * *"
```

`--cron` restarts a running process at set times. Quote the schedule so the shell does not expand the `*`. It has the five fields of system cron: minute, hour, day of the month, month and day of the week. A sixth field in front, for seconds, and `@every 15m` work too, as in [job schedules](/docs/process-management/jobs/#schedules).

For a command that should run on a schedule and end, rather than a process to restart, use a [job](/docs/process-management/jobs/#a-job-or-cron).

| Field | Values |
| --- | --- |
| minute | 0 to 59 |
| hour | 0 to 23 |
| day of the month | 1 to 31 |
| month | 1 to 12, or `jan` to `dec` |
| day of the week | 0 to 7 (0 and 7 are Sunday), or `sun` to `sat` |

Each field takes `*`, a list (`1,15`), a range (`1-5`) and a step (`*/10`, `0-30/5`). `@hourly`, `@daily`, `@midnight`, `@weekly`, `@monthly`, `@yearly` and `@annually` work too. An invalid schedule is refused with the reason, for example `hour 25 is out of range (0-23)`.

- Times are the server's local time. `pm3 describe` shows the next run: `cron  0 3 * * * · next 2026-12-28 03:00`.
- Only running processes are restarted. A stopped process stays stopped.
- Runs missed while the daemon was down are not caught up.
- Daylight saving works as in system cron: a job at a fixed time in the hour that is skipped in spring runs at the first minute after the jump; in the hour that repeats in autumn it runs once.

## Log files

`--log-timestamps` starts every line in the log files with the local time, so you can see when something was written and search by time with `pm3 logs --since`. `--log-dir DIR` keeps the log files in another directory, for example next to your app. See [Logs](/docs/monitoring/logs/).

```sh
pm3 start server.js --name api --log-timestamps --log-dir /srv/api/logs
```

## Inspecting a process

```sh
pm3 describe api
```

`pm3 describe` (alias `show`) prints one process's status, last exit, the reason of its last restart, CPU and memory, command line, working directory, the names of its environment variables (not their values), its `.env` file, its restart settings, memory limit and schedule, and its log files:

```text
┌──────────────┬──────────────────────────────────────────────────┐
│ name         │ api                                              │
│ id           │ 1                                                │
│ type         │ process                                          │
│ status       │ running                                          │
│ pid          │ 4121                                             │
│ started      │ 2026-12-27 11:02 (2h 4m ago)                     │
│ restarts     │ 2                                                │
│ last exit    │ 1                                                │
│ last restart │ exited with code 1 · 2h 4m ago                   │
│ cpu          │ 12.0% (first process 0.1%)                       │
│ memory       │ 120.4 MiB for 3 processes (first one 3.3 MiB)    │
│ user         │ deploy                                           │
│ command      │ /usr/bin/npm start                               │
│ cwd          │ /srv/api                                         │
│ env          │ HOME, LANG, PATH, PORT, USER                     │
│ env file     │ /home/deploy/.pm3/processes/api/.env             │
│ autorestart  │ true (max 15 quick restarts, min uptime 1000 ms) │
│ max memory   │ 500M (restart after 3 samples in a row above it) │
│ cron         │ 0 3 * * * · next 2026-12-28 03:00                │
│ kill timeout │ 5000 ms                                          │
│ stdout log   │ /home/deploy/.pm3/processes/api/stdout.log       │
│ stderr log   │ /home/deploy/.pm3/processes/api/stderr.log       │
│ log rotation │ at 10 MiB, keeps 5 gzip archives                 │
└──────────────┴──────────────────────────────────────────────────┘
```

`cpu` and `memory` are for the whole process tree; the part of the first process is shown when there are more. For a process killed by a signal, `last exit` shows `killed by signal 9`.
