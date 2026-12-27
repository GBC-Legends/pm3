---
title: infra.pm3.kdl and pm3 apply
description: Describe every process of a project in one strict file in its repository and deploy it with git pull && pm3 apply.
order: 6
---

# infra.pm3.kdl and pm3 apply

> This page describes 0.5.0, which is not released yet. See the [roadmap](/docs/reference/roadmap/).

`infra.pm3.kdl` is a file in your repository that describes every process of the project. `pm3 apply` reads it, shows what would change and makes the processes match it. New processes start, changed ones restart, the rest keep running.

```sh
pm3 apply --dry-run    # show the plan, change nothing
pm3 apply              # carry it out
```

## The file

```kdl
// infra.pm3.kdl
process "api" format=3 {
    exec "node"
    args "server.js" "--port" "3000"
    cwd "."
    active #true
    restart autorestart=#true max-restarts=15 min-uptime-ms=1000
    kill-timeout-ms 5000
    max-log-size-mb 10
    env-file ".env"
}

process "worker" format=3 {
    exec "./bin/worker"
    args "--queue" "emails"
    cwd "."
    active #true
    restart autorestart=#true max-restarts=15 min-uptime-ms=1000
    kill-timeout-ms 30000
    max-log-size-mb 10
    env-file #null
}
```

It is the format of the [saved files](/docs/process-management/save-and-revive/#the-saved-files), with the same rule: **every setting is required, each exactly once**. A lost line is an error with its line number, never a default.

| Setting | Meaning in an infra file |
| --- | --- |
| `exec` | With a slash, a path: `"./bin/worker"`. Without one, a command found on the `PATH` of the shell that runs `pm3 apply`: `"node"`. |
| `args` | Passed to the program as written. A relative path in them is relative to `cwd`, as in a shell. A bare `args` line means none. |
| `cwd` | The working directory. `"."` is the directory of the file. |
| `active` | Whether the process should be running. `#false` creates it stopped, or stops it. |
| `env-file` | The file with its [variables](#environments), or `#null` for none. |
| `restart`, `kill-timeout-ms`, `max-log-size-mb` | As in the [saved files](/docs/process-management/save-and-revive/#the-saved-files). |

Relative `exec`, `cwd` and `env-file` paths start at the directory of the file, so a checkout works anywhere.

Two things in the saved files are not allowed here. `id=` is the daemon's to give: a process keeps its id through every apply. `infra-file` is this file itself.

`active` is part of the file on purpose: the file says what should run. If someone ran `pm3 stop api` and the file says `active #true`, the next apply shows that difference and starts it.

## The plan

```text
$ pm3 apply --prune
/srv/shop/infra.pm3.kdl
  ~ api (1)     changed, restarts · env .env
      kill-timeout-ms  5000 → 10000
      variables        +LOG_LEVEL
  = worker (2)  unchanged
  - old (3)     not in the file any more: deleted
plan: 0 new, 1 changed, 1 unchanged, 1 deleted

✔ api (1) applied in 38 ms · restarted
✔ old (3) applied in 21 ms · deleted
saved to ~/.pm3/configs; they start at boot with pm3
```

| Sign | Meaning |
| --- | --- |
| `+` | New: it is created and started. |
| `~` | Changed: each setting is shown as `before → after`, and the process restarts. |
| `=` | Unchanged: it keeps running, untouched. |
| `-` | No longer in the file: it is deleted, with `--prune`. |
| `?` | No longer in the file, but kept, because `--prune` was not given. |

A process that should be running but is not — it gave up after crashes, or failed to start last time — is started again even if its definition did not change. A job with `autorestart=#false` that ran to its end is left alone.

**The whole file is checked first.** Every setting, program, directory and env file must be right. If anything is wrong, all the problems are listed with their lines and nothing changes:

```text
✖ pm3: infra.pm3.kdl is not valid (2 problems); nothing was changed
  line 2   process "api" is missing 'active': every setting must be present (a lost line is not filled in with a default)
  line 13  worker: 'exec' does not exist: /srv/shop/bin/worker
```

`pm3 check infra.pm3.kdl` does the same check without the daemon.

After that the new definitions are written to `~/.pm3/configs` (each to a temporary file, flushed to disk and renamed into place), and only then are applications restarted. If one of the files cannot be written, nothing changes. There is no need to run `pm3 save`.

`pm3 apply` watches what it started for about a second. A process that exits at once is reported with its exit code and last stderr lines, and `pm3 apply` exits with status 1.

## New code, same file

`pm3 apply` compares definitions, not your code. After a `git pull` that changed only `server.js`, every process is `=` and keeps running the old code. `--restart` restarts the unchanged ones too:

```sh
git pull && pm3 apply --restart
```

## Environments

`env-file` names a `KEY=value` file ([format](/docs/configuration/environment/#format)) next to your code. Commit `infra.pm3.kdl`, keep the env files out of git.

`--env NAME` picks a variant by adding `.NAME` to each `env-file`:

| In the file | `pm3 apply` | `pm3 apply --env production` |
| --- | --- | --- |
| `env-file ".env"` | `.env` | `.env.production` |
| `env-file "conf/api.env"` | `conf/api.env` | `conf/api.env.production` |
| `env-file #null` | none | none |

The file must exist. pm3 never falls back to another one and never merges two of them, so production cannot start with development settings by mistake. The plan shows which file was taken. Pass the same `--env` every time: without it the next apply would switch back to `.env`, and the plan says so.

A process still gets [only its own variables](/docs/configuration/environment/): `pm3 apply` writes the base (`PATH`, `HOME` and so on) and the variables of its env file to `~/.pm3/processes/NAME/.env`. Do not edit that file for these processes; the next apply replaces it. When a variable changes, the process is `~` and restarts. The plan names the variables (`+NEW ~CHANGED -REMOVED`) and never prints their values.

## Whose process it is

pm3 stores the full path of the infra file with each process it applied. That file is its owner, and `pm3 describe` shows it.

- **`--prune`** deletes the processes of this file that are no longer in it. Processes you started by hand and those of other infra files are never touched.
- **A name that is already taken** by a process started by hand or by another file is an error, and nothing changes:

```text
✖ pm3: a process name is already taken; nothing was changed
  api (1)  it was started by hand
  hint: if they are the same processes, let this file take them over: pm3 apply --adopt (add --dry-run to see what would change)
  hint: if not, use other names in the infra file, or remove the old ones: pm3 delete NAME
```

`--adopt` takes over the processes with the names in the file. Use it once when you move from `pm3 start` to an infra file.

Because the path is the owner, moving the checkout to another directory also needs one `pm3 apply --adopt`. If your deploys create a new directory each time (`releases/42`), pass `--adopt` on every deploy; `--prune` then does not see processes left by the previous directory. One checkout updated with `git pull` avoids both.

## Start from what you have

`pm3 export` writes the file from the processes pm3 runs now:

```sh
pm3 export                          # ./infra.pm3.kdl, every process
pm3 export --only api,worker
pm3 export -                        # print it instead
```

Paths inside the directory of the file become relative. Variables are not written to it: a process that has its own gets `env-file "./.env.NAME"`, and pm3 lists the variables that file needs. `--with-env` writes those files too, readable only by you. Until they exist, `pm3 apply` refuses to run, so no variable gets lost on the way. Existing files are not replaced without `--force`. A process that already came from an infra file keeps the env file it uses now, for example `./.env.production`; if you apply with `--env`, change it back to `./.env`.

Then let the file take over the running processes:

```sh
pm3 apply --adopt --dry-run
pm3 apply --adopt
```

From PM2, `pm3 import --to infra.pm3.kdl` writes the same file from your PM2 apps, without stopping or starting anything. See [Migrating from PM2](/docs/getting-started/migrating-from-pm2/#into-an-infra-file).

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
      - name: Pull and apply
        env:
          SSH_KEY: ${{ secrets.DEPLOY_SSH_KEY }}
          KNOWN_HOSTS: ${{ secrets.DEPLOY_KNOWN_HOSTS }}
        run: |
          install -m 700 -d ~/.ssh
          printf '%s\n' "$SSH_KEY" > ~/.ssh/deploy
          printf '%s\n' "$KNOWN_HOSTS" > ~/.ssh/known_hosts
          chmod 600 ~/.ssh/deploy
          ssh -i ~/.ssh/deploy deploy@example.com \
            'cd /srv/shop && git pull --ff-only && npm ci && pm3 apply --env production --prune --restart'
```

Before the first run:

1. On the server, clone the repository to `/srv/shop` as the account whose daemon should run it, and create `.env.production` there.
2. Make a key pair only for deploys (`ssh-keygen -t ed25519 -f deploy`). Add the public key to that account's `~/.ssh/authorized_keys` and the private key as the repository secret `DEPLOY_SSH_KEY`.
3. Put the output of `ssh-keyscan example.com` in the secret `DEPLOY_KNOWN_HOSTS`, after comparing it with the server's own key.

The plan and the result of each process are in the job log. If the file is invalid or a process does not stay up, `pm3 apply` exits with status 1 and the job fails.

> A command run over SSH may have a shorter `PATH` than your login shell; nvm, for example, is not loaded. If `pm3 apply` says that `node` is not in `PATH`, write its full path in `exec`.

## Options

| Option | Meaning |
| --- | --- |
| `FILE` | The infra file. Default: `infra.pm3.kdl` in the current directory. |
| `--dry-run` | Show the plan and change nothing. |
| `--env NAME` | Use the env files of this environment: `.env.NAME` for `.env`. |
| `--prune` | Delete processes of this file that are no longer in it. |
| `--restart` | Also restart processes whose definition did not change. |
| `--adopt` | Take over processes of the same names started by hand or by another file. |
| `--no-wait` | Do not watch the first second for a crash. |
| `--json` | Print the plan and the results as JSON. |

With `--json`, `plan` has one entry per process: `name`, `id`, `change` (`create`, `update`, `unchanged`, `remove` or `orphan`), `restart`, `settings` (`setting`, `from`, `to`), `env` (`added`, `changed`, `removed`: names only), `env_file` and `env_keys`. `results` has the outcomes, as in the other [batch commands](/docs/reference/cli/#batch-results):

```sh
pm3 apply --dry-run --json | jq -r '.plan[] | select(.change != "unchanged") | .name'
```
