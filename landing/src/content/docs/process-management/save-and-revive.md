---
title: Save and revive
description: Persist your process list as KDL files and restore it at boot or on demand.
order: 5
---

# Save and revive

## Save

```sh
pm3 save
```

`pm3 save` writes one file per process to `~/.pm3/configs/NAME.kdl`, with its id, command, arguments, working directory, restart settings, log size limit and whether it should be running. The previous set is kept in `~/.pm3/configs.old/`. `pm3 dump` is an alias.

It stores the state you asked for: a process that crashed is still saved as active.

Run it whenever you have started, deleted or stopped processes and want the change to persist.

## The saved files

Each file is a small [KDL](https://kdl.dev) document:

```kdl
process "api" id=3 {
    exec "/usr/bin/node"
    args "server.js" "--motd" "hello world"
    cwd "/srv/api"
    active #true
    restart autorestart=#true max-restarts=15 min-uptime-ms=1000
    kill-timeout-ms 5000
    max-log-size-mb 10
}
```

Each argument is its own string, so spaces inside one argument are preserved. Only `exec` and `cwd` are required; the other settings have the defaults shown above.

| Setting | Meaning |
| --- | --- |
| `exec` | The program, or the interpreter for a script. |
| `args` | Its arguments. |
| `cwd` | The working directory. |
| `active` | Whether the process should be running. `#false` restores it as stopped. |
| `restart` | [Automatic restarts](/docs/process-management/start/#automatic-restarts): on or off, how many quick exits in a row are allowed, and how long a run must last to count as healthy. |
| `kill-timeout-ms` | How long `pm3 stop` waits after `SIGTERM` before `SIGKILL`. |
| `max-log-size-mb` | The [log rotation](/docs/monitoring/logs/#log-rotation) size. |

Environment variables are not part of the file: they live in the process's own [`.env`](/docs/configuration/environment/).

You can edit the files and then run `pm3 revive` to apply them. A mistake in a file — an unknown setting, a wrong type, a missing `exec` — is reported in the daemon log with its line number, and that process is skipped.

A process keeps its id across `pm3 save`, `pm3 revive` and daemon restarts.

## Restore at boot

The systemd service the installer creates sets `PM3_RESTORE=1`, so the daemon restores the saved list whenever the service starts — at boot, and after `systemctl restart pm3-USER`.

Processes that were **stopped** when you saved stay stopped after a restore.

## Revive manually

```sh
pm3 revive
```

`pm3 revive` replaces the daemon's current list with the saved one: it stops the processes that are running now, then starts the saved processes. `pm3 resurrect` is an alias.

Use it to roll back after experimenting, to apply edits to the saved files, or after starting a daemon by hand without `PM3_RESTORE=1`.

> `pm3 revive` discards unsaved changes to the process list. Run `pm3 save` first if you want to keep them.

## Older saved files

Definitions saved by older versions — `NAME.json` from 0.2, `NAME.proc` from 0.1 — are converted when the daemon reads them: each is written as `NAME.kdl`, its environment variables are moved into the process's `.env`, and the old file is removed. A file that cannot be read is skipped with a message in the daemon log.

Process names may contain letters, digits, `.`, `_` and `-`.
