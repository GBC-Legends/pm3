---
title: Roadmap
description: What shipped in recent releases and where to ask for new features.
order: 2
---

# Roadmap

The full list of shipped work is on the [roadmap page](/roadmap/). Follow the [GitHub repository](https://github.com/StegailoDev/pm3) for progress.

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

## What PM3 does not have

PM3 has no cluster mode and no watch mode, and no `max_memory_restart` or `cron_restart`. There is no ecosystem file either: each process is described by its own [KDL file](/docs/process-management/save-and-revive/#the-saved-files).

## Have a request?

Open an issue on [GitHub](https://github.com/StegailoDev/pm3/issues) describing what you need.
