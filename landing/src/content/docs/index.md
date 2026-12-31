---
title: Introduction
description: What PM3 is, what it does today, and where to start.
order: 0
---

# Introduction

PM3 is a process manager for Linux servers, written in Rust. It keeps your long-running programs — web servers, workers, bots, scripts — running in the background, collects their output into log files, and brings them back after the machine restarts.

PM3 has two parts:

- **`pm3-daemon`** runs in the background, one instance per Unix user. It starts and stops your processes, runs your jobs on their schedules, writes their logs and records CPU and memory usage. On Linux the installer runs each user's daemon as a systemd service named `pm3-USER.service`.
- **`pm3`** is the command-line tool you use to talk to your daemon: `pm3 start`, `pm3 list`, `pm3 logs`, `pm3 monit` and so on.

## What you can do today

- Start any executable or script and give it a name — see [Starting processes](/docs/process-management/start/).
- List, stop, restart and delete processes by name or ID, and inspect one with `pm3 describe`, which also says why it last restarted.
- Restart a process when its whole process tree uses too much memory, or on a cron schedule, and decide how crashes are retried — see [Starting processes](/docs/process-management/start/#automatic-restarts).
- Give each process its own, isolated set of environment variables — see [Environment variables](/docs/configuration/environment/).
- Stream logs live, search them and their archives by time and text, and clear them; they are rotated into gzip archives by size — see [Logs](/docs/monitoring/logs/).
- Watch CPU, memory and logs in a terminal dashboard with [`pm3 monit`](/docs/monitoring/monit/), and read a year of CPU and memory history, of each process and of the server, with [`pm3 metrics`](/docs/reference/cli/#metrics).
- Save your process list as one KDL file per process, check the files with `pm3 check`, and have them restored at boot — see [Save and revive](/docs/process-management/save-and-revive/).
- Describe everything a project runs in one short `infra.pm3.kdl`, written for you by `pm3 init`, brought up with `pm3 up` and stopped with `pm3 down`, with a plan of every change first — see [Projects and pm3 up](/docs/process-management/projects/).
- Run several instances of one program, each on its own port, scale them and reload them one at a time — see [Clusters](/docs/process-management/clusters/).
- Run commands on a schedule, with seconds, time zones, retries, timeouts and a history of every run — see [Jobs](/docs/process-management/jobs/).
- Check that an application answers over HTTP, TCP, a command or sd_notify, restart it when it does not, and start what depends on it once it is healthy — see [Health checks](/docs/process-management/health/).
- Move your apps over from PM2 one at a time with `pm3 import` — see [Migrating from PM2](/docs/getting-started/migrating-from-pm2/).
- Read every state as JSON with `--json`, for scripts and monitoring — see the [CLI reference](/docs/reference/cli/#global-options).
- Run separate, isolated daemons for several accounts on one host — see [systemd and multiple users](/docs/configuration/systemd/).

When something fails, `pm3` says what happened, shows the details it checked (the path it searched, the file and line, the exit code and last stderr lines) and prints a `hint:` with the command to run next.

PM3 has no watch mode and no built-in load balancer: the instances of a cluster each listen on their own port, behind a proxy such as nginx. Each process is described by its own file in `~/.pm3/configs`; a project can describe everything it runs in one [`infra.pm3.kdl`](/docs/process-management/projects/). The [roadmap](/docs/reference/roadmap/) lists what shipped in each release.

## Requirements

The official installer supports Linux hosts that run **systemd** and use **glibc**, on **x86-64** and **ARM64**. Alpine (musl) and hosts without systemd are not supported by the installer.

## Where to go next

1. [Install PM3](/docs/getting-started/installation/) on your server.
2. Follow the [Quick start](/docs/getting-started/quick-start/) to run your first app.
3. Keep the [CLI reference](/docs/reference/cli/) close by.
