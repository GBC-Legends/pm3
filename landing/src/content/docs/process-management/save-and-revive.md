---
title: Save and revive
description: Persist your process list as strict KDL files, check them, and restore them at boot or on demand.
order: 5
---

# Save and revive

## Save

```sh
pm3 save
```

`pm3 save` writes one file per process to `~/.pm3/configs/NAME.kdl`, with its id, command, arguments, working directory, restart settings, memory limit, schedule, log settings and whether it should be running. `pm3 dump` is an alias.

It stores the state you asked for: a process that crashed is still saved as active.

Run it whenever you have started, deleted or stopped processes and want the change to persist.

The files are written so that a crash or power loss never leaves a half-written set: each file goes to a temporary file first, is flushed to disk with `fsync` and then renamed into place, and `pm3 save` swaps the whole `configs` directory at once. The previous set is kept in `~/.pm3/configs.old/`. If a swap was interrupted, the daemon finishes or undoes it the next time it reads the directory.

## The saved files

Each process has its own file, and the file name must be the process name: the process `api` lives in `api.kdl`. Each file is a small [KDL](https://kdl.dev) document:

```kdl
// pm3 process definition. Edit it, then run `pm3 revive`.
// Environment variables: ~/.pm3/processes/api/.env
process "api" format=4 id=3 {
    exec "/usr/bin/node"
    args "/srv/api/server.js" "--motd" "hello world"
    cwd "/srv/api"
    active #true
    restart autorestart=#true max-restarts=15 min-uptime-ms=1000 delay-ms=0
    stop-exit-codes #null
    kill-timeout-ms 5000
    max-memory #null
    cron #null
    max-log-size-mb 10
    log-timestamps #false
    log-dir #null
    env-file #null
    infra-file #null
}
```

`#null` means the setting is off: no exit codes that count as done, no memory limit, no schedule, the default log directory. Files written by 0.5 say `format=3` and by 0.4 `format=2`, with fewer lines; see [older saved files](#older-saved-files).

Each argument is its own string, so spaces inside one argument are preserved. A process without arguments has a bare `args` line.

**Every setting is required, each exactly once.** There are no defaults to fall back on: a file that lost a line — through a bad edit, a cut-off copy or a full disk — must never quietly turn into a different process. In formats where a missing key falls back to a default, deleting the `active` line or the `restart` line would still load and silently change how the process runs. In PM3 it is an error that names the missing setting.

| Setting | Meaning | Allowed values |
| --- | --- | --- |
| `exec` | The program, or the interpreter for a script. | An absolute path. |
| `args` | Its arguments. | Zero or more strings. |
| `cwd` | The working directory. | An absolute path. |
| `active` | Whether the process should be running. `#false` restores it as stopped. | `#true` or `#false`. |
| `restart` | [Automatic restarts](/docs/process-management/start/#automatic-restarts): on or off, how many quick exits in a row are allowed, how long a run must last to count as healthy, and the least wait before each restart. All four properties are required. | `autorestart=#true` or `#false`; `max-restarts` 0 to 10 000; `min-uptime-ms` 0 to 86 400 000 (one day); `delay-ms` 0 to 3 600 000 (one hour). |
| `stop-exit-codes` | Exit codes that mean "done": the process is not restarted and shows as stopped. | Codes 0 to 255 (`0 2`), or `#null`. |
| `kill-timeout-ms` | How long `pm3 stop`, and the daemon when it shuts down, wait after `SIGTERM` before `SIGKILL`. | 0 to 3 600 000 (one hour). |
| `max-memory` | [Memory limit](/docs/process-management/start/#memory-limit) of the whole process tree. | A size such as `"500M"` or `"1.5G"`, at least `1M`; or `#null`. |
| `cron` | [Restart schedule](/docs/process-management/start/#restart-on-a-schedule), in server time. | Five cron fields such as `"0 3 * * *"`, or `@daily` and the like; or `#null`. |
| `max-log-size-mb` | The [log rotation](/docs/monitoring/logs/#log-rotation) size. | 1 to 65 535. |
| `log-timestamps` | Whether each line in the log files starts with the [local time](/docs/monitoring/logs/#timestamps-in-the-files). | `#true` or `#false`. |
| `log-dir` | The [directory of the log files](/docs/monitoring/logs/#another-log-directory). | An absolute path, or `#null` for `~/.pm3/processes/NAME`. |
| `env-file` | The project's env file [`pm3 apply`](/docs/process-management/infra-file/#environments) took the variables from. A record only: the process reads its own `.env`. | An absolute path, or `#null` for a process started by hand. |
| `infra-file` | The [infra file](/docs/process-management/infra-file/#whose-process-it-is) the process belongs to. | An absolute path, or `#null` for a process started by hand. |

On the `process` line, `format=4` is the version of the file format and `id` is the process id. `id` may be left out, and the daemon then gives the process a free one. A process keeps its id across `pm3 save`, `pm3 revive` and daemon restarts.

Environment variables are not part of the file: they live in the process's own [`.env`](/docs/configuration/environment/).

### What counts as an error

Each of these is an error with the line number:

- a missing setting, or a `restart` line without one of its four properties;
- a setting given twice;
- an unknown setting, with a suggestion for a typo;
- a value of the wrong type or out of the range above;
- a process name that does not match the file name;
- broken KDL, such as an unclosed `{` or a cut-off string.

To change a process that belongs to an infra file, edit the infra file and run `pm3 apply`: apply overwrites changes made here.

## Check the files

```sh
pm3 check                     # every ~/.pm3/configs/*.kdl
pm3 check ~/.pm3/configs/api.kdl
```

`pm3 check` reads the files the same way `pm3 revive` will, but locally, without the daemon. Run it after editing a file:

```text
✔ api.kdl  /usr/bin/node · active
✖ worker.kdl
    line 10: unknown setting 'kill-timout-ms' (did you mean 'kill-timeout-ms'?); settings: exec, args, cwd, active, restart, stop-exit-codes, kill-timeout-ms, max-memory, cron, max-log-size-mb, log-timestamps, log-dir, env-file, infra-file
✖ web.kdl
    line 1: process "web" is missing 'kill-timeout-ms': every setting must be present (a lost line is not filled in with a default)
✖ cron.kdl
    line 13: max-log-size-mb must be 1 to 65535, not 0
4 checked, 3 invalid · pm3 revive and pm3 apply change nothing while a file is invalid
```

It exits with status 1 if any file is invalid, so it can guard a deploy script. With `--json` it prints one object per file. A file in the 0.3 format is valid and marked `pm3 0.3 format, rewritten when the daemon loads it`; `NAME.json` and `NAME.proc` files from [older versions](#older-saved-files) are listed as converted on the next revive.

## Restore at boot

The systemd service the installer creates sets `PM3_RESTORE=1`, so the daemon restores the saved list whenever the service starts — at boot, and after `systemctl restart pm3-USER`.

Processes that were **stopped** when you saved stay stopped after a restore.

At boot every valid file is started and every invalid one is skipped with its error in the daemon log (`journalctl -u pm3-USER`), so one broken file does not keep the other services down. Run `pm3 check` to see the errors from the CLI.

## Revive manually

```sh
pm3 revive
```

`pm3 revive` replaces the daemon's current list with the saved one: it stops the processes that are running now, then starts the saved processes, printing one line per process. `pm3 resurrect` is an alias.

Use it to roll back after experimenting, to apply edits to the saved files, or after starting a daemon by hand without `PM3_RESTORE=1`.

**Revive is all or nothing.** All files are read first. If any of them is invalid, nothing is stopped or changed, and the error lists every bad file with its line. Fix them — `pm3 check` shows the same errors — and run `pm3 revive` again.

> `pm3 revive` discards unsaved changes to the process list. Run `pm3 save` first if you want to keep them.

## Older saved files

Files saved by 0.5 say `format=3`. They have no `delay-ms` on the `restart` line and no `stop-exit-codes`, `max-memory`, `cron`, `log-timestamps` and `log-dir` lines; those settings are off. Files saved by 0.4 say `format=2` and also have no `env-file` and `infra-file`. Every other setting is required, as before.

The daemon reads both as they are, and the next `pm3 save` or `pm3 apply` writes them as `format=4`. pm3 0.5 cannot read `format=4` files, so after that you cannot go back to 0.5 with them. Keep a copy of `~/.pm3/configs` if you may want to.

Files saved by 0.3 have no `format=` on the `process` line. In them `args` and `max-log-size-mb` may be missing — 0.3 left them out when they were empty or at the default — and take the old defaults; every other setting is still required. The daemon rewrites such a file in its own format when it loads it, and `pm3 check` marks it as `pm3 0.3 format`. A file with a higher `format` number was written by a newer pm3 and is refused, with a request to update.

Definitions saved by older versions — `NAME.json` from 0.2, `NAME.proc` from 0.1 — are converted when the daemon reads them: each is written as `NAME.kdl`, its environment variables are moved into the process's `.env`, and the old file is removed. A file that cannot be read is skipped with a message in the daemon log.

Process names may contain letters, digits, `.`, `_` and `-`.
