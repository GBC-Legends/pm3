---
title: CLI reference
description: Every pm3 command, its aliases and options, global flags, errors and JSON output.
order: 1
---

# CLI reference

`pm3` sends commands to the daemon of the account that runs it. Run `pm3 --help` or `pm3 COMMAND --help` for the same information in your terminal.

In the commands below, `TARGET` is a name or an ID, `@project` for every entity of a [project](/docs/process-management/projects/#addressing-a-project-and-its-entities), `project/name`, `name:k` or `ID:k` for one instance of a [cluster](/docs/process-management/clusters/#addressing-instances), or `all`.

## Processes

| Command | Aliases | Description |
| --- | --- | --- |
| `pm3 start [OPTIONS] PROGRAM [ARGS...]` | | Start a program. See [Starting processes](/docs/process-management/start/). |
| `pm3 stop TARGET...` | | Stop processes. A job's schedule is turned off. |
| `pm3 restart TARGET...` | | Restart processes, or start stopped and errored ones. |
| `pm3 reload TARGET...` | | Restart one process or instance at a time, each after the one before is ready. See [Reload one at a time](/docs/process-management/clusters/#reload-one-at-a-time). |
| `pm3 scale CLUSTER N` | | Run a cluster with `N` instances, or `+N` more, or `-N` fewer. See [Scale](/docs/process-management/clusters/#scale). |
| `pm3 delete TARGET... [--yes]` | `remove`, `rm` | Stop processes and remove them from the list. `delete all` asks first; `-y`, `--yes` skips the question. One instance of a cluster cannot be deleted; use `pm3 scale`. |
| `pm3 list [TARGET...]` | `ls`, `status` | Show every project, process, job and cluster as a tree. Options: `--flat`, `--compact`, `--projects`. See [Listing processes](/docs/process-management/list/). |
| `pm3 describe TARGET` | `show` | Show the details of one process. See [below](#pm3-describe). |
| `pm3 reset TARGET...` | | Set the restart counters back to zero. Starts and stops nothing. See [Reset](/docs/process-management/stop-and-restart/#reset). |

### pm3 start options

pm3's own options, the ones below and the [global options](#global-options), are recognised anywhere before `--`, before or after the program; `--name=api` works too. `-p`/`--port` is the exception: it is pm3's only before the program, and after it it goes to the program, as in earlier releases. Flags pm3 does not know go to the program, and everything after `--` goes to it unchanged: `pm3 start server.js --name api --verbose` gives `--verbose` to `server.js`, and `pm3 start app.js --name api -- --name x` gives it `--name x`.

| Option | Description |
| --- | --- |
| `-n`, `--name NAME` | Process name. Defaults to the file name without its extension. |
| `--interpreter PROGRAM` | Run the script with this interpreter instead of the one picked from the extension. |
| `--cwd DIR` | Working directory for the process. Defaults to the current directory. |
| `-e`, `--env KEY=VALUE` | Set a variable in the process's `.env` file, its whole environment. Repeatable. See [Environment variables](/docs/configuration/environment/). |
| `--env-file FILE` | Add the variables of a `KEY=value` file to the process's `.env`. `--env` values win over the file. |
| `-m`, `--max-size MB` | Rotate each log file when it would grow past this many megabytes (whole number, 1 to 65 535; default 10). |
| `--log-timestamps` | Start every line in the log files with the local time. |
| `--log-dir DIR` | Keep `stdout.log`, `stderr.log` and their archives in `DIR` instead of `~/.pm3/processes/NAME`. It, or its parent, must exist. |
| `--no-autorestart` | Do not restart the program when it exits on its own. |
| `--max-restarts N` | Give up after this many quick crashes in a row. Default 15. |
| `--restart-delay DURATION` | Wait at least this long before each automatic restart, such as `5s`. Default `0`, at most `1h`. |
| `--stop-exit-codes CODE...` | Exit codes that mean "done": not restarted, shown as stopped. `0 2` or `0,2`. |
| `--max-memory SIZE` | Restart when the whole process tree stays above this memory for 3 samples in a row: `500M`, `1.5G`, `2GiB`. At least `1M`. |
| `--cron SCHEDULE` | Restart a running process on this schedule, in server time: `"0 3 * * *"`, `@daily`. |
| `--kill-timeout DURATION` | How long `pm3 stop` waits after `SIGTERM` before `SIGKILL`, such as `10s` or `500ms`. Default `5s`. |
| `-i`, `--instances N` | Run `N` copies as a [cluster](/docs/process-management/clusters/), 1 to 1024. |
| `-p`, `--port PORT` | The port it listens on: the process gets `PORT`, and instance k of a cluster `port + k`. Before the program only. |
| `--no-wait` | Return at once instead of watching the first second for a crash. |

See [Starting processes](/docs/process-management/start/#automatic-restarts) for restarts, the memory limit and schedules.

### Batch results

`start`, `stop`, `restart`, `reload`, `scale`, `delete`, `flush`, `reset`, `revive`, `up` and `down` print one line per process, with the time it took or a note:

```text
√ api (1) restarted in 412 ms
√ web (2) stopped · was not running
× wrker  no process named 'wrker'
    processes  api (1), web (2), worker (3)
    hint: did you mean 'worker'?
────────────────────────
2 stopped, 1 failed
```

The summary line appears for three or more targets, or when one of several failed. If any target failed, `pm3` exits with status 1.

### pm3 describe

```sh
pm3 describe api
pm3 show 3
```

`pm3 describe` takes one name or ID, or one instance (`web:1`), and prints its name, ID, status, PID, start time, restart count, last exit, the reason and time of the last restart, CPU and memory, user, command line, working directory, the names of its environment variables (not their values), the path of its `.env` file, its restart settings, stop exit codes, memory limit, schedule with its next run and kill timeout, and its log files with the rotation size. For a project's entity it also shows the project and its file; with a [health check](/docs/process-management/health/#states), the check, its state and the last result; for a [job](/docs/process-management/jobs/#commands), its schedule and time zone, the last and the next run.

CPU and memory are for the whole process tree; with more than one process the part of the first one is added:

```text
┌──────────────┬──────────────────────────────────────────────────────────────────────────┐
│ last restart │ memory 812.0 MiB over max-memory 500M for 3 samples in a row · 2m 3s ago │
│ cpu          │ 12.0% (first process 0.1%)                                               │
│ memory       │ 120.4 MiB for 3 processes (first one 3.3 MiB)                            │
│ max memory   │ 500M (restart after 3 samples in a row above it)                         │
│ cron         │ 0 3 * * * · next 2026-12-28 03:00                                        │
└──────────────┴──────────────────────────────────────────────────────────────────────────┘
```

A full example is under [Inspecting a process](/docs/process-management/start/#inspecting-a-process).

## Projects

| Command | Aliases | Description |
| --- | --- | --- |
| `pm3 init [FILE]` | | Write `infra.pm3.kdl` by answering a few questions, show the plan, then start it. It also finds the databases the project uses (from `package.json`, Python, Cargo and `.env.example`) and offers `database` blocks for them. Options: `--add`, `-y`/`--yes`. See [Start with pm3 init](/docs/process-management/infra-file/#start-with-pm3-init). |
| `pm3 up [FILE] [OPTIONS]` | `apply` | Bring a project up as `infra.pm3.kdl` says: show the plan, then carry it out. Options: `--dry-run`, `--env NAME`, `--prune`, `--restart`, `--adopt`, `--no-wait`. See [Projects and pm3 up](/docs/process-management/projects/). |
| `pm3 down [PROJECT]` | | Stop a project, dependents first. `--delete` also forgets it; `-f`, `--file FILE` names it by its file. Default: the project of `./infra.pm3.kdl`. |
| `pm3 job run JOB` | | Run a job now, outside its schedule. |
| `pm3 job history JOB` | `pm3 job runs` | Show the runs a job keeps. |
| `pm3 job cancel JOB` | | Stop the run in progress. |
| `pm3 export [FILE]` | | Write `infra.pm3.kdl` from the processes pm3 has now; `-` prints it. Options: `--only NAME,...`, `--with-env`, `--force`, `--full`. |

See [Projects and pm3 up](/docs/process-management/projects/), [Jobs](/docs/process-management/jobs/) and the [infra.pm3.kdl reference](/docs/process-management/infra-file/).

## Databases

| Command | Description |
| --- | --- |
| `pm3 db url DB [--reveal]` | The address apps use, the password hidden unless `--reveal`. |
| `pm3 db shell DB` | The engine's client (`psql`, `mysql`, `valkey-cli`, `sqlite3`) as the application. |
| `pm3 db rotate DB` | A new password; the processes that use the database restart one at a time. |
| `pm3 db trust DB` | Accept the changed files of the database's engine build. |
| `pm3 db backup DB [--name BLOCK]` | Make a backup now. |
| `pm3 db backups DB` | The backups: when, how big, where they went. |
| `pm3 db restore DB [ID] [--from TARGET] [--yes]` | Restore the newest backup, or `ID`; stops what uses the database meanwhile. |
| `pm3 db import DB --from URL \| --from-file FILE` | Data from another database or a dump file. |
| `pm3 db update DB [--now]` | A newer release of the engine's major version: show it, or install it now. |
| `pm3 db upgrade DB --to MAJOR \| --finish [--yes]` | Move the data to another major version; `--finish` drops the copy kept from before. |
| `pm3 engines ls` / `gc` / `repair [BUILD]` | The engine builds: list them, remove unused ones, install changed ones again. |
| `pm3 logs DB --backup [BLOCK]` | A database's backup log. |

See [Running databases](/docs/databases/databases/), [Backups](/docs/databases/backups/) and [Updates and upgrades](/docs/databases/updates/).

## Logs and monitoring

| Command | Aliases | Description |
| --- | --- | --- |
| `pm3 logs [TARGET...]` | | Print recent lines and follow new output, or search the files and archives with `--since` and `--grep`. See [Logs](/docs/monitoring/logs/). |
| `pm3 flush [TARGET...]` | `clear` | Empty log files. All processes when no target is given. |
| `pm3 monit` | `monitor` | Open the [terminal monitor](/docs/monitoring/monit/). |
| `pm3 metrics TARGET [--since D] [--step D]` | | Print the CPU and memory history of one process; `--server` instead of a target for the server. See [Metrics history](/docs/monitoring/metrics-history/). |
| `pm3 notify test` | | Send a test message to every channel of `~/.pm3/pm3.kdl`. See [Alerts](/docs/monitoring/alerts/). |

### pm3 logs options

| Option | Description |
| --- | --- |
| `-n`, `--lines N` | Past lines to show per stream. Default 25, at most 10 000. |
| `--err` | Only standard error. |
| `--out` | Only standard output. |
| `-t`, `--timestamp` | Prefix live lines with the time they were written (`HH:MM:SS`, UTC). |
| `--nostream` | Print the past lines and exit instead of following. |
| `--raw` | Lines only, without the name prefix. |
| `--since DURATION` | Search the files and their gzip archives for lines of the last `30s`, `15m`, `2h` or `7d`, print them and exit. |
| `--grep TEXT` | Search for lines that contain `TEXT`, print them and exit. |
| `-i`, `--ignore-case` | With `--grep`: ignore case. |
| `--run RUN` | One run of a job: `last`, `-2`, or its number. See [One run of a job](/docs/monitoring/logs/#one-run-of-a-job). |

```sh
pm3 logs api --since 2h --grep error
```

`--since` is exact only for processes with `--log-timestamps`; for the others it takes whole files by their modification time and says that the result is approximate. See [Searching logs](/docs/monitoring/logs/#searching-logs).

### Metrics

```sh
pm3 metrics api
pm3 metrics 2 --since 300
pm3 metrics api --since 30d --step 1h
pm3 metrics --server --since 24h
```

`pm3 metrics` takes one process name or ID, or `--server` for the machine itself, and prints its history over the last `--since` (seconds, or a duration such as `15m`, `24h`, `30d`, `1y`; default 60 seconds), oldest first, for the whole process tree, as a table with the average and peak in its last rows. `--step` sets the length of one point; without it the span is cut into about 60 points. A point longer than a second adds `CPU MAX` and `MEM MAX` columns, and the time shows the date once the span is over a day. CPU and memory turn yellow and red at the same levels as in [`pm3 list`](/docs/process-management/list/):

```text
┌────────────┬──────┬─────────┐
│ TIME (UTC) │  CPU │     MEM │
├────────────┼──────┼─────────┤
│ 09:14:01   │ 0.7% │ 38.4 MB │
│ 09:14:02   │ 1.2% │ 38.5 MB │
│ 09:14:03   │ 0.6% │ 38.9 MB │
├────────────┴──────┴─────────┤
│ 3 samples                   │
│ CPU avg 0.8% peak 1.2%      │
│ MEM peak 38.9 MB            │
└─────────────────────────────┘
```

The daemon records one sample per second and keeps seconds for 24 hours, minutes for 30 days and 15 minutes for 400 days in `~/.pm3/processes/NAME/metrics.pm3m`, a fixed-size file of about 2.3 MB that never grows. The tiers are settings; see [Metrics history](/docs/monitoring/metrics-history/). `pm3 delete` removes the file. How this store compares with the SQLite store of 0.2 is on the [benchmarks page](/benchmarks/#metrics-store).

> Metrics in the SQLite database of 0.2 (`~/.pm3/metrics.db`) are not carried over; the daemon deletes that file.

## Persistence

| Command | Aliases | Description |
| --- | --- | --- |
| `pm3 save` | `dump` | Save each process to `~/.pm3/configs/NAME.kdl`. |
| `pm3 revive` | `resurrect` | Replace the current list with the saved one. Changes nothing if any file is invalid. |
| `pm3 check [FILES...]` | | Check the saved files, or an `infra.pm3.kdl`, without the daemon. Default: every `~/.pm3/configs/*.kdl`. `--effective [FILE]` prints a project file with every setting it will use. With `--json`, each problem has its line, code, hint and, where there is one, the fix. |
| `pm3 schema [--json]` | | Every block and setting of the project file and of `pm3.kdl`: values, defaults, the version that added it. |
| `pm3 explain PATH` | | One setting, such as `database.backup.keep` or `pm3.kdl.alerts`, with an example. Works without the daemon or the network. |

See [Save and revive](/docs/process-management/save-and-revive/).

## Moving from PM2

| Command | Description |
| --- | --- |
| `pm3 import [APPS...]` | Move PM2 apps to PM3 one at a time, with a rollback if an app does not start. Options: `--dry-run`, `--from FILE`, `--pm2 PATH`, `--delete-from-pm2`, `-y`/`--yes`. With `--to FILE` it only writes a [project file](/docs/process-management/projects/); then also `--with-env` and `--force`. |

See [Migrating from PM2](/docs/getting-started/migrating-from-pm2/).

## Daemon

| Command | Description |
| --- | --- |
| `pm3 ping` | Check that the daemon is reachable. |
| `pm3 update [TAG] [--check] [--dry-run] [--yes]` | Install the latest release (or `TAG`) with its own `install.sh`; see [Updating](/docs/getting-started/updating/). |

The daemon itself is managed with systemd; see [systemd and multiple users](/docs/configuration/systemd/#managing-the-service).

## Shell completions

`pm3 completions SHELL` prints a completion script for `bash`, `zsh`, `fish`, `powershell` or `elvish`. Install it once:

```sh
# bash
pm3 completions bash | sudo tee /etc/bash_completion.d/pm3 > /dev/null

# zsh: any directory in $fpath, as a file named _pm3
mkdir -p ~/.zfunc
pm3 completions zsh > ~/.zfunc/_pm3
# and in ~/.zshrc, before compinit: fpath=(~/.zfunc $fpath)

# fish
pm3 completions fish > ~/.config/fish/completions/pm3.fish
```

Open a new shell for it to take effect.

## Global options

These work with every command and go before or after the command name: `pm3 --json list` and `pm3 list --json` are the same.

| Option | Description |
| --- | --- |
| `--json` | Print machine-readable JSON instead of tables and text. |
| `--no-color` | No colours. |
| `--timeout DURATION` | Wait this long for the daemon's answer, such as `30s` or `2m`. Default 10 s; 2 minutes for `stop`, `restart`, `delete`, `revive`, `down` and `scale`; 15 minutes for `up` and `reload`, which wait for each step to be ready. |
| `-h`, `--help` | Print help. |
| `-V`, `--version` | Print the version. |

Colours are also turned off by `NO_COLOR=1`, by `TERM=dumb`, and when the output is not a terminal.

A `stop` or `restart` waits up to the kill timeout of each process, so with many slow processes raise `--timeout`.

### JSON output

`--json` is supported by `list`, `describe`, `metrics`, `check`, `up`, `export`, `import --dry-run`, `job history`, the log search (`logs --since`/`--grep`/`--run`) and the batch commands (`start`, `stop`, `restart`, `reload`, `scale`, `delete`, `flush`, `reset`, `revive`, `down`). The batch commands print `{"ok": ..., "action": ..., "results": [...]}` with one entry per target; `up` adds the `plan`.

`pm3 list --json` prints `{"projects": [...], "entities": [...]}`; `pm3 list --flat --json` prints one object per process or instance, as 0.6 did. See [JSON output](/docs/process-management/list/#json-output).

```sh
pm3 list --flat --json | jq -r '.[] | select(.status != "running") | .name'
```

Errors are JSON too, on standard output, with exit status 1:

```json
{"ok":false,"error":{"message":"no process named 'wrker'","details":[["processes","api (1), worker (2)"]],"hints":["did you mean 'worker'?"]}}
```

## Errors

When a command fails, `pm3` prints a block to standard error and exits with status 1: what happened, the details it checked as `key  value` lines, and `hint:` lines with the command to run next.

The daemon is not running:

```text
× pm3: the pm3 daemon is not running
  address    127.0.0.1:41235
  cause      Connection refused (os error 111)
  port from  /home/deploy/.pm3/daemon.kdl (written 2h 4m ago)
  hint: start it: sudo systemctl start pm3-deploy
  hint: see why it stopped: systemctl status pm3-deploy  /  journalctl -u pm3-deploy -n 50
```

The program is not on `PATH`. The directories searched are listed, and a file of that name in the current directory is pointed out:

```text
× pm3: command 'worker' was not found
  searched PATH  /usr/local/bin
                 /usr/bin
                 /bin
  but found      /srv/app/worker
  hint: to run the file in this directory: pm3 start ./worker
  hint: if it is a script without an extension: pm3 start --interpreter bash ./worker
```

Other cases are explained the same way:

- **The interpreter of a script is missing** (`node` for a `.js` file, say): the searched `PATH` and a hint to install it or to name one with `--interpreter`.
- **The file is not executable, or has no `#!` line**: a hint to `chmod +x` it, or to start it through its interpreter with `--interpreter`. A `#!` line that names a missing interpreter is shown.
- **The program exits right after `pm3 start`**: `pm3 start` watches the first second and prints the status, exit code, the last lines of standard error and the log file. `--no-wait` skips the watch.
- **The CLI and the daemon are different versions**: a hint to update; the installer replaces both together. `pm3 reset` sent to a daemon older than 0.6 says to restart the daemon.
- **A schedule or size is invalid**: the reason, such as `hour 25 is out of range (0-23)` or `'lots' is not a size; write it like 500M or 1G`.
- **A saved file is invalid**: the file, the line and what is wrong. See [Save and revive](/docs/process-management/save-and-revive/#what-counts-as-an-error).
- **A project file is invalid**: every problem at once, each with its line, and nothing is changed. See [Mistakes are errors](/docs/process-management/projects/#mistakes-are-errors).

## Installer

```sh
sudo sh install.sh [--user USER] [--version TAG] [--from-dir DIR] [--uninstall] [--yes]
```

See [Installation](/docs/getting-started/installation/#installer-options).
