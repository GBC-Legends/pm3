---
title: infra.pm3.kdl reference
description: Every setting of a project file with its default, pm3 init, environments, pm3 export and a deploy from GitHub Actions.
order: 7
---

# infra.pm3.kdl reference

This page lists every setting of a project file and its default, and shows the ways to write the file: `pm3 init`, `pm3 export` and `pm3 import --to`. How a project is brought up and down is on [Projects and pm3 up](/docs/process-management/projects/).

## The file

```kdl
// infra.pm3.kdl
project "shop" {
    env-file ".env"
}

process "api" {
    run "node server.js"
    max-memory "512M"
}

cluster "web" {
    run "node web.js"
    instances 4
    port 3000
    health "http://127.0.0.1:{port}/health"
    depends-on "api"
}

job "backup" {
    run "./backup.sh"
    schedule "0 3 * * *"
    timeout "1h"
}
```

The file is [KDL](https://kdl.dev). It has one optional `project` line and any number of `process`, `cluster` and `job` blocks. Each block needs `run`, and a job also `schedule`; everything else has a default from the tables below. `pm3 check --effective` prints the file with every default filled in.

Relative paths in `run`, `cwd`, `env-file` and `log-dir` start at the directory of the file, so a checkout works anywhere. A program without a slash, such as `node`, is looked up in the `PATH` of the shell that runs `pm3 up`.

The daemon numbers entities itself, so `id=` is an error in a project file, and so are `project` and `infra-file` inside a block: pm3 writes those in its own saved files.

## The project line

```kdl
project "shop" {
    env-file ".env"
}
```

`project "NAME"` names the project; without the line, the project is named after the directory of the file. Its one setting, `env-file`, gives every entity the variables of that file. An entity's own `env-file` goes on top of it: a variable in both takes the entity's value.

## Every setting

### Every entity

| Setting | Default | Meaning |
| --- | --- | --- |
| `run` | required | The command. One string is split into words like a shell would, without starting one: `run "node server.js --port 3000"`. Several strings are the exact arguments: `run "node" "my app.js"`. |
| `cwd` | the file's directory | The working directory. |
| `active` | `#true` | Whether it should run. `#false` creates it stopped, or stops it. If someone ran `pm3 stop api` and the file says `#true`, the next `pm3 up` starts it again. |
| `env-file` | none | A `KEY=value` file with its [variables](#environments), on top of the project's. |
| `kill-timeout` | `"5s"` | How long `pm3 stop` waits after `SIGTERM` before `SIGKILL`. At most `"1h"`. |
| `stop-exit-codes` | none | Exit codes that mean "done": the process is not restarted and shows as stopped. `stop-exit-codes 0 2`; codes 0 to 255. |
| `max-memory` | none | Restart when the whole process tree stays above this memory for 3 samples in a row: `"500M"`, `"1.5G"`. At least `"1M"`. See [Memory limit](/docs/process-management/start/#memory-limit). |
| `max-log-size` | `"10M"` | Rotate each log file at this size, in whole megabytes: `"50M"`, `"1G"`. 1M to 65535M. |
| `log-timestamps` | `#false` | Start every line in the log files with the [local time](/docs/monitoring/logs/#timestamps-in-the-files). |
| `log-dir` | none | Keep the log files in this directory instead of `~/.pm3/processes/NAME`. Two entities cannot share one. |
| `depends-on` | none | Entities of the same file that must be ready before this one starts: `depends-on "db" "cache"`. See [Order](/docs/process-management/projects/#order-depends-on). |

### Processes and clusters

| Setting | Default | Meaning |
| --- | --- | --- |
| `restart` | `"always"` | `"never"` leaves the process stopped when it exits on its own; it shows as `exited` with its code. |
| `max-restarts` | `15` | Quick exits in a row before the process is marked `errored` and left alone. 0 to 10 000. |
| `min-uptime` | `"1s"` | A run shorter than this counts as a quick exit. Without a health check, it is also how long `pm3 up`, `depends-on` and `pm3 reload` wait for the process to be ready. At most `"1d"`. |
| `restart-delay` | `"0s"` | Wait at least this long before each automatic restart. At most `"1h"`. |
| `cron` | none | Restart the running process on a schedule: `"0 3 * * *"`. See [A job or cron?](/docs/process-management/jobs/#a-job-or-cron). |
| `health` | none | How pm3 sees that it works: `"http://127.0.0.1:{port}/health"`, `"tcp:{port}"`, `"cmd: ./check.sh"` or `"notify"`, with an optional block of settings. See [Health checks](/docs/process-management/health/). |
| `port` | none | The port the application listens on: it gets `PORT`. In a cluster, instance k gets `port + k`. 1 to 65535. |

### Clusters

| Setting | Default | Meaning |
| --- | --- | --- |
| `instances` | `1` | How many copies run, 1 to 1024. See [Clusters](/docs/process-management/clusters/). |

### Jobs

| Setting | Default | Meaning |
| --- | --- | --- |
| `schedule` | required | Cron with 5 fields, or 6 with seconds first; `@daily` and the like; `@every 15m`. |
| `timezone` | the server's | The zone of the schedule, such as `"Europe/Moscow"`. |
| `timeout` | none | A run that takes longer is stopped and counts as `timeout`. |
| `retries` | `0` | How many times a failed run is tried again, at most 100. |
| `retry-delay` | `"0s"` | The wait before each try. |
| `concurrency` | `"forbid"` | A run due while the last one still goes on: `"forbid"` skips it, `"replace"` stops the old one, `"allow"` runs both. |
| `catch-up` | `#false` | Make up one run missed while the daemon was down. |
| `keep-runs` | `50` | Runs kept in the history, 1 to 10 000. |

See [Jobs](/docs/process-management/jobs/).

### Durations, sizes and none

- **Durations** have a unit: `"500ms"`, `"5s"`, `"2m"`, `"1h"`, `"7d"`, or several, `"1h30m"`. A bare number is an error, since it is not clear what it means.
- **Sizes** are `"512K"`, `"500M"`, `"1.5G"`; K, M and G are powers of 1024, as in PM2.
- **`#null`** turns an optional setting off: `max-memory #null` is the same as leaving the line out.

### Older spellings

The settings of the 0.4 to 0.6 files are still read, so a block copied from an older file works:

| Older | Now |
| --- | --- |
| `exec "node"` and `args "server.js"` | `run "node server.js"` |
| `kill-timeout-ms 5000` | `kill-timeout "5s"` |
| `max-log-size-mb 10` | `max-log-size "10M"` |
| `restart` with `autorestart=#true`, `max-restarts=15`, `min-uptime-ms=1000`, `delay-ms=0` | `restart "always"`, `max-restarts`, `min-uptime`, `restart-delay` |

Give a setting in one spelling only: `kill-timeout` and `kill-timeout-ms` in one block is an error. Files that also have `format=` on their blocks are [files of older releases](/docs/process-management/projects/#files-of-older-releases), read and rewritten by `pm3 up`.

## Environments

`env-file` names a `KEY=value` file ([format](/docs/configuration/environment/#format)) next to your code. Commit `infra.pm3.kdl`, keep the env files out of git.

`pm3 up --env NAME` picks a variant by adding `.NAME` to each `env-file`, the project's and the entities':

| In the file | `pm3 up` | `pm3 up --env production` |
| --- | --- | --- |
| `env-file ".env"` | `.env` | `.env.production` |
| `env-file "conf/api.env"` | `conf/api.env` | `conf/api.env.production` |
| no `env-file` | none | none |

The file must exist. pm3 never falls back to another one and never merges `.env` with `.env.production`, so production cannot start with development settings by mistake. The plan shows which file was taken. Pass the same `--env` every time: without it the next `pm3 up` would switch back to `.env`, and the plan says so.

An entity still gets [only its own variables](/docs/configuration/environment/): `pm3 up` writes the base (`PATH`, `HOME` and so on) and the variables of its env files to `~/.pm3/processes/NAME/.env`. Do not edit that file for these entities; the next `pm3 up` replaces it. When a variable changes, the entity is `~` and restarts. The plan names the variables (`+NEW ~CHANGED -REMOVED`) and never prints their values.

## Start with pm3 init

Run `pm3 init` in the project's directory. Like `docker init`, it looks at what is there, asks at most five questions, each with a default, and writes a short `infra.pm3.kdl`:

```text
$ cd /srv/shop
$ pm3 init
┌  pm3 init
│
√  Project name
│  shop
│
√  What to run?
│  npm run start
│
√  Is it a web application?
│  Yes
│
√  Port
│  3000
│
√  How many instances?
│  One
│
√  Also a job on a schedule?
│  Every night at 03:00
│
│  next runs: Tue 2026-12-29 03:00 · Wed 2026-12-30 03:00 · Thu 2026-12-31 03:00
│
√  What does the job run?
│  ./backup.sh
```

| Question | Choices |
| --- | --- |
| Project name | The name of the directory, or your own. The first entity gets the same name. |
| What to run? | The commands found in the project, or "Own command…" to type one. |
| Is it a web application? | Yes asks for the port and adds `port` and a health check. The port offered is the one the project names: `PORT=` in `.env`, `--port` in the command, or `listen(3000)` and `port = 8000` in the code; otherwise 3000. |
| How many instances? | One; one per core, which makes a `cluster`; or Other… for your own number. |
| Also a job on a schedule? | No; every night at 03:00; or Own schedule… for cron, `@hourly` or `@every 10m`. The next three runs are shown, then it asks what the job runs. |

A bad name, command or schedule is refused on the spot with the reason, for example "use letters, digits, '.', '_' or '-'".

The commands it finds:

- `package.json`: the scripts as `npm run NAME`, `start` first, then `serve`, `prod`, `dev` and the others (not `test`, `lint`, `build`, `format` or `pre`/`post` scripts), and `main` with `node`;
- `server.js`, `index.js`, `app.js` or `main.js`, run with `node`;
- `main.py`, `app.py`, `server.py`, `bot.py`, `run.py` or `manage.py runserver --noreload`, with the interpreter of `.venv` or `venv` if there is one, else `python3`;
- `Cargo.toml`: the built binaries in `target/release`, and `cargo run --release`;
- `go.mod`: the built binary, and `go run .`;
- executable `*.sh` scripts.

The file it writes has only what you chose, with the settings people add next in comments:

```kdl
// pm3 up starts this project, pm3 down stops it; pm3 check shows every setting.
project "shop"

process "shop" {
    run "npm run start"
    port 3000
    health "tcp:{port}"
    // when it answers /health: health "http://127.0.0.1:{port}/health"
    env-file ".env"
    // max-memory "512M"
    // depends-on "db"
}

job "nightly" {
    run "./backup.sh"
    schedule "0 3 * * *"
    env-file ".env"
    // timeout "1h"
    // retries 2
}

// Another one:
// process "worker" {
//     run "python3 worker.py"
// }
```

`env-file ".env"` is written when there is a `.env` next to the file, otherwise it is a comment. A web application gets the TCP check, which works for any server; the HTTP check is in a comment for when the application has a `/health` route.

Then `pm3 init` shows the file and the plan of `pm3 up --dry-run`, and asks what next: start it now with `pm3 up`, only write the file, or cancel. Cancel, or `Ctrl+C` at any question, writes nothing.

| Option | Meaning |
| --- | --- |
| `FILE` | The file to write. Default: `infra.pm3.kdl` in the current directory. |
| `--add` | Add an entity to the file that exists. The questions are the same, the first one is the entity's name. The file, comments included, stays as it is, and the new block goes at its end. |
| `-y`, `--yes` | Ask nothing: take the first command found, its port if the project names one, write the file and run `pm3 up`. Works without a terminal. |

If the file already exists, `pm3 init` stops and points to `pm3 init --add`. Without a terminal, in a script, it stops and points to `pm3 init --yes` and to [`pm3 export`](#start-from-what-you-have).

You can also write the file by hand, or let `pm3 export` write it from the processes that run now.

## Start from what you have

If your processes already run under pm3, `pm3 export` writes the file from them:

```sh
pm3 export                          # ./infra.pm3.kdl, every process
pm3 export --only api,worker
pm3 export -                        # print it instead
pm3 export --full                   # every setting, defaults included
```

The file has only what differs from the defaults; `--full` writes every setting. Paths inside the directory of the file become relative. The `project` line names the project the processes share, or the directory.

Variables are not written to it: a process that has its own gets `env-file "./.env.NAME"`, and pm3 lists the variables that file needs. `--with-env` writes those files too, readable only by you. Until they exist, `pm3 up` refuses to run, so no variable gets lost on the way. Existing files are not replaced without `--force`.

Then let the file take over the running processes:

```sh
pm3 up --adopt --dry-run
pm3 up --adopt
```

From PM2, `pm3 import --to infra.pm3.kdl` writes the same file from your PM2 apps, without stopping or starting anything. See [Migrating from PM2](/docs/getting-started/migrating-from-pm2/#into-a-project-file).

## Deploy from GitHub Actions

The deploy is one command over SSH. pm3 needs no key or server of its own:

```yaml
# .github/workflows/deploy.yml
name: Deploy
on:
  push:
    branches: [main]

concurrency: deploy

jobs:
  deploy:
    runs-on: ubuntu-latest
    steps:
      - name: Pull and bring up
        env:
          SSH_KEY: ${{ secrets.DEPLOY_SSH_KEY }}
          KNOWN_HOSTS: ${{ secrets.DEPLOY_KNOWN_HOSTS }}
        run: |
          install -m 700 -d ~/.ssh
          printf '%s\n' "$SSH_KEY" > ~/.ssh/deploy
          printf '%s\n' "$KNOWN_HOSTS" > ~/.ssh/known_hosts
          chmod 600 ~/.ssh/deploy
          ssh -i ~/.ssh/deploy deploy@example.com \
            'cd /srv/shop && git pull --ff-only && npm ci && pm3 up --env production --prune --restart'
```

Before the first run:

1. On the server, clone the repository to `/srv/shop` as the account whose daemon should run it, and create `.env.production` there.
2. Make a key pair only for deploys (`ssh-keygen -t ed25519 -f deploy`). Add the public key to that account's `~/.ssh/authorized_keys` and the private key as the repository secret `DEPLOY_SSH_KEY`.
3. Put the output of `ssh-keyscan example.com` in the secret `DEPLOY_KNOWN_HOSTS`, after comparing it with the server's own key.

The plan and the result of each entity are in the job log. If the file is invalid or a process does not stay up, `pm3 up` exits with status 1 and the job fails.

> A command run over SSH may have a shorter `PATH` than your login shell; nvm, for example, is not loaded. If `pm3 up` says that `node` is not a command in `PATH`, write its full path in `run`.
