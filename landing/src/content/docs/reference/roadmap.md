---
title: Roadmap
description: What is planned next, and what shipped in recent releases.
order: 2
---

# Roadmap

The full list of shipped work is on the [roadmap page](/roadmap/). Follow the [GitHub repository](https://github.com/StegailoDev/pm3) for progress.

## Planned

In release order, without dates.

- **0.8.4, Windows 11**: a release zip with `install.ps1` and a Windows service, then databases and backups there.
- **0.8.x**: backups restored aside on a schedule to verify them (`verify`), and engines built from source where the vendor has no build.
- **Platforms**: `pm3 run` in containers, macOS (launchd), OpenRC.
- **Later**: `pm3-web`, a panel for many servers.

## 0.8.3

A fix for the memory of process trees.

- **Memory of a tree counts shared pages once**: a tree of several processes shows the sum of their PSS, so the shared buffers of a database or the memory of forked workers count once, not once per process. A postgres database that `pm3 ls` showed at 424 MB now shows the 72 MB it takes. A single process keeps its RSS, as `ps` and `top` show it. `max-memory` sees the same figure.

## 0.8.2

MongoDB, and three fixes. See [MongoDB](/docs/databases/databases/#mongodb).

- **MongoDB**: `database "db" { engine "mongodb 8" }`. pm3 downloads MongoDB Community Server, the Database Tools and `mongosh` from MongoDB Inc.'s own hosts, checks them against MongoDB's SHA-256 index, and runs `mongod` as a replica set of one on loopback, so apps have transactions. It makes its own user and the app's, gives `MONGODB_URI` and `DATABASE_URL`, backs up with `mongodump` (`archive` or `bson`), restores, imports from `mongodb://` URLs and dump files, installs minor releases and moves the data to the next series with `pm3 db upgrade`, then raises `featureCompatibilityVersion`. `auth #false` is allowed with a warning; `allow` is an error, since MongoDB has no filter by address.
- **Metrics of 0.8.0**: a `metrics.pm3m` file of 0.8.0 is carried over with every point its new tiers keep, not only the last 24 hours before the daemon started; a process stopped for days keeps its history.
- **A root daemon with `UMask=0077`**: the directories from `/var/lib/pm3` to a database's build and data are opened for passage (0711), so the database's OS user reaches them; existing installations are mended at the next start.
- **`pm3 up` again** starts the entities an earlier `up` left out because something they depend on failed, after their dependencies.
- `pm3 check` shows the warnings of databases: listening outside without TLS or a password, MongoDB without access control.

## 0.8.1

A year of metrics. See [Metrics history](/docs/monitoring/metrics-history/).

- **Tiers**: seconds for 24 hours, minutes for 30 days, 15 minutes for 400 days, each point with its average, maximum and number of samples, about 2.3 MB a process. `tier "1s" keep="365d"` in `pm3.kdl` or in an entity's `metrics` block sets the step and retention of each tier, up to four of them.
- **Files of 0.8.0** are rebuilt into the new layout when the daemon starts, without losing a second; so is a file whose tiers change. A change of tiers restarts nothing.
- **The server**: its CPU, memory, swap, load and disks are sampled each second into `~/.pm3/server/metrics.pm3m`, and exported as `pm3_server_*`.
- **`pm3 monit`**: the server as the first row, with its disks in the details; charts over live, 1 hour, 24 hours, 30 days and a year (`t`, or `1` to `5`), the average as a line and the peak above it.
- **`pm3 metrics`**: `--since 30d`, `--step 1h` and `--server`; tables of coarse points show the peak beside the average.
- The CLI and the daemon speak protocol 6: a 0.8.1 CLI needs a 0.8.1 daemon, as `pm3 update` installs them.

## 0.8.0

Databases next to your processes, alerts and metrics export. See [Databases](/docs/databases/databases/), [Alerts](/docs/monitoring/alerts/) and [Metrics export](/docs/monitoring/metrics-export/).

- **Databases in the project file**: `database "db" { engine "postgres 18" }`, also MySQL, MariaDB, Valkey and SQLite. pm3 installs the vendor's build into a shared store, runs the database as its own OS user on loopback, makes the app's role and databases, and gives the processes that `uses` it `DATABASE_URL` and the engine's variables. Postgres extensions from PGDG packages. `pm3 db url`, `shell`, `rotate`, `trust`; `pm3 engines ls`, `gc`, `repair`.
- **Backups**: a schedule, retention by count or by day, week and month, copies to a directory, S3, SSH or dsync, `encrypt-env`, `before`/`after` hooks and commands of your own. `pm3 db backup`, `backups`, `restore`, `import --from URL | --from-file`, and `pm3 logs db --backup`. `pm3 ls` shows each backup block under its database.
- **Updates**: minor releases on a schedule, with a backup first and the old build back if the new one does not start; `pm3 db update --now`. Another major version is never taken by itself: `pm3 db upgrade --to 18` moves the data (`pg_upgrade` for postgres) and keeps the old copy until `--finish`.
- **Alerts**: Telegram, Slack and webhooks for crashes, failed jobs and backups, a filling disk and rules for memory, CPU, restarts and backup age; `pm3 notify test`. The same notices under `pm3 ls`.
- **The disk**: `warn`, `free` and `critical` levels; at `free` old log archives and sent backups go first, `logs-max-total` caps all logs.
- **Metrics export**: a Prometheus `/metrics` endpoint, VictoriaMetrics and OTLP push.
- **`pm3 schema`, `pm3 explain PATH`** and problems with their fix in `pm3 check --json`, for editors and AI tools.
- **`pm3 init`** finds the databases a project uses and offers `database` blocks for them; `pm3 describe` shows a database with its users.
- **`pm3 update`** downloads with resumable transfers, checks `SHA256SUMS` and rolls back if the new daemon cannot read `~/.pm3`.
- **Windows**: the code builds for Windows without databases and backups, a step towards Windows; there is no Windows release yet.
- `import compose` is not planned: pm3 does not run Docker images.

## 0.7.2

- `pm3 ls` shows a project of a single process, job or cluster as one plain row instead of a header with a one-branch tree. It comes after the projects with a tree, with the processes started by hand, and is named `project/name` when the two names differ.
- `depends-on` a job waits for a run of it: when `pm3 up` or the daemon at boot starts the dependent, the job runs once first, and the dependent starts only if the run succeeds. See [A job in depends-on](/docs/process-management/projects/#a-job-in-depends-on).
- `pm3 up` no longer says a new job is "not started (active #false)" or "started; ready": a job runs on its schedule.

## 0.7.1

- The installer saves the processes of a server that already runs 0.7 before it updates it; with 0.7.0 that step stopped the update.
- `pm3 update` from a pm3 job runs to the end: the installer writes to the journal instead of a pipe that broke when the job ended with the restart.

## 0.7.0

Projects, jobs and clusters in a short file. See [Projects](/docs/process-management/projects/).

- **Projects**: `pm3 up` starts every process, job and cluster of `infra.pm3.kdl` in `depends-on` order, `pm3 down` stops them. `@shop` and `shop/api` address a project and its entities in every command; `pm3 ls` shows them as a tree.
- **A short file**: only `run` is needed, everything else has a default. A typo, a repeated or mistyped setting is an error with its line and a hint, and `pm3 up` shows each change as before → after. Files of 0.3 to 0.6.1 are read and rewritten in the new form.
- **Clusters**: `instances 4` and `port 3000` give instance k `PORT = 3000 + k`. `pm3 scale web +1`, `pm3 reload` one instance after another, `pm3 stop web:2` for one copy.
- **Jobs**: `schedule` with seconds, `@every 10m` and `timezone`; `retries`, `timeout`, `concurrency` and `catch-up`. Every run is recorded: `pm3 job history`, `pm3 job run`, `pm3 job cancel`, `pm3 logs backup --run last`.
- **A scheduler of its own**: a timer wheel with millisecond resolution, time zones from the system's TZif files, and exact cron.
- **Health checks**: HTTP, TCP, a command or `notify` (sd_notify). An unhealthy app is restarted; `depends-on`, `pm3 up` and `pm3 reload` wait until it is healthy.
- **`pm3 init`** asks at most five questions and writes a minimal file with hints in comments.
- **`pm3 import`** turns PM2 clusters into `cluster` blocks with their port, and namespaces into projects.
- **KDL only**: `daemon.kdl` and `pm3.kdl` replace `config.proc` and `pm3.env`. A server on 0.1 updates through 0.6.1 first; see [Updating](/docs/getting-started/updating/).
- **`pm3 update`** installs the latest release with its own installer; `--check` only looks, `--yes` runs it from a job or cron.

## 0.6.1

A CLI that reads the same in every terminal. See [Listing processes](/docs/process-management/list/).

- **`pm3 list` is a bordered table again**, with the totals in its last row. `pm3 describe`, the `pm3 apply` plan and `pm3 metrics` use the same frame.
- **Characters from the console fonts of Windows and PuTTY** only, so nothing shows as an empty box over SSH: `√` and `×` on result lines, `◊ restarting`, `○ exited`, a red `║` for standard error in `pm3 logs`.
- **The restarts column is `RST`** and the small CPU and memory bars are gone; CPU and memory turn yellow and red when they are high.
- **Plain ASCII** with `TERM=dumb`, a locale without UTF-8 or `PM3_GLYPHS=ascii`; `PM3_GLYPHS=unicode` forces box drawing.

## 0.6.0

Restarts you can control and numbers you can trust. See [Starting processes](/docs/process-management/start/#automatic-restarts) and [Logs](/docs/monitoring/logs/).

- **The whole process tree**: CPU and memory in `pm3 list`, `pm3 metrics` and `pm3 monit` add up the process and everything it started, so `npm start` or a shell wrapper shows what the app really uses. `pm3 describe` shows the first process apart.
- **Memory limit**: `--max-memory 500M` restarts a process whose tree stays above the limit for 3 samples in a row.
- **Restarts on a schedule**: `--cron "0 3 * * *"`, in server time, with lists, ranges, steps, names and `@daily`.
- **Restart policy**: `--max-restarts`, `--restart-delay`, `--stop-exit-codes 0 2`, and `pm3 reset` to clear the counters. Every restart records its reason, shown in `pm3 describe` and written to the log.
- **Log search**: `pm3 logs NAME --since 2h --grep error` searches the current files and the gzip archives. `--log-timestamps` writes the local time at the start of each line; `--log-dir` puts the files where you want them.
- **`pm3 init`** writes `infra.pm3.kdl` by asking a few questions, shows the file and the plan, and applies it. See [Start with pm3 init](/docs/process-management/infra-file/#start-with-pm3-init).
- **`format=4` files** with the new settings, every one required. `format=3` and `format=2` files are still read; see [Updating](/docs/getting-started/updating/#updating-from-05-to-06).
- **`pm3 import`** now carries over `max_memory_restart`, `cron_restart`, `restart_delay` and `stop_exit_codes` from PM2.
- **Fixed**: at shutdown the daemon gave every process 10 seconds, whatever its `kill-timeout-ms`. Now each gets its own, and systemd is asked to wait that long.

## 0.5.0

One file in your repository describes every process of the project, and `pm3 apply` deploys it. How it works is on the page [infra.pm3.kdl and pm3 apply](/docs/process-management/infra-file/).

- **`infra.pm3.kdl`** uses the same strict KDL as the [saved files](/docs/process-management/save-and-revive/#the-saved-files): every setting required, a lost line is an error with its line number. Paths are relative to the file.
- **`pm3 apply`** checks the whole file first, prints a plan (`+` new, `~` changed with the setting that changed, `=` unchanged) and restarts only what changed. `--dry-run` prints the plan and stops; `--restart` also restarts the unchanged ones, for new code.
- **Ownership and `--prune`**: pm3 remembers which processes came from which file; `--prune` removes those you deleted from it and never touches others.
- **Environments**: each process names its env file relative to the infra file; `pm3 apply --env production` picks `.env.production`. Values stay out of git.
- **`pm3 export`** writes the file from what runs now; `pm3 import --to infra.pm3.kdl` does it from PM2.
- **One-click deploy**: `git pull && pm3 apply`, with a [GitHub Actions recipe](/docs/process-management/infra-file/#deploy-from-github-actions), exit codes and `--json` for CI.
- **Fixed**: two restarts of one process at the same time could leave two copies of it running.

## 0.4.0

- **Errors that explain themselves.** Every failure is a block: what happened, the details pm3 checked (the address it tried, the `PATH` it searched, the file and line, the exit code and last stderr lines of a program that crashed at once) and a `hint:` with the command to run next.
- **One result line per process** for `start`, `stop`, `restart`, `delete`, `flush` and `revive`, with the time it took, a summary for three or more targets, and exit status 1 if any target failed. `delete all` asks first.
- **A new `pm3 list`** with status symbols, CPU and memory bars, and a footer with totals.
- **`pm3 start`** passes flags it does not know, and everything after `--`, to the program, and adds `--env-file`, `--no-autorestart`, `--kill-timeout` and `--no-wait`. It watches the first second and reports a program that exits right away.
- **`pm3 logs`** with a coloured `name │` prefix per process, `--timestamp`, `--err`, `--out`, `--nostream` and `--raw`.
- **`--json`, `--no-color` and `--timeout`** on every command.
- **Shell completions** with `pm3 completions`.
- **Strict per-process KDL files**: every setting is required, files are written atomically, `pm3 revive` is all or nothing, and [`pm3 check`](/docs/process-management/save-and-revive/#check-the-files) validates them without the daemon.
- **`pm3 import`** moves apps from PM2 one at a time, with a rollback if an app does not start. See [Migrating from PM2](/docs/getting-started/migrating-from-pm2/).
- **`pm3 monit`** gained a help screen (`?`), a log filter (`/`), sorting (`o`), a stdout/stderr switch (`e`) and confirmations for stop, restart and delete.

## 0.3.0

Per-process [environment variables](/docs/configuration/environment/), `pm3 describe`, KDL process files, fixed-size metrics files, stable ids and gzip log archives.

## What PM3 will not do

No deploys over SSH of its own (`git pull && pm3 apply` from your CI instead), no static file server, no plugin modules, no profiler or request tracing: Caddy, nginx, Sentry and OpenTelemetry do those better.

## Have a request?

Open an issue on [GitHub](https://github.com/StegailoDev/pm3/issues) describing what you need.
