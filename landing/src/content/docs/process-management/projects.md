---
title: Projects and pm3 up
description: Describe the processes, jobs and clusters of a project in one short infra.pm3.kdl, bring it up with pm3 up and stop it with pm3 down.
order: 6
---

# Projects and pm3 up

A project is one file in your repository, `infra.pm3.kdl`, that lists everything the project runs: long-running processes, jobs on a schedule and clusters of instances. `pm3 up` reads the file, shows what would change and makes pm3 match it. New entities start, changed ones restart, the rest keep running. `pm3 down` stops the project.

```sh
pm3 init              # write the file by answering a few questions
pm3 up --dry-run      # show the plan, change nothing
pm3 up                # carry it out
pm3 down              # stop the project
```

`pm3 apply` is another name for `pm3 up`.

## The file

```kdl
// infra.pm3.kdl
project "shop"

process "api" {
    run "node server.js"
    env-file ".env"
}

job "backup" {
    run "./backup.sh"
    schedule "0 3 * * *"
}

cluster "web" {
    run "node web.js"
    instances 4
    port 3000
    health "http://127.0.0.1:{port}/health"
}
```

A file holds four kinds of block:

| Block | What it is |
| --- | --- |
| `process` | A program that keeps running and is restarted when it exits. |
| `cluster` | Several copies of one program, each on its own port. See [Clusters](/docs/process-management/clusters/). |
| `job` | A command that runs to its end on a schedule, with a history of its runs. See [Jobs](/docs/process-management/jobs/). |
| `database` | Postgres, MySQL, MariaDB, Valkey, MongoDB or SQLite that pm3 installs, runs and backs up; `uses "db"` gives an app its address. See [Running databases](/docs/databases/databases/). |

Only `run` is required, `schedule` in a job and `engine` in a database. Every other setting has a default, so you write only what differs. The [infra.pm3.kdl reference](/docs/process-management/infra-file/) lists every setting with its default.

- `project "shop"` names the project. Without it, the project is named after the directory of the file. One file is one project.
- `run "node server.js"` with one string is split into words the way a shell would split it: quotes and backslashes work. No shell is started, so `|`, `>`, `&&` and `;` are errors, and `$VAR` is passed as it is. For a pipe, write `run "sh" "-c" "..."`. With several strings, `run "node" "my app.js"`, each string is one argument.
- A program with a slash, such as `./bin/worker`, is a path relative to the file. One without a slash, such as `node`, is looked up in the `PATH` of the shell that runs `pm3 up`, and its full path is stored.
- The working directory is the directory of the file, unless you set `cwd`.

Names of projects and entities use letters, digits, `.`, `_` and `-`.

## Defaults and pm3 check

```sh
pm3 check infra.pm3.kdl      # check the file without the daemon
pm3 check --effective        # print ./infra.pm3.kdl with every setting pm3 will use
```

`pm3 check` reads the file the way `pm3 up` will: every setting, every program, directory and env file. `--effective` prints the file with the paths resolved and every default written out, so you can see what a short file means:

```kdl
// Start or update this project with: pm3 up
// Settings left out take their defaults; pm3 check --effective shows them all.
project "shop"

process "api" {
    run "/usr/bin/node server.js"
    cwd "/srv/shop"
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
    env-file "/srv/shop/.env"
    depends-on #null
}
```

Only the first entity is shown here. Variables are not printed, only the env file they come from. With `--json` you get the same as data.

## Mistakes are errors

The file is short, but it is read strictly. Each of these is an error with its line and, where it helps, a hint:

- an unknown setting, with a suggestion for a typo: `unknown setting 'kill-timout' (did you mean 'kill-timeout'?)`;
- a setting given twice, or in two spellings (`kill-timeout` and `kill-timeout-ms`);
- a value of the wrong type, or a duration without a unit: `kill-timeout needs a unit: write it like "5s" or "500ms"`;
- a setting of another kind: `'instances' is for a cluster`, `'schedule' makes it a job`, `a job runs on 'schedule'; 'cron' restarts a process`;
- a `depends-on` that names an entity not in the file, or dependencies that go round in a circle;
- two clusters whose port ranges overlap;
- a program, directory or env file that does not exist.

`pm3 up` lists every problem at once and changes nothing:

```text
× pm3: infra.pm3.kdl is not valid (2 problems); nothing was changed
  line 3   unknown setting 'kill-timout' (did you mean 'kill-timeout'?); a process takes: run, cwd, active, env-file, kill-timeout, ...
  line 12  worker: the program does not exist: /srv/shop/bin/worker
```

A line you delete is not an error: the setting takes its default. The plan of `pm3 up` shows that as a change before anything happens, so a lost line cannot change a process unseen.

## The plan

```text
$ pm3 up
project shop /srv/shop/infra.pm3.kdl
┌───┬─────────────────┬─────────────────────────────────────────────────────┐
│   │ NAME            │ CHANGE                                              │
├───┼─────────────────┼─────────────────────────────────────────────────────┤
│ ~ │ api (1)         │ changed, restarts · env .env                        │
│   │                 │   kill-timeout  "30s" → "5s"                        │
│   │                 │   variables     +LOG_LEVEL                          │
│ ~ │ web (2) cluster │ changed, restarts one instance at a time            │
│   │                 │   max-memory  #null → "512M"                        │
│ + │ backup job      │ new                                                 │
│ ? │ old (4)         │ not in the file any more: kept (--prune deletes it) │
├───┴─────────────────┴─────────────────────────────────────────────────────┤
│ plan: 1 new, 2 changed, 0 unchanged                                       │
└───────────────────────────────────────────────────────────────────────────┘
```

Each changed setting is shown as `before → after`. Here someone deleted the `kill-timeout "30s"` line, so it goes back to its default of `5s`. Variables are shown by name, never with their values: `+NEW`, `~CHANGED`, `-REMOVED`.

| Sign | Meaning |
| --- | --- |
| `+` | New: it is created and started. |
| `~` | Changed: it restarts. A cluster restarts one instance at a time. |
| `=` | Unchanged: it keeps running, untouched. |
| `-` | No longer in the file: it is deleted, with `--prune`. |
| `?` | No longer in the file, but kept, because `--prune` was not given. |

`pm3 up --dry-run` prints the plan and stops. `pm3 up` prints it, then carries it out:

1. The whole file is checked first. If anything is wrong, nothing changes.
2. The new definitions are written to `~/.pm3/configs` and the project to `~/.pm3/projects/shop.kdl`, each to a temporary file that is flushed to disk and renamed into place. If one cannot be written, nothing changes. There is no need to run `pm3 save`.
3. Entities are started and restarted in the order of `depends-on`.
4. `pm3 up` watches what it started for about a second. A process that exits at once is reported with its exit code and last stderr lines, and `pm3 up` exits with status 1.

An entity that should be running but is not, because it gave up after crashes or failed to start, is started again even if its definition did not change.

`pm3 up` compares definitions, not your code. After a `git pull` that changed only `server.js`, every entity is `=` and keeps running the old code. `--restart` restarts the unchanged ones too:

```sh
git pull && pm3 up --restart
```

### Options

| Option | Meaning |
| --- | --- |
| `FILE` | The project file. Default: `infra.pm3.kdl` in the current directory. |
| `--dry-run` | Show the plan and change nothing. |
| `--env NAME` | Use the env files of this environment: `.env.NAME` for `.env`. See [Environments](/docs/process-management/infra-file/#environments). |
| `--prune` | Delete entities of this project that are no longer in the file. |
| `--restart` | Also restart entities whose definition did not change. |
| `--adopt` | Take over processes of the same names started by hand or by another file. |
| `--no-wait` | Do not watch the first second for a crash. |
| `--json` | Print the plan and the results as JSON. |

With `--json`, `plan` has one entry per entity: `name`, `id`, `kind`, `change` (`create`, `update`, `unchanged`, `remove` or `orphan`), `restart`, `settings` (`setting`, `from`, `to`), `env` (`added`, `changed`, `removed`: names only), `env_file` and `env_keys`. `results` has the outcomes, as in the other [batch commands](/docs/reference/cli/#batch-results):

```sh
pm3 up --dry-run --json | jq -r '.plan[] | select(.change != "unchanged") | .name'
```

`pm3` waits up to 15 minutes for `pm3 up` to finish, since it waits for each layer of `depends-on` to be ready. `--timeout` changes that.

## Order: depends-on

```kdl
process "db" {
    run "./bin/db"
    health "tcp:5432"
}

process "api" {
    run "node server.js"
    depends-on "db"
}
```

`depends-on` names entities of the same file that must be ready before this one starts. `pm3 up` starts the entities in layers: first those that depend on nothing, then those whose dependencies are ready, and so on. An entity is ready when its [health check](/docs/process-management/health/) says `healthy`; without a health check, when it has been running for its `min-uptime` (1 second by default).

If a dependency fails to start or does not get ready, the entities that depend on it are not started, and the result line says why. When the daemon starts at boot, it starts the entities of each project in the same order.

### A job in depends-on

A process or cluster can also depend on a [job](/docs/process-management/jobs/): then a run of that job must succeed before it starts.

```kdl
job "fetch-rates" {
    run "./fetch-rates.sh"
    schedule "0 6 * * *"
    retries 2
}

process "api" {
    run "node server.js"
    depends-on "fetch-rates"
}
```

- **When the job runs.** Whenever `pm3 up` starts or restarts `api`, and when the daemon starts it at boot, `fetch-rates` runs once first. If a run of it is already going on, pm3 waits for that one. `pm3 up` that starts nothing does not run the job, and neither do `pm3 start` and `pm3 restart`.
- **Success.** `api` starts once the run, or its last retry, has succeeded. The result line of the job says so: `ran first: run #12 succeeded`.
- **Failure.** If the run fails after its `retries`, `api` is not started or restarted. A running `api` keeps running as it was, and its result line names the run: `job fetch-rates, which it depends on, failed: run #14 failed (exit 1)`, with `pm3 logs fetch-rates --run last` to see why.
- **Off.** A job with `active #false` does not run and holds nothing back.
- **History.** The run is in `pm3 job history` with the trigger `depends-on`, which the job also gets in `PM3_JOB_TRIGGER`.

The job keeps its own `schedule` as well. A job that runs only before its dependents, without a schedule, such as database migrations, is planned for a later release.

`pm3 down` stops them the other way round: dependents first.

## pm3 down

```sh
pm3 down                # the project of ./infra.pm3.kdl
pm3 down shop           # a project by name; @shop works too
pm3 down -f /srv/shop/infra.pm3.kdl
pm3 down shop --delete  # stop it and forget it
```

`pm3 down` stops every entity of the project, dependents first, and saves them as stopped: the project stays down after a reboot or a restart of the daemon, until the next `pm3 up`.

`--delete` also removes the entities and the project from pm3: their saved definitions, their `.env` files and `~/.pm3/projects/NAME.kdl`. Log files stay on disk.

## Addressing a project and its entities

Every command that takes a name, such as `stop`, `restart`, `logs`, `describe` or `ls`, also takes these forms:

| Selector | Matches |
| --- | --- |
| `api` or `1` | The entity named `api`, or with ID 1. For a cluster, every instance. |
| `@shop` | Every entity of the project `shop`. |
| `shop/api` | The entity `api` of the project `shop`. |
| `web:2` or `2:2` | Instance 2 of the cluster `web` (ID 2). See [Clusters](/docs/process-management/clusters/#addressing-instances). |
| `all` | Everything. |

```sh
pm3 restart @shop
pm3 logs @shop
pm3 ls shop/api
```

## pm3 ls

`pm3 ls` shows each project as a header line, with its entities below it as a tree, and the instances of each cluster below the cluster. A project of one entity has no header: it is a plain row after the projects, with the entities started by hand, named `project/name` when the two names differ (`solo/bot`), or just `bus_times` when they are the same:

```text
┌─────┬─────────────┬─────────┬───────────────┬─────┬───────┬──────────┬──────────────┬───────────┬───────┐
│ ID  │ NAME        │ TYPE    │ STATUS        │ RST │   CPU │      MEM │ UPTIME       │ PORT      │   PID │
├─────┴─────────────┴─────────┴───────────────┴─────┴───────┴──────────┴──────────────┴───────────┴───────┤
│ shop  /srv/shop/infra.pm3.kdl                                  5/5 up · 1 job   CPU 18.0%  MEM 398.7 MB │
├─────┬─────────────┬─────────┬───────────────┬─────┬───────┬──────────┬──────────────┬───────────┬───────┤
│ 1   │ ├─ api      │ process │ ● running     │   0 │  3.1% │  88.2 MB │ 2d 4h        │           │ 31204 │
│ 2   │ ├─ web      │ cluster │ ● 4/4 healthy │   2 │ 14.9% │ 310.5 MB │ 2d 4h        │ 3000-3003 │       │
│ 2:0 │ │  ├─ web:0 │         │ ● healthy     │   0 │  3.8% │  77.9 MB │ 2d 4h        │ 3000      │ 31210 │
│ 2:1 │ │  ├─ web:1 │         │ ● healthy     │   2 │  3.6% │  76.1 MB │ 41m 12s      │ 3001      │ 31877 │
│ 2:2 │ │  ├─ web:2 │         │ ● healthy     │   0 │  3.9% │  78.4 MB │ 2d 4h        │ 3002      │ 31214 │
│ 2:3 │ │  └─ web:3 │         │ ● healthy     │   0 │  3.6% │  78.1 MB │ 2d 4h        │ 3003      │ 31216 │
│ 3   │ └─ backup   │ job     │ √ ok 03:00    │     │     - │        - │ next 20h 44m │           │     - │
├─────┼─────────────┼─────────┼───────────────┼─────┼───────┼──────────┼──────────────┼───────────┼───────┤
│ 9   │ bus_times   │ process │ ○ stopped     │   0 │     - │        - │ -            │           │     - │
│ 10  │ scratch     │ process │ × exited (1)  │   3 │     - │        - │ -            │           │     - │
├─────┴─────────────┴─────────┴───────────────┴─────┴───────┴──────────┴──────────────┴───────────┴───────┤
│ 2 projects · 5 running · 1 failed · 1 stopped · 1 job                           CPU 18.0%  MEM 398.7 MB │
└─────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

`pm3 ls @shop` shows one project, `pm3 ls --projects` only the project lines, and `pm3 ls --flat` the flat table of earlier releases. See [Listing processes](/docs/process-management/list/).

## Whose process it is

Each entity `pm3 up` creates belongs to its project and its file; `pm3 describe` shows both. pm3 keeps what each project had at its last `pm3 up` in `~/.pm3/projects/NAME.kdl`.

- **`--prune`** deletes the entities of this project that are no longer in the file. Processes you started by hand and those of other projects are never touched.
- **A name that is already taken** by a process started by hand or by another project is an error, and nothing changes:

```text
× pm3: a name is already taken; nothing was changed
  api (1)  it was started by hand
  hint: if they are the same processes, let this project take them over: pm3 up --adopt (add --dry-run to see what would change)
  hint: if not, use other names in the project file, or remove the old ones: pm3 delete NAME
```

`--adopt` takes over the processes with the names in the file. Use it once when you move from `pm3 start` to a project file, and once after you move the checkout to another directory. If your deploys create a new directory each time (`releases/42`), pass `--adopt` on every deploy; `--prune` then does not see entities left by the previous directory. One checkout updated with `git pull` avoids both.

When the daemon starts at boot, each project is restored whole or not at all: if the saved definition of one of its entities is missing or invalid, that project is not started, and the daemon log (`journalctl -u pm3-USER`) says which file is wrong. Other projects start as usual.

## Files of older releases

Project files written for pm3 0.5 to 0.6.1, with `format=3` or `format=4` on each block and every setting spelled out, are still read. `pm3 up --dry-run` says so and changes nothing. A real `pm3 up` brings the project up, then rewrites the file in the current form and keeps the old one next to it as `infra.pm3.kdl.old`:

```text
▲ infra.pm3.kdl is written for pm3 0.5 to 0.6.1; once it is up, it is rewritten in the current form (the old one is kept as .old)
...
rewrote infra.pm3.kdl in the current form; the old one is /srv/shop/infra.pm3.kdl.old
```

The new file has the same settings, so the next `pm3 up` shows every entity as unchanged. `pm3 check` marks such a file with `written for pm3 0.5 to 0.6.1; pm3 up rewrites it`. If the file fits neither the current form nor the old one, the error is that of the current form, with a note that it is not an older project file either.

The saved definitions in `~/.pm3/configs` (pm3 0.3 to 0.6.1) are rewritten by the daemon when it loads them. See [Save and revive](/docs/process-management/save-and-revive/#older-saved-files).

## Next

- [infra.pm3.kdl reference](/docs/process-management/infra-file/): every setting and its default, `pm3 init`, environments, `pm3 export` and a deploy from GitHub Actions.
- [Clusters](/docs/process-management/clusters/), [Jobs](/docs/process-management/jobs/) and [Health checks](/docs/process-management/health/).
