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
pm3 start server.js --name api
```

`server.js` is run with `node` because of its extension. You can start any executable the same way:

```sh
pm3 start ./bin/worker --name worker
```

## 2. Check on it

```sh
pm3 list
```

The table shows each process's ID, name, PID, status, restarts, CPU, memory, user and uptime. `pm3 describe api` shows the details of one process.

## 3. Read its logs

```sh
pm3 logs api
```

This prints the last 25 lines of output and then follows new lines as they arrive. Press `Ctrl+C` to stop following.

## 4. Watch everything live

```sh
pm3 monit
```

The [terminal monitor](/docs/monitoring/monit/) shows all your processes with CPU and memory charts and live logs. Press `q` to quit.

## 5. Make it survive a reboot

```sh
pm3 save
```

`pm3 save` records your current process list. When the server boots, your `pm3-USER.service` starts and restores it. Run `pm3 save` again whenever you add, remove or rename processes.

## What next

- [Starting processes](/docs/process-management/start/) covers interpreters, arguments, working directories and log size limits.
- [Environment variables](/docs/configuration/environment/) explains how each app gets its own `.env` file.
