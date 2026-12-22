---
title: The pm3.env file
description: Daemon settings and default environment variables in ~/.pm3/pm3.env.
order: 1
---

# The pm3.env file

Each account's daemon reads `~/.pm3/pm3.env` when it starts. The file holds a few daemon settings, and any other variables in it become default environment variables for that account's processes.

## Location and format

```text
~/.pm3/pm3.env
```

One `NAME=value` per line:

```ini
PM3_IP=127.0.0.1
PM3_API_PORT=8096
DATABASE_URL=postgres://localhost/app
NODE_ENV=production
```

The daemon creates the file the first time it starts, with `PM3_IP` and `PM3_API_PORT` filled in. Settings you add later are kept.

## Applying changes

Edit the file as the account it belongs to, then restart that account's service:

```sh
nano ~/.pm3/pm3.env
sudo systemctl restart pm3-ubuntu
```

Restarting the service restores your [saved processes](/docs/process-management/save-and-revive/), so they pick up the new environment. Run `pm3 save` before restarting if you have unsaved changes.

## Daemon settings

| Variable | Default | Meaning |
| --- | --- | --- |
| `PM3_IP` | `127.0.0.1` | Address of the local metrics endpoint used by `pm3 monit`. |
| `PM3_API_PORT` | 8096, or a free port | Port of the metrics endpoint. A new account's daemon reserves a free port and writes it here. |
| `PM3_PORT` | discovered | Optional. Pins the port the CLI uses to reach the daemon. It always listens on `127.0.0.1`. You normally leave this unset. |

If a port you set explicitly is already in use, the daemon refuses to start and logs the reason to the journal (`journalctl -u pm3-USER`).

> The metrics endpoint has no authentication. Keep `PM3_IP` on a loopback address, and use an SSH tunnel if you need to reach it from another machine.

## Environment for your processes

Every other variable in `pm3.env` is passed to the processes the daemon starts. Variables set on the systemd service take precedence over the same names in `pm3.env`.

systemd does not read login shell files such as `.bashrc`, `.profile` or nvm's setup. If your apps need a particular `PATH`, either use absolute interpreter paths with [`--interpreter`](/docs/process-management/start/#scripts-and-interpreters), or set it here or in a service override:

```sh
sudo systemctl edit pm3-ubuntu
```

```ini
[Service]
Environment=PATH=/home/ubuntu/.local/bin:/usr/local/bin:/usr/bin:/bin
```

## Other files in ~/.pm3

| Path | Contents |
| --- | --- |
| `pm3.env` | This file. |
| `configs/` | The saved process list written by `pm3 save`. |
| `configs.old/` | The previous saved list. |
| `processes/NAME/` | Log files for each process. |
| `config.proc` | How the CLI finds and authenticates to the daemon. Private (mode 0600); do not edit or share it. |

The `.pm3` directory itself is private to its owner (mode 0700).
