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
┌────┬───────────┬─────────┬───────────┬─────┬──────┬─────────┬────────┬──────┬──────┐
│ ID │ NAME      │ TYPE    │ STATUS    │ RST │  CPU │     MEM │ UPTIME │ PORT │  PID │
├────┴───────────┴─────────┴───────────┴─────┴──────┴─────────┴────────┴──────┴──────┤
│ no project                                                                         │
├────┬───────────┬─────────┬───────────┬─────┬──────┬─────────┬────────┬──────┬──────┤
│ 1  │ ├─ api    │ process │ ● running │   0 │ 1.2% │ 48.3 MB │ 2m 10s │      │ 4121 │
│ 2  │ └─ worker │ process │ ● running │   0 │ 0.3% │ 21.9 MB │ 1m 42s │      │ 4188 │
├────┴───────────┴─────────┴───────────┴─────┴──────┴─────────┴────────┴──────┴──────┤
│ 2 running                                                    CPU 1.5%  MEM 70.2 MB │
└────────────────────────────────────────────────────────────────────────────────────┘
```

The table shows each process's ID, name, type, status, restarts, CPU, memory, uptime, port and PID. CPU and memory include every process your app started. Processes started by hand are listed under `no project`; the processes of a [project](/docs/process-management/projects/) are grouped under its name. `pm3 describe api` shows the details of one process.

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

Instead of `pm3 start` and `pm3 save`, a project can keep everything it runs in one short [`infra.pm3.kdl`](/docs/process-management/projects/) in its repository: processes, [clusters](/docs/process-management/clusters/) and [jobs](/docs/process-management/jobs/) on a schedule. `pm3 init` writes it for you. It finds what can be run in the directory and asks five questions: the project's name, what to run, whether it is a web application and on which port, how many instances, and whether to add a job on a schedule. Then it shows the file and the plan, and starts it.

```sh
cd /srv/api
pm3 init
```

Without its comments, the file it writes is a few lines long:

```kdl
project "api"

process "api" {
    run "node server.js"
    port 3000
    health "tcp:{port}"
    env-file ".env"
}
```

After that, a deploy is `git pull && pm3 up`, and `pm3 down` stops the project. `pm3 up --dry-run` shows what would change first.

## What next

- [Starting processes](/docs/process-management/start/) covers interpreters, arguments, working directories, restart rules, memory limits, restart schedules and log settings.
- [Projects and pm3 up](/docs/process-management/projects/) covers the project file, the plan, `depends-on` and `pm3 down`.
- [Environment variables](/docs/configuration/environment/) explains how each app gets its own `.env` file.
- [Migrating from PM2](/docs/getting-started/migrating-from-pm2/) moves your PM2 apps over with `pm3 import`.
- [Shell completions](/docs/reference/cli/#shell-completions) for bash, zsh and fish.
