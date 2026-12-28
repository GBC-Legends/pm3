---
title: Quick start
description: Start an app, look at its logs, and make it survive a reboot.
order: 2
---

# Quick start

This walk-through assumes PM3 is [installed](/docs/getting-started/installation/) for your account.

## 1. Start an app

Go to your app's directory and start it. PM3 runs it in the background, in the directory you started it from.

```sh
cd /srv/api
pm3 start --name api server.js
```

```text
√ api (1) started in 9 ms
```

`server.js` is run with `node` because of its extension. pm3's own options, such as `--name`, may come before or after the program; flags pm3 does not know, such as `--queue` below, go to the program. You can start any executable the same way:

```sh
pm3 start --name worker ./bin/worker --queue emails
```

`pm3 start` watches a new process for about a second. If it exits right away, you see its exit code and last lines of standard error instead of a success line. If the program cannot be found, the error lists where pm3 looked and what to try.

## 2. Check on it

```sh
pm3 list
```

```text
┌────┬────────┬───────────┬─────┬──────┬─────────┬────────┬──────┬────────┐
│ ID │ NAME   │ STATUS    │ RST │  CPU │     MEM │ UPTIME │  PID │ USER   │
├────┼────────┼───────────┼─────┼──────┼─────────┼────────┼──────┼────────┤
│  1 │ api    │ ● running │   0 │ 1.2% │ 48.3 MB │ 2m 10s │ 4121 │ deploy │
│  2 │ worker │ ● running │   0 │ 0.3% │ 21.9 MB │ 1m 42s │ 4188 │ deploy │
├────┴────────┴───────────┴─────┴──────┴─────────┴────────┴──────┴────────┤
│ 2 running   CPU 1.5%   MEM 70.2 MB                                      │
└─────────────────────────────────────────────────────────────────────────┘
```

The table shows each process's ID, name, status, restarts, CPU, memory, uptime, PID and user. CPU and memory include every process your app started. `pm3 describe api` shows the details of one process.

## 3. Read its logs

```sh
pm3 logs api
```

This prints the last 25 lines of output and then follows new lines as they arrive. Press `Ctrl+C` to stop following. `pm3 logs api --nostream` prints the lines and exits; `--err` shows only standard error.

## 4. Watch everything live

```sh
pm3 monit
```

The [terminal monitor](/docs/monitoring/monit/) shows all your processes with CPU and memory charts and live logs. Press `q` to quit.

## 5. Make it survive a reboot

```sh
pm3 save
```

`pm3 save` records your current process list, one file per process in `~/.pm3/configs`. When the server boots, your `pm3-USER.service` starts and restores it. Run `pm3 save` again whenever you add, remove or rename processes.

## 6. Or describe the whole project in one file

Instead of `pm3 start` and `pm3 save`, a project can keep its processes in an [`infra.pm3.kdl`](/docs/process-management/infra-file/) in its repository. `pm3 init` writes it for you: it finds what can be run in the directory, asks about restarts, a memory limit and a restart schedule, shows the file and the plan, and applies it.

```sh
cd /srv/api
pm3 init
```

After that, a deploy is `git pull && pm3 apply`.

## What next

- [Starting processes](/docs/process-management/start/) covers interpreters, arguments, working directories, restart rules, memory limits, restart schedules and log settings.
- [Environment variables](/docs/configuration/environment/) explains how each app gets its own `.env` file.
- [Migrating from PM2](/docs/getting-started/migrating-from-pm2/) moves your PM2 apps over with `pm3 import`.
- [Shell completions](/docs/reference/cli/#shell-completions) for bash, zsh and fish.
