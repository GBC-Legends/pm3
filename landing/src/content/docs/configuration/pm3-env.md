---
title: The pm3.kdl file
description: Daemon settings and default variables for new processes in ~/.pm3/pm3.kdl.
order: 2
---

# The pm3.kdl file

Each account's daemon reads `~/.pm3/pm3.kdl` when it starts, if the file exists. It holds the daemon's settings and the variables every new process starts with.

## Location and format

```text
~/.pm3/pm3.kdl
```

The file is optional; create it when you need it. It is [KDL](https://kdl.dev), like every other file of pm3:

```kdl
port 8046

env {
    NODE_ENV "production"
    DATABASE_URL "postgres://localhost/app"
}
```

The file is read strictly. An unknown setting is an error with a suggestion for a typo (`unknown setting 'prot' (did you mean 'port'?)`), and so is a setting given twice. If the file is not valid, the daemon does not start and says why in its log (`journalctl -u pm3-USER`).

## Applying changes

Edit the file as the account it belongs to, then restart that account's service:

```sh
nano ~/.pm3/pm3.kdl
sudo systemctl restart pm3-ubuntu
```

Restarting the service restores your [saved processes](/docs/process-management/save-and-revive/). Run `pm3 save` before restarting if you have unsaved changes.

## Settings

| Setting | Default | Meaning |
| --- | --- | --- |
| `port` | 8046, or a free port | Pins the port the CLI uses to reach the daemon. The daemon only listens on `127.0.0.1`, and `pm3` finds the port through `~/.pm3/daemon.kdl`, so you normally leave this out. The `PM3_PORT` variable of the daemon's environment wins over it. |
| `env` | none | A block of variables, one per line: `NAME "value"`. See [App defaults](#app-defaults). |
| `metrics` | three tiers | The tiers of the [metrics history](/docs/monitoring/metrics-history/#settings) (`tier "1s" keep="24h"` lines) and the [export](/docs/monitoring/metrics-export/). |

If a port you set is already in use, the daemon refuses to start and logs the reason to the journal.

The daemon opens no other network port. Everything — commands, logs and the metrics shown by `pm3 monit` and `pm3 metrics` — goes over this local, encrypted channel.

> A daemon built from source with the `http-api` feature also reads `api-ip` and `api-port`, for a local HTTP metrics endpoint. Release builds do not include it.

## App defaults

The variables in `env` are not passed to processes directly. Each process gets only the variables in its own `~/.pm3/processes/NAME/.env`. When `pm3 start` creates that file, it copies the variables of `env` into it.

So a change to `env` reaches processes started after the daemon has read it, and not existing ones. To change a variable of an existing process, edit its `.env` and run `pm3 restart NAME`. See [Environment variables](/docs/configuration/environment/).

systemd does not read login shell files such as `.bashrc`, `.profile` or nvm's setup. If your apps need a particular `PATH`, use absolute interpreter paths with [`--interpreter`](/docs/process-management/start/#scripts-and-interpreters), or set `PATH` in the process's `.env`.

## From pm3.env

pm3 0.6 and earlier read `~/.pm3/pm3.env`, a `NAME=value` file. When a daemon of 0.7 starts, finds `pm3.env` and no `pm3.kdl`, it moves the file into `pm3.kdl` once and removes it:

| In pm3.env | In pm3.kdl |
| --- | --- |
| `PM3_PORT=8046` | `port 8046` |
| `PM3_API_PORT`, `PM3_IP` | `api-port`, `api-ip` |
| other `PM3_*` | dropped |
| every other variable | a line of `env` |

The daemon log says `moved ~/.pm3/pm3.env into ~/.pm3/pm3.kdl`. If both files exist, `pm3.env` is left alone and not read.

## Other files in ~/.pm3

| Path | Contents |
| --- | --- |
| `pm3.kdl` | This file. |
| `daemon.kdl` | The daemon's port and the key the CLI uses to reach it, written by the daemon each time it starts. Private (mode 0600); do not edit or share it. In 0.6 this was `config.proc`, which the daemon removes. |
| `configs/NAME.kdl` | The saved definition of each process, cluster and job, written by `pm3 save` and `pm3 up`. See [Save and revive](/docs/process-management/save-and-revive/#the-saved-files). |
| `configs.old/` | The previous saved set. |
| `projects/NAME.kdl` | What each [project](/docs/process-management/projects/) had at its last `pm3 up`. |
| `jobs/NAME/runs.kdl` | The history of each [job](/docs/process-management/jobs/). |
| `processes/NAME/.env` | The process's environment, all of it. Private (mode 0600). |
| `processes/NAME/stdout.log`, `stderr.log` | The process's [logs](/docs/monitoring/logs/), with rotated archives `stdout.1.log.gz` … `stdout.5.log.gz` next to them. |
| `processes/NAME/instances/K/` | The logs and metrics of instance K of a [cluster](/docs/process-management/clusters/), for K from 1. |
| `processes/NAME/metrics.pm3m` | The [metrics history](/docs/monitoring/metrics-history/) of the process: seconds for 24 hours, minutes for 30 days and 15 minutes for 400 days, in a fixed-size file of about 2.3 MB. |
| `server/metrics.pm3m` | The same history for the server's CPU and memory. |

The `.pm3` directory itself is private to its owner (mode 0700).
