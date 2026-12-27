---
title: Introduction
description: What PM3 is, what it does today, and where to start.
order: 0
---

# Introduction

PM3 is a process manager for Linux servers, written in Rust. It keeps your long-running programs — web servers, workers, bots, scripts — running in the background, collects their output into log files, and brings them back after the machine restarts.

PM3 has two parts:

- **`pm3-daemon`** runs in the background, one instance per Unix user. It starts and stops your processes, writes their logs and records CPU and memory usage. On Linux the installer runs each user's daemon as a systemd service named `pm3-USER.service`.
- **`pm3`** is the command-line tool you use to talk to your daemon: `pm3 start`, `pm3 list`, `pm3 logs`, `pm3 monit` and so on.

## What you can do today

- Start any executable or script and give it a name — see [Starting processes](/docs/process-management/start/).
- List, stop, restart and delete processes by name or ID, and inspect one with `pm3 describe`.
- Give each process its own, isolated set of environment variables — see [Environment variables](/docs/configuration/environment/).
- Stream logs live and clear them; they are rotated into gzip archives by size — see [Logs](/docs/monitoring/logs/).
- Watch CPU, memory and logs in a terminal dashboard with [`pm3 monit`](/docs/monitoring/monit/), and read 24 hours of per-second CPU and memory history with [`pm3 metrics`](/docs/reference/cli/#metrics).
- Save your process list and have it restored at boot — see [Save and revive](/docs/process-management/save-and-revive/).
- Run separate, isolated daemons for several accounts on one host — see [systemd and multiple users](/docs/configuration/systemd/).

Some features you may know from other process managers, such as an ecosystem config file and JSON output, are still being built. The [Coming soon](/docs/reference/roadmap/) page lists them.

## Requirements

The official installer supports Linux hosts that run **systemd** and use **glibc**, on **x86-64** and **ARM64**. Alpine (musl) and hosts without systemd are not supported by the installer.

## Where to go next

1. [Install PM3](/docs/getting-started/installation/) on your server.
2. Follow the [Quick start](/docs/getting-started/quick-start/) to run your first app.
3. Keep the [CLI reference](/docs/reference/cli/) close by.
