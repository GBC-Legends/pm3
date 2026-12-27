---
title: The pm3.env file
description: Daemon settings and default variables for new processes in ~/.pm3/pm3.env.
order: 2
---

# The pm3.env file

Each account's daemon reads `~/.pm3/pm3.env` when it starts, if the file exists. It can hold one daemon setting, `PM3_PORT`. Every other variable in it is an app default: it is copied into the `.env` file of each process created afterwards.

## Location and format

```text
~/.pm3/pm3.env
```

The file is optional; create it when you need it. Use one `NAME=value` per line:

```ini
DATABASE_URL=postgres://localhost/app
NODE_ENV=production
```

## Applying changes

Edit the file as the account it belongs to, then restart that account's service:

```sh
nano ~/.pm3/pm3.env
sudo systemctl restart pm3-ubuntu
```

Restarting the service restores your [saved processes](/docs/process-management/save-and-revive/). Run `pm3 save` before restarting if you have unsaved changes.

## Daemon setting

| Variable | Default | Meaning |
| --- | --- | --- |
| `PM3_PORT` | 8046, or a free port | Optional. Pins the port the CLI uses to reach the daemon. The daemon only listens on `127.0.0.1`, and `pm3` finds the port automatically through `~/.pm3/config.proc`, so you normally leave this unset. |

If a port you set explicitly is already in use, the daemon refuses to start and logs the reason to the journal (`journalctl -u pm3-USER`).

The daemon opens no other network port. Everything — commands, logs and the metrics shown by `pm3 monit` and `pm3 metrics` — goes over this local, encrypted channel.

> Older releases also used `PM3_IP` and `PM3_API_PORT` for a local HTTP metrics endpoint. Release builds no longer include it and ignore both settings; they only take effect in a daemon built from source with the `http-api` feature. You can delete them from existing files.

## App defaults

Variables other than `PM3_*` are not passed to processes directly. Each process gets only the variables in its own `~/.pm3/processes/NAME/.env`. When `pm3 start` creates that file, it copies the variables of `pm3.env` into it.

So a change to `pm3.env` reaches processes started after the daemon has read it, and not existing ones. To change a variable of an existing process, edit its `.env` and run `pm3 restart NAME`. See [Environment variables](/docs/configuration/environment/).

systemd does not read login shell files such as `.bashrc`, `.profile` or nvm's setup. If your apps need a particular `PATH`, use absolute interpreter paths with [`--interpreter`](/docs/process-management/start/#scripts-and-interpreters), or set `PATH` in the process's `.env`.

## Other files in ~/.pm3

| Path | Contents |
| --- | --- |
| `pm3.env` | This file. |
| `configs/NAME.kdl` | The saved definition of each process, written by `pm3 save`. See [Save and revive](/docs/process-management/save-and-revive/#the-saved-files). |
| `configs.old/` | The previous saved set. |
| `processes/NAME/.env` | The process's environment, all of it. Private (mode 0600). |
| `processes/NAME/stdout.log`, `stderr.log` | The process's [logs](/docs/monitoring/logs/), with rotated archives `stdout.1.log.gz` … `stdout.5.log.gz` next to them. |
| `processes/NAME/metrics.pm3m` | 24 hours of per-second CPU and memory samples, in a fixed-size file of 864 KiB. |
| `config.proc` | The daemon's port and the key the CLI uses to reach it. Private (mode 0600); do not edit or share it. |

The `.pm3` directory itself is private to its owner (mode 0700).
