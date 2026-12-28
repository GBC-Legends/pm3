---
title: Jobs
description: Run a command on a schedule, with seconds, @every and time zones, retries, timeouts, a history of every run and the output of each run.
order: 9
---

# Jobs

A job is a command that runs to its end on a schedule: a backup at night, a report every hour, a cleanup every ten minutes. Each run gets a number, a result and a place in the job's history, and its output is marked off in the job's log.

```kdl
job "backup" {
    run "./backup.sh"
    schedule "0 3 * * *"
}
```

```sh
pm3 up                          # the schedule starts
pm3 job run backup              # run it now
pm3 job history backup          # its last runs
pm3 logs backup --run last      # the output of the last run
```

Jobs are written in a [project file](/docs/process-management/projects/). Only `run` and `schedule` are required.

## Settings

| Setting | Default | Meaning |
| --- | --- | --- |
| `schedule` | required | When it runs: cron fields, `@daily` and the like, or `@every 15m`. See [Schedules](#schedules). |
| `timezone` | the server's | The time zone of the schedule, such as `"Europe/Moscow"`. |
| `timeout` | none | A run that takes longer is stopped and counts as `timeout`: `"1h"`, `"30m"`. |
| `retries` | `0` | How many times a failed or timed-out run is tried again, at most 100. |
| `retry-delay` | `"0s"` | How long to wait before each try. |
| `concurrency` | `"forbid"` | What happens when a run is due while the previous one still goes on: `"forbid"`, `"replace"` or `"allow"`. See [Overlapping runs](#overlapping-runs). |
| `catch-up` | `#false` | With `#true`, a run missed while the daemon was down is made up once when it starts again. |
| `keep-runs` | `50` | How many runs the history keeps, 1 to 10 000. |

A job also takes the settings every entity has: `cwd`, `active`, `env-file`, `kill-timeout`, `stop-exit-codes`, `max-memory`, `max-log-size`, `log-timestamps`, `log-dir` and `depends-on`. See the [infra.pm3.kdl reference](/docs/process-management/infra-file/#every-setting).

A job is not restarted when it ends, so `restart`, `max-restarts`, `min-uptime`, `restart-delay` and `cron` are errors in a job, and so are `health`, `port` and `instances`. In a `process`, `schedule` is an error with a hint: a process that should restart on a schedule uses [`cron`](#a-job-or-cron).

```kdl
job "report" {
    run "python3 report.py --daily"
    schedule "30 6 * * 1-5"
    timezone "Europe/Berlin"
    timeout "20m"
    retries 2
    retry-delay "1m"
    env-file ".env"
}
```

## Schedules

Five cron fields, or six with the seconds first:

| Field | Values |
| --- | --- |
| second (only with six fields) | 0 to 59 |
| minute | 0 to 59 |
| hour | 0 to 23 |
| day of the month | 1 to 31 |
| month | 1 to 12, or `jan` to `dec` |
| day of the week | 0 to 7 (0 and 7 are Sunday), or `sun` to `sat` |

Each field takes `*`, a number, a list (`1,15`), a range (`1-5`) and a step (`*/10`, `0-30/5`). As in system cron, when both the day of the month and the day of the week are restricted, either one matching is enough.

| Schedule | Runs |
| --- | --- |
| `"0 3 * * *"` | every night at 03:00 |
| `"*/10 * * * * *"` | every 10 seconds |
| `"30 6 * * 1-5"` | at 06:30 on weekdays |
| `"@hourly"`, `"@daily"` (`"@midnight"`), `"@weekly"`, `"@monthly"`, `"@yearly"` (`"@annually"`) | at the start of each hour, day, week, month or year |
| `"@every 15m"` | every 15 minutes; also `30s`, `1h30m`, `2d` |

`@every` is a fixed interval, not a time of day. It is counted from the last scheduled run, or from the moment the schedule starts, and is at least one second.

An invalid schedule is an error with the reason, such as `hour 25 is out of range (0-23)`.

### Time zones

Without `timezone`, a schedule follows the server's local time. With `timezone "Europe/Moscow"`, it follows that zone, read from the system time zone database in `/usr/share/zoneinfo` (the `tzdata` package; `TZDIR` names another directory). If the zone cannot be found there, the job runs in UTC and `pm3 describe` says why. `UTC` works without the database.

See [The scheduler](#the-scheduler) for how the server's zone is found and how daylight saving time is handled.

## Runs

A run ends in one of these results:

| Result | Meaning |
| --- | --- |
| `running` | It is still going. |
| `succeeded` | It exited with code 0. |
| `failed` | It exited with another code or was ended by a signal, or it could not start. |
| `timeout` | It ran longer than `timeout` and was stopped. |
| `skipped` | It was due while the previous run still went on, with `concurrency "forbid"`. |
| `cancelled` | It was stopped by `pm3 job cancel`, by `pm3 stop`, or by a newer run with `concurrency "replace"`. |

Each run gets two variables on top of the job's `.env`: `PM3_JOB_RUN`, the run's number, and `PM3_JOB_TRIGGER`, why it started: `schedule`, `pm3 job run`, `retry 1`, `retry 2` …, `catch-up`, or `depends-on` when it ran before an entity that [depends on it](/docs/process-management/projects/#a-job-in-depends-on).

A `failed` or `timeout` run is tried again up to `retries` times, each after `retry-delay`. Every try is a run of its own in the history.

### Overlapping runs

When a run is due and the previous one still goes on, `concurrency` decides:

| `concurrency` | What happens |
| --- | --- |
| `"forbid"` (default) | The new run is not started. It is recorded as `skipped`, and the log gets `[pm3] ── run #43 skipped: run #42 is still going ──`. `pm3 job run` says so and exits with status 1. |
| `"replace"` | The running one is stopped and recorded as `cancelled`; the new one starts. |
| `"allow"` | Both run. |

### Starting and stopping the schedule

`pm3 up` turns the schedule on; it does not run the job at once. `pm3 stop backup` turns the schedule off, and stops a run that is going on. `pm3 start backup` turns it on again. `pm3 job run` works while the schedule is off.

### Catch-up

With `catch-up #true`, when the daemon starts and the schedule had a time between the job's last run and now, the job runs once, with the trigger `catch-up`. Only one run is made up, however many were missed. A job that has never run, or whose schedule is off, is not caught up. Without `catch-up`, missed times are skipped.

## Commands

```sh
pm3 job run backup        # start a run now, outside the schedule
pm3 job history backup    # its runs (alias: pm3 job runs)
pm3 job cancel backup     # stop the run that is going on
```

`pm3 job run` prints the number of the run and how to read its output:

```text
√ backup: run #44 started
  its output: pm3 logs backup --run 44
```

`pm3 job history` lists the runs the history keeps, oldest first:

```text
backup  schedule 0 3 * * * · next 2026-12-29 03:00:00
RUN  STARTED              TOOK    RESULT           TRIGGER
√ #41  2026-12-26 03:00:00  4m 8s   succeeded        schedule
× #42  2026-12-27 03:00:00  12s     failed (exit 1)  schedule
√ #43  2026-12-27 03:00:42  4m 12s  succeeded        retry 1
√ #44  2026-12-28 10:15:31  3m 55s  succeeded        pm3 job run
```

When the schedule is off, the first line says `not scheduled (stopped)`. With `--json` you get the job, its schedule, time zone, next run (Unix ms) and its runs, each with `run`, `trigger`, `due`, `start`, `end`, `result`, `code`, `signal` and `peak_mem`.

`pm3 job cancel` stops every run of the job that is going on, the way `pm3 stop` stops a process, and records them as `cancelled`. If nothing is running, it exits with status 1.

The history is kept in `~/.pm3/jobs/NAME/runs.kdl`, written atomically after each change: for each run its number, trigger, the time it was due, start and end, result, exit code or signal, and the most memory its process tree used. Only the last `keep-runs` runs are kept.

`pm3 describe backup` shows the schedule and its time zone, the run settings, and the last and next run. In [`pm3 ls`](/docs/process-management/list/), a job shows the result of its last run (`√ ok 03:00`, `× failed 03:00`, `◊ running`, `○ never`) and the time to the next run (`next 20h 44m`); CPU, memory and PID only while a run is going on.

## The log of a job

A job has one log, like a process, rotated the same way. pm3 marks off each run with a header and a footer line, and puts five blank lines before each header so the runs stand apart:

```text
[pm3] ── run #41 · 2026-12-26 03:00:00 +03:00 · schedule ──
dumping shop
done: 412 MB
[pm3] ── run #41 succeeded · 4m 8s · exit 0 ──





[pm3] ── run #42 · 2026-12-27 03:00:00 +03:00 · schedule ──
dumping shop
[pm3] ── run #42 failed · 12s · exit 1 ──
```

The header has the run's number, when it started, in the job's time zone with its offset, and its trigger. The footer has the result, how long it took and the exit code, or the signal that ended it. Both go into the standard output log; standard error goes to `stderr.log` as usual.

To read one run:

```sh
pm3 logs backup --run last    # the last run
pm3 logs backup --run -2      # the one before it
pm3 logs backup --run 42      # run 42
```

`--run` cuts the run out of the standard output log, from its header to its footer, and also looks in the gzip archives. `-1` is the same as `last`; skipped runs are not counted. A run whose lines were rotated away is reported as `run #42 is not in the log any more`. `--raw` leaves the colour off pm3's own lines; `--json` prints the lines as a list.

## A job or cron?

A `process` can also have a schedule: [`cron`](/docs/process-management/start/#restart-on-a-schedule) restarts a running process at set times. Use a job for work that ends, and `cron` for a long-running program that should start fresh now and then.

| | `cron` on a process | `job` with `schedule` |
| --- | --- | --- |
| What it is for | A program that keeps running | A command that runs to its end |
| At the scheduled time | The running process is restarted | A new run starts |
| Between the times | The process runs | Nothing runs |
| When it exits | Restarted by the restart rules | The run is over: `succeeded` or `failed` |
| A failure | Restarts with back-off, `errored` after too many | `retries` and `retry-delay` |
| When the previous one still runs | Not possible | `concurrency` |
| A time limit | None | `timeout` |
| When stopped | Not restarted on the schedule | Not run on the schedule |
| Missed while the daemon was down | Not caught up | `catch-up #true` runs once |
| Time zone | The server's | The server's, or `timezone` |
| What is recorded | The last restart reason, in `pm3 describe` and the log | Every run: `pm3 job history`, `pm3 logs --run` |

Both use the same [schedule syntax](#schedules).

## The scheduler

pm3 keeps all its timers in one scheduler: the times of jobs and of `cron`, restart delays, job retries and timeouts, and health checks. It is a hierarchical timer wheel, like the one in tokio, with a resolution of 1 ms. One task owns it and sleeps until the next deadline, so nothing waits for a once-a-second tick. On an idle machine a run starts a few milliseconds after its second; the test suite checks a median of at most 5 ms and a 99th percentile of at most 20 ms over 100 runs.

Times of day are worked out on the wall clock and waited for on the monotonic clock. When a timer fires, pm3 compares it with the wall clock: if it fired more than 250 ms early, because the clock was set back, it is placed again. Once a minute pm3 compares the two clocks; if they moved apart, because the clock was set or the machine slept, every timer for a time of day is placed again, and those whose time has passed fire at once.

**Time zones.** pm3 reads time zones itself, without the C library, from the TZif files of the system time zone database, and uses the rule at the end of each file for dates after its last change. The server's zone comes from the `TZ` variable of the daemon (a zone name such as `Europe/Moscow`, a path to a TZif file, or a POSIX rule such as `MSK-3`), otherwise from `/etc/localtime`. If neither can be read, pm3 uses UTC, and `pm3 describe` of a job shows the reason.

**Daylight saving time** is handled as system cron (Vixie cron) does:

- A schedule at fixed times of day, whose minute and hour fields do not start with `*` (`"30 2 * * *"`), runs once a day in any case. If its time falls into the hour that is skipped in spring, it runs right after the change. If it falls into the hour that repeats in autumn, it runs once.
- Other schedules (`"*/15 * * * *"`, `"0 * * * *"`) follow the clock: they have no runs in the skipped hour and run in both copies of the repeated one.
- `@every` is a fixed interval and does not notice the change.
