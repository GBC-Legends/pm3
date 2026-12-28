---
title: systemd and multiple users
description: How PM3 runs one daemon per Unix account as a systemd service, and how to manage several.
order: 3
---

# systemd and multiple users

PM3 runs **one daemon per Unix user**. On Linux each daemon is a regular **system** service named after its account:

| Account | Service | Processes run as | State and settings |
| --- | --- | --- | --- |
| root | `pm3-root.service` | root | `/root/.pm3/` |
| ubuntu | `pm3-ubuntu.service` | ubuntu | `/home/ubuntu/.pm3/` |

The unit files live in `/etc/systemd/system/pm3-USER.service`. Because they are system services, they start at boot without the user logging in, and no linger configuration is needed. The home directory comes from the system account database, not from the installer's environment.

## Managing the service

```sh
sudo systemctl status pm3-ubuntu
sudo systemctl restart pm3-ubuntu
sudo systemctl stop pm3-ubuntu
sudo journalctl -u pm3-ubuntu -f
systemctl list-units --all 'pm3-*.service'
```

Stopping or restarting the service stops every process that account's daemon manages. Starting it again restores the [saved list](/docs/process-management/save-and-revive/).

When the service stops — `systemctl stop`, `systemctl restart` or a reboot — the daemon stops every app at once. Each one gets `SIGTERM` to its process group, then its own [kill timeout](/docs/process-management/stop-and-restart/#how-a-process-is-stopped) (`kill-timeout-ms`, 5 seconds by default) before what is left is killed. Then the daemon finishes writing logs and exits. A failure during shutdown is reported as a non-zero exit of the daemon.

The unit uses `KillMode=mixed` so the daemon can do this before systemd steps in, and `NotifyAccess=main` so the daemon can ask for more time: when it stops, it tells systemd to wait for the longest kill timeout plus 15 seconds (`EXTEND_TIMEOUT_USEC`). As a fallback, the installer sets `TimeoutStopSec` to the longest `kill-timeout-ms` among the saved processes plus 15 seconds, and at least 30 seconds. If you raise a kill timeout a lot, run the installer again to update it.

> Before 0.6 the daemon gave every process 10 seconds at shutdown, whatever its `kill-timeout-ms`. Re-running the installer, the normal way to [update](/docs/getting-started/updating/), writes the new unit.

## Adding another account

Run the installer once per account:

```sh
sudo sh /opt/pm3/current/install.sh --yes --user ubuntu
sudo sh /opt/pm3/current/install.sh --yes --user deploy
```

The account must already exist and have a home directory. Usual Linux account names are supported; names that begin with a digit, a dot or a hyphen are rejected.

## Using pm3 as another account

`pm3` always talks to the daemon of the account that runs it, found through that account's `~/.pm3`. To manage another account, switch both the user and the home directory:

```sh
pm3 list                       # your own daemon
sudo -H pm3 list               # root's daemon
sudo -H -u ubuntu pm3 list     # ubuntu's daemon
```

Do not keep another user's `HOME` when switching accounts (for example `sudo -E`): `pm3` would look in the wrong `.pm3` directory. Each daemon also refuses to start twice against the same directory.

## Customising the service

Use a drop-in override rather than editing the unit file, so updates do not overwrite your changes:

```sh
sudo systemctl edit pm3-ubuntu
```

This is the place for resource limits. `Environment=` lines here change the daemon's environment, not your processes': each process gets only the variables in its own `.env` file. The daemon's `PATH`, `HOME`, locale and a few other variables are copied into the `.env` of processes created afterwards. See [Environment variables](/docs/configuration/environment/) and [The pm3.env file](/docs/configuration/pm3-env/).

## Running without systemd

The installer only supports systemd hosts. You can run `pm3-daemon` by hand, but then nothing restarts it at boot, and saved processes are only restored when you run `pm3 revive` or set `PM3_RESTORE=1` in the daemon's environment.
