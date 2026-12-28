---
title: Migrating from PM2
description: Move your PM2 apps to PM3 one at a time with pm3 import, with a rollback if an app does not start.
order: 3
---

# Migrating from PM2

`pm3 import` moves your PM2 apps to PM3 one at a time. Each app is stopped in PM2, started under PM3 with the same command, directory and environment, and checked. If it does not stay up, it is removed from PM3 and started in PM2 again.

Run it as the account that runs PM2, from a shell where `pm2` works (nvm and similar tools change `PATH`):

```sh
pm3 import --dry-run    # show the plan, change nothing
pm3 import              # move every app, after one confirmation
```

## What it reads

By default `pm3 import` asks PM2 for its app list with `pm2 jlist`. If the PM2 daemon is not running, read the list PM2 saved with `pm2 save` instead:

```sh
pm3 import --from ~/.pm2/dump.pm2
```

`--pm2 PATH` names the `pm2` command if it is not on your `PATH`.

To move only some apps, name them. An unknown name is an error with a suggestion for a typo:

```sh
pm3 import api worker
```

## The plan

Before it changes anything, `pm3 import` prints a plan for each app: the [KDL file](/docs/process-management/save-and-revive/#the-saved-files) it will write, the names of the environment variables that go into the app's [`.env`](/docs/configuration/environment/), and a warning for each PM2 setting PM3 does not have.

What is carried over:

- the interpreter and its arguments (`node_args`), the script and its arguments;
- the working directory;
- the environment, without the variables PM2 adds for itself (`PM2_*`, `pm_*`, `NODE_APP_INSTANCE` and similar);
- `autorestart`, `max_restarts`, `min_uptime`, `restart_delay` and `kill_timeout`;
- `stop_exit_codes`;
- `max_memory_restart`, in bytes or as `"500M"`, becomes [`max-memory`](/docs/process-management/start/#memory-limit);
- `cron_restart` becomes [`cron`](/docs/process-management/start/#restart-on-a-schedule). PM2 also takes a sixth field for seconds in front; `"0 0 3 * * *"`, with seconds `0`, becomes `"0 3 * * *"`. A schedule with other seconds is left out, with a warning.

What is not, with a warning in the plan:

- **cluster mode** and `instances`: PM3 runs one process;
- **watch mode**: restart the app with `pm3 restart` after a deploy;
- a value pm3 cannot take, such as a memory size it cannot read.

A PM2 name that PM3 does not allow is renamed (PM3 names use letters, digits, `.`, `_` and `-`), with a warning. If PM3 already has a process with the same name, that app is not imported.

## Moving the apps

`pm3 import` asks once before it starts — answer `y`, or pass `--yes` to skip the question (needed when there is no terminal, for example in a script). Then, for each app in turn:

1. `pm2 stop ID`, so the app's port is free;
2. start it under PM3;
3. watch it for about a second;
4. if it exited, delete it from PM3 and `pm2 restart ID` (a rollback), and show why — exit code, last stderr lines and the log file — under the app's result line.

Apps that are not running in PM2 are created in PM3 as stopped, like they were in PM2.

Each app gets one result line, as in other batch commands:

```text
✔ api (1) moved in 1.4 s · stopped in PM2
✔ worker (2) moved in 1.3 s · stopped in PM2, 1 warning
✖ cron (3)  cron exited right after it started
    status       errored
    exit code    1
    last stderr  Error: Cannot find module 'dotenv'
    stderr log   /home/deploy/.pm3/processes/cron/stderr.log
    hint: full output: pm3 logs cron --nostream -n 100
    hint: definition and environment: pm3 describe cron
    hint: rolled back: running in PM2 again (pm2 restart 2)
────────────────────────
2 moved, 1 failed
```

The command exits with status 1 if any app failed.

## When it is done

PM3 saves the new list to `~/.pm3/configs`, so the apps start at boot with your `pm3-USER` service. The PM2 definitions are left in PM2, stopped, so you can go back. `pm3 import` prints the next steps:

```sh
pm2 save          # keep the PM2 apps stopped across PM2 restarts
pm2 delete NAME   # remove an app from PM2 once you are happy
pm2 unstartup     # stop PM2 starting at boot, when nothing is left in it
```

`--delete-from-pm2` deletes each app from PM2 right after it runs under PM3, instead of leaving it stopped.

## Into an infra file

If the project lives in a git repository, you can turn its PM2 apps into an [`infra.pm3.kdl`](/docs/process-management/infra-file/) instead of moving them right away:

```sh
cd /srv/shop
pm3 import api worker --to infra.pm3.kdl --with-env
```

This stops and starts nothing, in PM2 or in PM3, and does not need the PM3 daemon. Values of variables are not written to the infra file. `--with-env` puts them in `.env.api` and `.env.worker` next to it, readable only by you; without it, pm3 lists the variables each file needs. Keep those files out of git.

Look through both: PM2 stores the whole environment of the shell an app was started from, so there may be variables you do not need. When you are ready to switch, stop the apps in PM2 to free their ports, then apply:

```sh
pm2 stop api worker
pm3 apply
```

`--to -` prints the file instead of writing it. If an app cannot be translated, nothing is written.

## Options

| Option | Meaning |
| --- | --- |
| `APPS...` | Only these PM2 apps, by name. Default: all. |
| `--dry-run` | Print the plan and change nothing. |
| `--from FILE` | Read the apps from a PM2 dump file instead of `pm2 jlist`. |
| `--pm2 PATH` | The `pm2` command to run. Default: `pm2`. |
| `--delete-from-pm2` | Delete each app from PM2 once it runs under PM3. |
| `-y`, `--yes` | Do not ask before stopping PM2 apps. |
| `--to FILE` | Write an infra file and change nothing else. |
| `--with-env` | With `--to`: also write the variables of each app to `.env.NAME`. |
| `--force` | With `--to`: replace files that exist. |
| `--json` | Print the plan (with `--dry-run`) or the results as JSON. |

## Differences to keep in mind

- As in PM2, `pm3 start server.js --name api --port 3000` works: pm3 takes the options it knows (`--name`) and passes the others (`--port 3000`) to the program. To pass the program a flag pm3 also has, put it after `--`: `pm3 start app.js --name api -- --name x`.
- Each process gets only the variables in its own `.env` file; nothing is inherited from your shell or the daemon. See [Environment variables](/docs/configuration/environment/).
- Each process has its own [KDL file](/docs/process-management/save-and-revive/#the-saved-files), written by `pm3 save` and checked by `pm3 check`. The counterpart of an ecosystem file is [`infra.pm3.kdl`](/docs/process-management/infra-file/): it is data, not JavaScript, and every setting is required.
- `pm3 reload` is an alias of `pm3 restart`, not a zero-downtime reload.
