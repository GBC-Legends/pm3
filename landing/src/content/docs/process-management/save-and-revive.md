---
title: Save and revive
description: Persist your processes, clusters and jobs as KDL files, check them, and restore them at boot or on demand.
order: 5
---

# Save and revive

## Save

```sh
pm3 save
```

`pm3 save` writes one file per process, cluster and job to `~/.pm3/configs/NAME.kdl`, with its ID, command, arguments, working directory and every setting, and whether it should be running. `pm3 dump` is an alias.

It stores the state you asked for: a process that crashed is still saved as active.

Run it whenever you have started, deleted or stopped processes and want the change to persist.

The files are written so that a crash or power loss never leaves a half-written set: each file goes to a temporary file first, is flushed to disk with `fsync` and then renamed into place, and `pm3 save` swaps the whole `configs` directory at once. The previous set is kept in `~/.pm3/configs.old/`. If a swap was interrupted, the daemon finishes or undoes it the next time it reads the directory.

## The saved files

Each process, cluster and job has its own file, and the file name must be its name: `api` lives in `api.kdl`. Each file is a small [KDL](https://kdl.dev) document, written by pm3 with every setting spelled out:

```kdl
// pm3 process definition. Edit it, then run `pm3 revive`.
// Environment variables: ~/.pm3/processes/api/.env
process "api" id=3 {
    run "/usr/bin/node" "/srv/api/server.js" "--motd" "hello world"
    cwd "/srv/api"
    active #true
    port #null
    health #null
    restart "always"
    max-restarts 15
    min-uptime "1s"
    restart-delay "0s"
    cron #null
    kill-timeout "5s"
    stop-exit-codes #null
    max-memory #null
    max-log-size "10M"
    log-timestamps #false
    log-dir #null
    env-file #null
    depends-on #null
    project #null
    infra-file #null
}
```

The settings are those of a [project file](/docs/process-management/infra-file/#every-setting), with the same names, values and defaults. A cluster is written as `cluster "web"` with an `instances` line; a job as `job "backup"` with its `schedule`, `timezone`, `timeout`, `retries`, `retry-delay`, `concurrency`, `catch-up` and `keep-runs` lines instead of the restart settings. `#null` means the setting is off.

What differs from a project file:

- `run` holds the full path of the program and each argument as its own string, so spaces inside one argument are kept. With one string alone, it is split like a shell would.
- `cwd` is an absolute path, and so are `log-dir` and `env-file`.
- `id` on the first line is the process ID. It may be left out, and the daemon then gives the process a free one. A process keeps its ID across `pm3 save`, `pm3 revive` and daemon restarts.
- `project` and `infra-file` say which [project](/docs/process-management/projects/#whose-process-it-is) the entity belongs to, and `env-file` which env file `pm3 up` took its variables from. They are a record only: the process reads its own `.env`.

Environment variables are not part of the file: they live in the process's own [`.env`](/docs/configuration/environment/).

`run` and `cwd` are required; a setting you leave out takes its default. When the daemon loads a file that is not exactly as pm3 would write it — a line left out, comments added, an older spelling such as `kill-timeout-ms 5000` — it reads it and writes it anew, with every line. The daemon log says `rewrote ... in the current format`.

### What counts as an error

Each of these is an error with the line number:

- a missing `run` or `cwd`;
- a setting given twice, or in two spellings (`kill-timeout` and `kill-timeout-ms`);
- an unknown setting, with a suggestion for a typo;
- a setting of another kind, such as `schedule` in a process or `instances` outside a cluster;
- a value of the wrong type or out of its range, or a duration without a unit;
- a name that does not match the file name;
- broken KDL, such as an unclosed `{` or a cut-off string.

A file that is not valid in the current form is also tried as a file of pm3 0.3 to 0.6.1, so the error says both why it is not a current file and why it is not an older one.

To change an entity that belongs to a project file, edit the project file and run `pm3 up`: `pm3 up` overwrites changes made here. The first line of such a file says so: ``// Written by `pm3 up`; edit the project file, not this one: ...``.

## Check the files

```sh
pm3 check                     # every ~/.pm3/configs/*.kdl
pm3 check ~/.pm3/configs/api.kdl
pm3 check infra.pm3.kdl       # a project file
```

`pm3 check` reads the files the same way `pm3 revive` will, but locally, without the daemon. Run it after editing a file:

```text
√ api.kdl  /usr/bin/node · active
√ cron.kdl  /usr/bin/bash · saved as stopped · written by an older pm3; rewritten when the daemon loads it
× worker.kdl
    line 10: unknown setting 'kill-timout' (did you mean 'kill-timeout'?); a process takes: run, cwd, … (nor is it a file of pm3 0.3 to 0.6.1: …)
3 checked, 1 invalid · pm3 revive and pm3 up change nothing while a file is invalid
```

A file you edited by hand (a line dropped, a comment added) is valid and marked `edited by hand; written in full when the daemon loads it (comments go)`: the daemon writes every setting back and does not keep comments.

It exits with status 1 if any file is invalid, so it can guard a deploy script. With `--json` it prints one object per file. A file named `*.pm3.kdl` outside `~/.pm3/configs` is read as a [project file](/docs/process-management/projects/#defaults-and-pm3-check), the way `pm3 up` reads it.

## Restore at boot

The systemd service the installer creates sets `PM3_RESTORE=1`, so the daemon restores the saved list whenever the service starts — at boot, and after `systemctl restart pm3-USER`.

Processes that were **stopped** when you saved stay stopped after a restore.

At boot every valid file is started and every invalid one is skipped with its error in the daemon log (`journalctl -u pm3-USER`), so one broken file does not keep the other services down. Run `pm3 check` to see the errors from the CLI. The entities of a [project](/docs/process-management/projects/) are the exception: a project is started whole, in the order of its `depends-on`, or, if one of its files is missing or invalid, not at all.

## Revive manually

```sh
pm3 revive
```

`pm3 revive` replaces the daemon's current list with the saved one: it stops the processes that are running now, then starts the saved processes, printing one line per process. `pm3 resurrect` is an alias.

Use it to roll back after experimenting, to apply edits to the saved files, or after starting a daemon by hand without `PM3_RESTORE=1`.

**Revive is all or nothing.** All files are read first. If any of them is invalid, nothing is stopped or changed, and the error lists every bad file with its line. Fix them — `pm3 check` shows the same errors — and run `pm3 revive` again.

> `pm3 revive` discards unsaved changes to the process list. Run `pm3 save` first if you want to keep them.

## Older saved files

Files saved by pm3 0.3 to 0.6.1 are still read. They have `format=2`, `format=3` or `format=4` on the `process` line, or nothing in 0.3, and spell the settings the old way: `exec` and `args`, `restart autorestart=#true max-restarts=15 min-uptime-ms=1000 delay-ms=0`, `kill-timeout-ms 5000`, `max-log-size-mb 10`. In them every setting of their version must be there, as those releases required. The daemon reads such a file as it is and writes it anew in the current form, so pm3 0.6 cannot read it afterwards. Keep a copy of `~/.pm3` if you may want to go back; see [Updating](/docs/getting-started/updating/#updating-from-06-to-07).

Definitions of pm3 0.2 (`NAME.json`) and 0.1 (`NAME.proc`) are no longer read. `pm3 check` and `pm3 revive` report them as invalid:

```text
a .proc definition of pm3 0.1 is no longer read; update through pm3 0.6.1 first (it converts it to .kdl), or delete the file and create the process again
```

Process names may contain letters, digits, `.`, `_` and `-`.
