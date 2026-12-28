---
title: Roadmap
description: What is planned next, and what shipped in recent releases.
order: 2
---

# Roadmap

The full list of shipped work is on the [roadmap page](/roadmap/). Follow the [GitHub repository](https://github.com/StegailoDev/pm3) for progress.

## Planned

In release order, without dates.

- **0.6.0, reliability**: CPU and memory of the whole process tree, `max-memory` restarts, `cron` restarts, `--max-restarts`, `--restart-delay` and `--stop-exit-codes`, `pm3 reset`, `pm3 logs --since --grep` across archives, timestamps in log files. Also: the last exits of each process with their cause in `pm3 describe`, `stop-signal`, a service stop timeout longer than every `kill-timeout-ms`, a mark in `pm3 list` for changes not yet saved, readiness for systemd only after restore, a full disk that never stops an app, and `pm3 doctor`. The new settings come with process files `format=4`: every one of them is required, `format=3` files are still read and are rewritten on the next save or apply.
- **0.7.0, zero downtime**: several instances (`-i 4`), readiness checks (TCP, HTTP, ready signal), rolling `pm3 reload`, cluster for Node.js, watch mode, groups (`@api`) and `pm3 scale`.
- **0.8.0, alerts and metrics**: crash notifications (webhook, Telegram, Slack), Prometheus export with a Grafana dashboard, health checks and alert rules, a year of minute averages.
- **Platforms**: `pm3 run` in containers, macOS (launchd), Windows service, OpenRC.
- **Later**: `pm3-web`, a panel for many servers.

## 0.5.1

The daemon no longer writes a byte count to the journal every 15 seconds.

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
