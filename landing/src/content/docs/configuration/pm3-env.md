---
title: The pm3.env file
description: Daemon settings and default environment variables in ~/.pm3/pm3.env.
order: 1
---

# The pm3.env file

Each account's daemon reads `~/.pm3/pm3.env` when it starts, if the file exists. It can hold one daemon setting, `PM3_PORT`; every other variable in it becomes a default environment variable for that account's processes.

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

Restarting the service restores your [saved processes](/docs/process-management/save-and-revive/), so they pick up the new environment. Run `pm3 save` before restarting if you have unsaved changes.

## Daemon setting

| Variable | Default | Meaning |
| --- | --- | --- |
| `PM3_PORT` | 8046, or a free port | Optional. Pins the port the CLI uses to reach the daemon. The daemon only listens on `127.0.0.1`, and `pm3` finds the port automatically through `~/.pm3/config.proc`, so you normally leave this unset. |

If a port you set explicitly is already in use, the daemon refuses to start and logs the reason to the journal (`journalctl -u pm3-USER`).

The daemon opens no other network port. Everything — commands, logs and the metrics shown by `pm3 monit` and `pm3 metrics` — goes over this local, encrypted channel.

> Older releases also used `PM3_IP` and `PM3_API_PORT` for a local HTTP metrics endpoint. Release builds no longer include it and ignore both settings; they only take effect in a daemon built from source with the `http-api` feature. You can delete them from existing files.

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
| `config.proc` | The daemon's port and the key the CLI uses to reach it. Private (mode 0600); do not edit or share it. |

The `.pm3` directory itself is private to its owner (mode 0700).
