# PM3

Website and documentation: <https://pm3.stegailo.com> (source in [`landing/`](landing/)).

PM3 is a process manager consisting of a command-line interface (CLI), a daemon for background monitoring, and a terminal monitor (`pm3 monit`) for live CPU/RAM charts and logs.

## Project Structure

- `pm3-common/` - Shared Rust crate: wire encryption and PM3 state paths used by the CLI and daemon.
- `pm3/` - Main CLI application built with Rust. Provides a terminal user interface for managing processes.
- `pm3-daemon/` - Background daemon service built with Rust. Runs as a server to monitor and control processes, keeping a year of metrics in a fixed-size file of tiers per process and for the server. An optional loopback HTTP API is compiled out by default (`--features http-api`).
- `.github/workflows/` - CI/CD pipelines for building and releasing the project.
- `install.sh` - Installation script for deploying PM3 on Linux systems.

## Requirements

### For pm3 and pm3-daemon
- Rust (latest stable version) and Cargo (Rust's package manager).

## Setup and Running

### Building and Running pm3 (CLI)
1. Navigate to the `pm3/` directory.
2. Ensure Rust and Cargo are installed.
3. Run `cargo build --release` to build the project.
4. Run `cargo run` to start the CLI application.

### Building and Running pm3-daemon
1. Navigate to the `pm3-daemon/` directory.
2. Ensure Rust and Cargo are installed.
3. Run `cargo build --release` to build the daemon.
4. Run `cargo run` to start the daemon service.

### Installation

PM3 keeps **one daemon per Unix user**. Each daemon is supervised by a separate
**system** systemd service: `pm3-root.service`, `pm3-ubuntu.service`, etc. It runs
as that user and keeps the user's existing `~/.pm3` directory. Logging in or
starting a per-user systemd manager is not required.

Download `install.sh` from a compatible PM3 release and run:

```sh
sudo sh install.sh --yes              # installs for the sudo caller
pm3 start --name app /absolute/path/to/app
pm3 save
pm3 list
```

Running the installer directly as root installs `pm3-root`. Explicit account
selection takes precedence over `SUDO_USER`:

```sh
sudo sh install.sh --yes --user root
sudo sh install.sh --yes --user ubuntu

sudo systemctl status pm3-root pm3-ubuntu
sudo systemctl restart pm3-ubuntu
sudo journalctl -u pm3-ubuntu -f
systemctl list-units --all 'pm3-*.service'
```

The account must already exist and have a home directory. Normal Linux account
names containing letters, digits, underscores, dots and hyphens are supported;
names beginning with a digit, dot or hyphen are rejected.

| Account | System service | Process owner | State and settings |
| --- | --- | --- | --- |
| root | `pm3-root.service` | root | `/root/.pm3/` |
| ubuntu | `pm3-ubuntu.service` | ubuntu | `/home/ubuntu/.pm3/` |

The actual home comes from the system account database, not the installer's
`HOME`. Binaries are shared under `/opt/pm3/current`, with the CLI
available as `/usr/local/bin/pm3`. No shell-profile edits or linger configuration
are needed. Service files are written to `/etc/systemd/system/pm3-USER.service`.

Run `pm3` as the account whose processes you want to manage. The CLI retains its
home-based discovery; it does not switch to a shared default daemon. When
administering another account, set both identity and home:

```sh
pm3 list                         # current user's daemon
sudo -H pm3 list                 # root's daemon
sudo -H -u ubuntu pm3 list       # ubuntu's daemon
```

Avoid preserving another user's `HOME` when switching accounts. Each `.pm3`
directory is private (0700), and its discovery credentials are private (0600).
The daemon refuses a second launch against the same directory.

#### Configuration and boot

Edit `~/.pm3/pm3.env` as the service's user and restart `pm3-USER`. Optional
`PM3_PORT` pins the encrypted CLI port; normally each daemon reserves a free
loopback port and the CLI discovers it from `~/.pm3/config.proc`. An explicitly
configured port conflict fails startup with a journal error. `pm3 monit` reads
metrics and logs over the same encrypted, per-user channel, so different users'
data never mix and no extra port is opened.

Daemons built with `--features http-api` additionally serve an unauthenticated
HTTP API on `PM3_IP`/`PM3_API_PORT`; release builds do not include it.

Settings in `pm3.env` other than `PM3_*` are app defaults: they are copied into
the `.env` file of each process created afterwards (see below), and do not reach
existing processes. systemd does not source login shell files such as `.bashrc`
or nvm setup; use absolute interpreter paths, or set `PATH` in the process's
`.env`.

Run `pm3 save` after changing processes. Installed services set `PM3_RESTORE=1`
and restore saved definitions at startup/boot. Saved stopped processes remain
stopped. A service stop/restart terminates that user's managed process group.
Manual daemon launches retain explicit `pm3 revive` behavior unless
`PM3_RESTORE=1` is set.

### Commands

```sh
pm3 start [OPTIONS] PROGRAM [ARGS...]   # start and keep running
pm3 list                                # ls, status
pm3 stop|restart|delete NAME|ID... | all
pm3 logs [NAME...]                      # past lines, then follow
pm3 logs NAME --since 2h --grep error   # search the files and archives
pm3 describe NAME                       # show
pm3 metrics NAME --since 30d             # --step 1h, --server
pm3 monit                               # full-screen monitor
pm3 reset NAME|ID... | all              # zero the restart counters
pm3 save | revive | check               # persistence
pm3 init                                # write infra.pm3.kdl step by step
pm3 apply [FILE]                        # make processes match infra.pm3.kdl
pm3 export [FILE]                       # write infra.pm3.kdl from what runs now
pm3 import                              # move apps from PM2
pm3 completions bash|zsh|fish|powershell|elvish
```

Aliases: `ls`/`status` (list), `rm`/`remove` (delete), `reload` (restart),
`show` (describe), `dump` (save), `resurrect` (revive), `monitor` (monit),
`clear` (flush). `pm3 --help` and `pm3 COMMAND --help` list every option.

#### Starting

As with PM2, pm3's own options are recognised anywhere before `--`, before or
after the program (`--name api` and `--name=api` both work). Flags pm3 does not
know, and everything after `--`, go to the program; use `--` to pass the
program a flag pm3 also has:

```sh
pm3 start server.js --name api --port 3000     # server.js gets --port 3000
pm3 start app.js --name api -- --name x        # app.js gets --name x
pm3 start --interpreter /opt/venv/bin/python app.py
pm3 start -n worker --env-file .env.prod -e QUEUE=emails ./bin/worker
```

| Option | Meaning |
| --- | --- |
| `-n`, `--name NAME` | Process name (default: the file name without extension) |
| `--interpreter PROGRAM` | Run the script with this interpreter |
| `--cwd DIR` | Working directory (default: the current one) |
| `-e`, `--env KEY=VALUE` | Set a variable in the process's `.env` (repeatable) |
| `--env-file FILE` | Add the `KEY=value` lines of a file to the `.env`; `--env` wins |
| `-m`, `--max-size MB` | Rotate each log file at this size (1 to 65535; default 10) |
| `--no-autorestart` | Do not restart the program when it exits on its own |
| `--max-restarts N` | Give up after this many quick crashes in a row (default 15) |
| `--restart-delay DURATION` | Wait at least this long before each automatic restart (`5s`; default 0) |
| `--stop-exit-codes CODE...` | Exit codes that mean "done": not restarted, shown as stopped (`0 2` or `0,2`) |
| `--max-memory SIZE` | Restart when the whole process tree stays above this memory (`500M`, `1G`) |
| `--cron SCHEDULE` | Restart on a schedule, server time (`"0 3 * * *"`: every night at 3:00) |
| `--kill-timeout DURATION` | Wait after SIGTERM before SIGKILL (`10s`, `500ms`; default 5s) |
| `--log-timestamps` | Start every line in the log files with the local time |
| `--log-dir DIR` | Keep `stdout.log` and `stderr.log` in this directory |
| `--no-wait` | Do not watch the first second for a crash |

Script paths are stored as absolute paths. Before sending anything, `pm3 start`
checks that the program and its interpreter exist; afterwards it watches the
process for about a second, and a program that exits at once is reported with
its status, exit code, last stderr lines and log file.

#### Listing

```text
┌────┬────────┬───────────────┬─────┬──────┬─────────┬────────┬──────┬──────┐
│ ID │ NAME   │ STATUS        │ RST │  CPU │     MEM │ UPTIME │  PID │ USER │
├────┼────────┼───────────────┼─────┼──────┼─────────┼────────┼──────┼──────┤
│  1 │ api    │ ● running     │   0 │ 3.1% │ 84.0 MB │ 2h 4m  │ 4121 │ app  │
│  2 │ worker │ × errored (1) │  15 │    - │       - │ -      │    - │ app  │
│  3 │ cron   │ ○ stopped     │   0 │    - │       - │ -      │    - │ -    │
├────┴────────┴───────────────┴─────┴──────┴─────────┴────────┴──────┴──────┤
│ 1 running · 1 errored · 1 stopped   CPU 3.1%   MEM 84.0 MB                 │
└────────────────────────────────────────────────────────────────────────────┘
```

Statuses: `● running`, `○ stopped` (with the code after one of
`--stop-exit-codes`), `○ exited (code)` (automatic restarts off),
`◊ restarting (code)`, `× errored (code)`. `RST` counts automatic restarts.
CPU turns yellow at 50 % and red at 85 %, memory at 512 MB and 2 GB. When the
table does not fit the terminal, `PID` and `USER` are dropped first, then long
names are cut. CPU and memory are those of the whole process tree: the
process, its children and the rest of its process group, so `npm start` or a
shell wrapper shows what the application really uses.

The frame and marks keep to characters that the console fonts of Windows and
PuTTY have (Consolas, Lucida Console, Courier New), so nothing turns into an
empty box over SSH. `TERM=dumb` or a locale without UTF-8 gives plain ASCII
(`+--+`, `* running`); `PM3_GLYPHS=ascii` or `PM3_GLYPHS=unicode` decides by
hand. `pm3 describe`, `pm3 metrics` and the `pm3 apply` plan use the same
frame.

#### Batch commands

`start`, `stop`, `restart`, `delete`, `flush` and `revive` print one line per
process, a summary for three or more targets, and exit with status 1 if any
target failed:

```text
√ api (1) restarted in 412 ms
√ web (2) stopped · was not running
× wrker  no process named 'wrker'
    processes  api (1), web (2), worker (3)
    hint: did you mean 'worker'?
```

`pm3 delete all` asks for confirmation on a terminal and needs `--yes`
otherwise.

#### Errors

Every error is a block: what happened, the details pm3 checked, and hints with
the command to run next. For example, when the daemon is not running:

```text
× pm3: the pm3 daemon is not running
  address    127.0.0.1:41235
  cause      Connection refused (os error 111)
  port from  /home/app/.pm3/config.proc (written 2h 4m ago)
  hint: start it: sudo systemctl start pm3-app
  hint: see why it stopped: systemctl status pm3-app  /  journalctl -u pm3-app -n 50
```

A command that is not found lists the `PATH` directories searched (and suggests
`./name` if the file is in the current directory); a missing script interpreter
suggests `--interpreter`; a file that is not executable or has no `#!` line
suggests `chmod +x` or `--interpreter`; a CLI and daemon of different versions
are told to update.

#### Global options

- `--json`: machine-readable output for `list`, `describe`, `metrics`, `check`,
  `apply`, `export`, `import --dry-run` and the batch commands. Errors become
  `{"ok":false,"error":{"message":...,"details":...,"hints":...}}` with exit
  status 1.
- `--no-color`: no colours. Also off with `NO_COLOR=1`, `TERM=dumb`, or when the
  output is not a terminal.
- `--timeout DURATION`: how long to wait for the daemon (`30s`, `2m`). Default
  10 s, 2 minutes for `stop`, `restart`, `delete`, `revive` and `apply`.

#### Shell completions

```sh
pm3 completions bash | sudo tee /etc/bash_completion.d/pm3 > /dev/null
pm3 completions zsh > ~/.zfunc/_pm3            # any directory in $fpath
pm3 completions fish > ~/.config/fish/completions/pm3.fish
```

#### Moving from PM2

`pm3 import` reads `pm2 jlist` (or `--from ~/.pm2/dump.pm2`), prints a plan per
app (the KDL file it will write, the names of the environment variables, and
warnings for what pm3 does not have: cluster mode and `instances`, `watch`)
and asks once (`--yes` skips the
question). Then, one app at a time, it runs `pm2 stop ID` to free the port,
starts the app under pm3 with the same interpreter, `node_args`, script,
arguments, directory, environment (without PM2's own variables) and restart
settings (`max_memory_restart`, `cron_restart`, `restart_delay` and
`stop_exit_codes` included), and watches the first second. If the app does not stay up, it is
removed from pm3 and `pm2 restart ID` brings it back, with the reason shown.
Apps that are not running in PM2 are created stopped.

```sh
pm3 import --dry-run          # show the plan, change nothing
pm3 import api worker         # only these apps
pm3 import --yes --delete-from-pm2
```

PM2 definitions are left stopped unless `--delete-from-pm2`; `--pm2 PATH` names
the pm2 binary. At the end pm3 saves its list and prints the next steps
(`pm2 save`, `pm2 delete NAME`, `pm2 unstartup`).

`pm3 import --to infra.pm3.kdl` writes a project file (below) from the PM2 apps
instead, and stops or starts nothing.

### Projects: infra.pm3.kdl

One file in the repository describes every process of a project. `pm3 init`
writes it step by step: it finds what can be run (package.json scripts, Python,
Cargo, Go, executable scripts), asks for the name, the command, restarts, a
memory limit, a schedule and the env file, checks every answer at once, then
shows the whole file and the `pm3 apply --dry-run` plan before it writes and
applies anything. `pm3 init --add` adds a process to an existing file; without
a terminal, `pm3 init --yes` takes the first command found and every default.

```kdl
process "api" format=4 {
    exec "node"
    args "server.js" "--port" "3000"
    cwd "."
    active #true
    restart autorestart=#true max-restarts=15 min-uptime-ms=1000 delay-ms=0
    stop-exit-codes #null
    kill-timeout-ms 5000
    max-memory "500M"
    cron #null
    max-log-size-mb 10
    log-timestamps #false
    log-dir #null
    env-file ".env"
}
```

The rules are those of the saved files (see below): every setting is required,
and a lost line is an error with its line number. `cwd`, `env-file` and `log-dir` (`#null` for
none) and an `exec` with a slash are relative to the file; an `exec` without one
is looked up in `PATH`. `args` are passed as written. `id=` and `infra-file` are
refused: the daemon numbers processes, and the owner is the file itself.

```sh
pm3 apply --dry-run                 # the plan only
pm3 apply                           # + new, ~ changed (restarts), = unchanged
pm3 apply --env production          # .env.production instead of .env
pm3 apply --prune                   # also delete what left the file
git pull && pm3 apply --restart     # new code: restart the unchanged ones too
```

- The whole file is checked first, including programs, directories and env
  files. If anything is wrong, every problem is listed and nothing changes.
- New definitions are written to `~/.pm3/configs` atomically before any
  application is restarted, so they survive a reboot without `pm3 save`.
- The exit status is 1 on any error, also when a process does not survive its
  first second. `--json` prints the plan and the results.
- The variables of the env file, on top of the usual base, become the process's
  whole `.env`. The plan names changed variables and never shows values. With
  `--env NAME` the variant must exist; nothing is merged or fallen back to.
- A process belongs to the infra file it came from, by its full path.
  `--prune` deletes only processes of this file. A name taken by a process
  started by hand, or by another file, is an error; `--adopt` takes it over.

`pm3 export [FILE] [--only NAME,...]` writes the file from the running
processes. Variables stay out of it: `--with-env` writes them to `.env.NAME`
files next to it (mode 0600). `pm3 check infra.pm3.kdl` checks a file without
the daemon. Files written for pm3 0.5 (`format=3` blocks) still apply, with
the new settings off, and `pm3 apply` names the command that rewrites them:
`pm3 export infra.pm3.kdl --only NAMES --force`. A GitHub Actions recipe is in the
[documentation](https://pm3.stegailo.com/docs/process-management/infra-file/).

### Restarts and stopping

An application that exits on its own is restarted automatically, after a delay
that starts at 100 ms and doubles up to 15 s. The delay resets after a run lasts
at least `min_uptime_ms` (1 s). After `max_restarts` (15) consecutive short runs
PM3 stops trying and `pm3 list` shows `× errored`; `pm3 start NAME` or
`pm3 restart NAME` tries again. The `RST` column counts automatic restarts. `pm3 start --no-autorestart`
turns restarts off; the process then shows `○ exited (code)`.

- `--restart-delay 5s` (`delay-ms` in KDL) is a floor under that back-off.
- `--stop-exit-codes 0 2`: an exit with one of these codes means the work is
  done; the process is not restarted and shows as stopped.
- `--max-memory 500M`: when the memory of the whole process tree is above the
  limit for 3 samples in a row (one per second), the process is restarted the
  usual way: SIGTERM, `kill-timeout-ms`, SIGKILL. Memory of a tree is a sum of
  PSS, so pages that forked workers or database backends share count once.
- `--cron "0 3 * * *"`: restarts on a schedule, run by the daemon in the
  server's local time. Five fields with lists, ranges, steps and names, or
  `@hourly`, `@daily`, `@weekly`, `@monthly`, `@yearly`. Only running processes
  are restarted, runs missed while the daemon was down are not made up, and
  daylight saving is handled like system cron.
- `pm3 reset NAME|all` sets the restart counters back to zero and starts
  nothing.

Each restart has a reason, shown by `pm3 describe` (`last restart`) and written
to the process's log as `[pm3] restarted: REASON`: `exited with code 1`,
`killed by signal SIGKILL (9)`, `memory 812.0 MiB over max-memory 500M for 3
samples in a row`, `cron "0 3 * * *"`, `pm3 apply` or `pm3 restart`.

`pm3 stop` and `pm3 restart` send SIGTERM to the application's process group,
wait up to `kill_timeout_ms` (5 s, `pm3 start --kill-timeout` to change), then
SIGKILL whatever remains. On Windows the
process is terminated immediately.

### Saved definitions

`pm3 save` writes one KDL file per process to `~/.pm3/configs/NAME.kdl`. The
file name must be the process name. It stores the state you asked for: a
process that crashed is still saved as active. Each argument is its own
string, so spaces inside one argument are preserved. A process keeps its id
across `pm3 save`, `pm3 revive` and daemon restarts.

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

The format is strict. Every setting is required, each exactly once: `exec`,
`args` (a bare `args` line when there are none), `cwd`, `active`, `restart`
with all four properties, `stop-exit-codes`, `kill-timeout-ms`, `max-memory`,
`cron`, `max-log-size-mb`, `log-timestamps`, `log-dir`, and `env-file` and
`infra-file`, which say where `pm3 apply` took the process from (`#null` for
one started by hand). `#null` turns a setting off. A file that
lost a line must never silently become a different process, as it would in a
format where a missing key falls back to a default. A missing or repeated
setting, an unknown one (with a "did you mean"), a value out of range
(`kill-timeout-ms` and `delay-ms` at most 3600000, `max-restarts` at most 10000,
`min-uptime-ms` at most 86400000, `max-log-size-mb` 1 to 65535, `max-memory`
at least 1M, a `cron` schedule that never fires) or a process
name that does not match the file name is an error with its line number.

Files with `format=3` were written by pm3 0.5 and have none of the settings
added in 0.6 (`delay-ms`, `stop-exit-codes`, `max-memory`, `cron`,
`log-timestamps`, `log-dir`); files with `format=2` (pm3 0.4) also have no
`env-file` and `infra-file`. Everything else is required. The daemon reads them
as they are, with the new settings off, and the next `pm3 save` or `pm3 apply`
writes `format=4`, which older releases cannot read: after that, going back to
0.5 means restoring the saved files from a backup. Files
without `format=` were written by pm3 0.3, which left out `args` when empty and
`max-log-size-mb` at its default: they still load with those two defaults, and
the daemon rewrites them. A higher format number is refused as written by a
newer pm3.

Files are written atomically (temporary file, fsync, rename), and `pm3 save`
swaps the whole directory at once, keeping the previous set in
`~/.pm3/configs.old`; an interrupted swap is finished when the daemon next
reads the directory.

`pm3 check [FILES]` validates the files locally, without the daemon, and exits
with status 1 if any is invalid:

```text
√ api.kdl  /usr/bin/node · active
× worker.kdl
    line 8: unknown setting 'kill-timout-ms' (did you mean 'kill-timeout-ms'?); settings: exec, args, cwd, active, restart, stop-exit-codes, kill-timeout-ms, max-memory, cron, max-log-size-mb, log-timestamps, log-dir, env-file, infra-file
2 checked, 1 invalid · pm3 revive and pm3 apply change nothing while a file is invalid
```

`pm3 revive` is all or nothing: if any file is invalid, nothing is stopped or
changed, and the error lists every bad file with its line. At daemon boot,
valid files are started and invalid ones are skipped with their error in the
daemon log.

### Environment

A process gets exactly the variables in its own file,
`~/.pm3/processes/NAME/.env`, and nothing else: not the daemon's environment,
not `pm3.env`, not another process's variables. The file is read at every
start and restart, so edit it and run `pm3 restart NAME`.

`pm3 start` creates it (mode 0600) from a small base taken from the daemon's
environment (`PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `LANG`, `LANGUAGE`, `LC_ALL`,
`TZ`, `TMPDIR`; on Windows the system variables programs need), the app
defaults from `pm3.env`, `PYTHONUNBUFFERED=1`, the variables of `--env-file
FILE`, and the `--env KEY=VALUE` values (repeatable). An existing file is kept,
with the `--env-file` and `--env` values set in it.

```sh
# ~/.pm3/processes/api/.env
PATH=/usr/local/bin:/usr/bin:/bin
HOME=/home/app
PORT=3000
GREETING="hello world"   # double quotes: \n \t \" \\ \$ escapes
RAW='$NOT_EXPANDED'      # single quotes: literal
```

There is no `$VAR` expansion: the process gets what is written. `pm3 delete`
removes the file.

`pm3 start` also takes `--cwd DIR`. `pm3 describe NAME` shows the status, last
exit code, command line, working directory, the names of its variables (not
their values), its `.env` and log files.

### Metrics

CPU and memory of the whole process tree are sampled every second (one pass
over `/proc` for all processes) and kept in tiers in
`~/.pm3/processes/NAME/metrics.pm3m`: seconds for 24 hours, minutes for 30 days
and 15 minutes for 400 days, each coarse point with its average, maximum and
number of samples, in a fixed-size file of 2.3 MB. A point overwrites the one a
full period earlier, so the file never grows and needs no cleanup. The tiers
are settings (`metrics { tier "1s" keep="365d" }` in `~/.pm3/pm3.kdl` or in an
entity), and files of 0.8.0 or of other tiers are rebuilt without losing what
the new tiers hold. The server's own CPU, memory and disks go to
`~/.pm3/server/metrics.pm3m` the same way. `pm3 metrics NAME --since 30d`
prints a table with the peak beside the average; `--server` for the server;
`pm3 monit` draws them over live, 1 hour, 24 hours, 30 days and a year.
`pm3 delete` removes the file. Metrics in the SQLite database of 0.2
(`~/.pm3/metrics.db`) are not carried over; the daemon deletes that file.

#### Metrics store

[`benches/metrics-store`](benches/metrics-store/README.md) measures the tiered
file against the SQLite store of 0.2 on the same workload (WSL2, Debian, ext4).
Paced like the daemon with 20 processes, the file writes 4.3 KB/s to disk
against 106.5 KB/s for SQLite (360 MB vs 8 983 MB a day, 25× less) while it
keeps a year instead of a day; replaying a day, its batch p99 is 25 µs vs
3 978 µs, and reading the last hour takes 36 µs vs 328 µs. It gives up ad-hoc
queries; the tiers are fixed for a file, and a change of tiers rewrites it.

### Logs

Each process writes to `~/.pm3/processes/NAME/stdout.log` and `stderr.log`. A
file that would grow past `max_log_size` MiB (10 by default, `pm3 start
--max-size N` to change) is rotated: it becomes `stdout.1.log.gz`, older archives
move up to `stdout.5.log.gz`, and the oldest is deleted. Read archives with
`zless`. `pm3 logs` shows past lines from the current file, then follows live
output line by line. The daemon flushes its buffers before the past lines are
read, so recent output appears at once.

Each line is prefixed with `name │` in a stable colour per process; stderr lines
are marked with a red `║`. Options: `-n`/`--lines N` (past lines per stream,
default 25), `--err` or `--out` (one stream), `-t`/`--timestamp` (`HH:MM:SS`
UTC on live lines), `--nostream` (print the tail and exit) and `--raw` (no
prefix).

`--log-timestamps` (`log-timestamps #true`) starts every line written to the
files with the local time, `2026-12-27T14:03:05.123+03:00 `. `--log-dir DIR`
(`log-dir`) keeps the files and their archives in another directory, which
must exist or have an existing parent; two processes cannot share one.

`pm3 logs NAME --since 2h --grep error` searches the current files and the
gzip archives, prints what matches and exits; `-i` ignores case. `--since`
takes `30s`, `15m`, `2h`, `7d`. Without log timestamps it can only go by the
time each file was written, and says the result is approximate.

Definitions saved by older versions (`NAME.json` from 0.2, `NAME.proc` from 0.1)
are converted when the daemon reads them: written as `NAME.kdl`, their
variables moved into the process's `.env`, the old file removed. A file that cannot be read is skipped with a message
in the daemon log. Process names may contain letters, digits, `.`, `_` and `-`.

The CLI and daemon must be the same version. An older `pm3` talking to a newer
daemon is told to update; after an update, a daemon that is still the old one
is reported with a hint to restart it.

On Linux, SIGTERM/SIGINT and `systemctl stop`/`restart` stop the daemon's command
loop, send SIGTERM to each application's process group at once, and give each
application its own `kill-timeout-ms` before killing remaining group members. PM3 then drains
stdout/stderr to EOF, writes queued log buffers, and waits for file writes before
exiting. The system unit uses `KillMode=mixed` so systemd lets the daemon perform
this sequence first. With `NotifyAccess=main`, the daemon asks systemd for the
time it needs (`EXTEND_TIMEOUT_USEC`: the longest kill timeout plus 15 s); the
installer also sets `TimeoutStopSec` to the longest saved kill timeout plus
15 s (at least 30 s).
Applications should finish their own buffered output in their SIGTERM handlers.
SIGKILL, power loss, failed storage, or applications that outlive the grace period
cannot provide the same guarantee. Shutdown/drain/write failures are reported as
a nonzero daemon exit instead of a successful shutdown.

#### Updates, migration and removal

```sh
sudo sh /opt/pm3/current/install.sh --yes --user ubuntu
sudo sh install.sh --yes --user ubuntu --version vX.Y.Z
sudo sh install.sh --yes --user ubuntu --uninstall
```

Updates stage and validate a complete release before switching binaries. Because
binaries are shared, the installer saves and restarts all active **managed PM3
system services**, plus the selected user's service. Expect a brief interruption
for their applications. Other users' identities, homes and settings are retained.
Repeat installation does not skip service setup just because versions match.
Concurrent installers are rejected. On a failed readiness check, the previous
binary release and selected service definition are restored and previously active
services are restarted. This is a binary rollback, not a database-schema rollback.
Old releases remain under `/opt/pm3/releases` for recovery.

The old official `/etc/systemd/user/pm3.service` installation is detected
automatically. For the selected account, the installer saves its live processes,
stops/disables the old user service, masks it for that account, and starts
`pm3-USER.service` using the **same `~/.pm3` directory**. It does not merge or move
users' data. Other users can be migrated separately. Failed migration restores
the selected account's former user service. Existing custom local user units are
reported for manual migration before any service is changed. A running legacy
daemon with an unreachable user manager must be stopped first.

The old `/usr/bin/pm3/pm3` path forwards to the current CLI, so old PATH entries
continue to work. The original CLI is saved as `/usr/bin/pm3/pm3.legacy`; old daemon
binaries remain available for users not yet migrated. Linger is left alone because
other services may depend on it. The old installed `install.sh` also forwards to
the new installer, with its original saved as `install.sh.legacy`.
Once all users have migrated, the administrator
can retire the shared legacy user unit and old binaries.

`--uninstall` stops/disables and removes only the selected user's managed system
service. It preserves that user's `.pm3` and the shared binaries. It does not
reenable the old user service.

#### Verifying downloads and service limits

Releases publish `SHA256SUMS` next to the archives. Before unpacking anything,
the installer checks the downloaded archive against it. Once the project pins its
minisign public key (`MINISIGN_PUBKEY` at the top of `install.sh`), releases must
also carry `SHA256SUMS.minisig`; the installer verifies it when `minisign` is
installed and otherwise reports that it checked SHA-256 only. Older releases
without checksums install with a warning while no key is pinned.

To check a release by hand:

```sh
sha256sum -c --ignore-missing SHA256SUMS
minisign -Vm SHA256SUMS -P <public key>
```

To enable signing, generate a key once with `minisign -G -W` (no password),
store the secret key file's contents as the repository secret
`MINISIGN_SECRET_KEY`, and put the public key into `install.sh`.

Services of regular accounts run with `NoNewPrivileges=yes`: their applications
cannot gain privileges through setuid programs such as `sudo`. `pm3-root` keeps
full access. The CLI port accepts at most 64 connections at a time, requests of
up to 1 MiB that arrive within 10 seconds, and `pm3 logs` returns at most 10 000
past lines per stream. A log reader that falls behind is told how many chunks it
missed instead of growing the daemon's memory.

#### Supported Linux systems and testing this branch

The official installer requires Linux with a running systemd system manager and
glibc. Release builds cover x86-64 (Ubuntu 22.04/glibc 2.35 baseline) and ARM64
(Ubuntu 24.04/glibc 2.39 baseline). Minimal hosts need `curl`, `tar`, standard
coreutils, `getent`, `runuser` and `flock`. Alpine/musl and hosts without systemd
are outside this installer. Incompatible older release archives are rejected
before changing services.

Before publishing a release, build and install this branch from a local bundle:

```sh
cargo build --release -p pm3 -p pm3-daemon
mkdir -p bundle
cp target/release/pm3 target/release/pm3-daemon bundle/
cp install.sh bundle/
sudo sh install.sh --yes --from-dir "$PWD/bundle" --user ubuntu
```

`sudo sh tests/install-users.sh` exercises the installer in a disposable chroot.
After debug builds, `sudo sh tests/linux-users.sh` tests real systemd daemons
under root and an unprivileged account, using temporary homes and transient units.
Neither test installs PM3 into the host's normal service/data paths. Rust tests
run with `cargo test --workspace` from the repository root. Windows/macOS retain their
existing home-based directory conventions.
