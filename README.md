# PM3

Website and documentation: <https://pm3.stegailo.com> (source in [`landing/`](landing/)).

PM3 is a process manager consisting of a command-line interface (CLI), a daemon for background monitoring, and a terminal monitor (`pm3 monit`) for live CPU/RAM charts and logs.

## Project Structure

- `pm3-common/` - Shared Rust crate: wire encryption and PM3 state paths used by the CLI and daemon.
- `pm3/` - Main CLI application built with Rust. Provides a terminal user interface for managing processes.
- `pm3-daemon/` - Background daemon service built with Rust. Runs as a server to monitor and control processes, using SQLite for 24h metrics history. An optional loopback HTTP API is compiled out by default (`--features http-api`).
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
pm3 start /absolute/path/to/app --name app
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
HTTP API on `PM3_IP`/`PM3_API_PORT`; release builds do not include it. App environment defaults in `pm3.env` are
preserved, with the service environment taking precedence. systemd does not source
login shell files such as `.bashrc` or nvm setup. Use absolute interpreter paths
and `sudo systemctl edit pm3-USER` for service environment/PATH overrides.

Run `pm3 save` after changing processes. Installed services set `PM3_RESTORE=1`
and restore saved definitions at startup/boot. Saved stopped processes remain
stopped. A service stop/restart terminates that user's managed process group.
Manual daemon launches retain explicit `pm3 revive` behavior unless
`PM3_RESTORE=1` is set.

### Restarts and stopping

An application that exits on its own is restarted automatically, after a delay
that starts at 100 ms and doubles up to 15 s. The delay resets after a run lasts
at least `min_uptime_ms` (1 s). After `max_restarts` (15) consecutive short runs
PM3 stops trying and `pm3 list` shows `ERRORED`; `pm3 start NAME` or
`pm3 restart NAME` tries again. The `↺` column counts automatic restarts.

`pm3 stop` and `pm3 restart` send SIGTERM to the application's process group,
wait up to `kill_timeout_ms` (5 s), then SIGKILL whatever remains. On Windows the
process is terminated immediately.

`pm3 save` writes one JSON file per process to `~/.pm3/configs/NAME.json` (the
previous set is kept in `~/.pm3/configs.old`). It stores the state you asked for:
a process that crashed is still saved as active. Arguments are stored as a list,
so spaces inside one argument are preserved. A process keeps its id across
`pm3 save`, `pm3 revive` and daemon restarts. Restart and stop settings can be
edited there, followed by `pm3 revive`:

```json
{
  "id": 3,
  "proc_name": "api",
  "exec_dir": "/srv/api",
  "exec_name": "/usr/bin/node",
  "exec_args": ["server.js", "--motd", "hello world"],
  "env": { "PORT": "3000" },
  "active": true,
  "max_log_size": 10,
  "restart": { "autorestart": true, "max_restarts": 15, "min_uptime_ms": 1000 },
  "kill_timeout_ms": 5000
}
```

`pm3 start` takes `--env KEY=VALUE` (repeatable) and `--cwd DIR` for the
process; its variables apply on top of the defaults from `pm3.env`.
`pm3 describe NAME` shows the status, last exit code, command line, working
directory, the names of its variables (not their values) and its log files.
`pm3 delete` also drops the process's metrics history and ends `pm3 logs`
sessions that follow only that process; its log files stay on disk.

### Logs

Each process writes to `~/.pm3/processes/NAME/stdout.log` and `stderr.log`. A
file that would grow past `max_log_size` MiB (10 by default, `pm3 start
--max-size N` to change) is rotated: it becomes `stdout.1.log.gz`, older archives
move up to `stdout.5.log.gz`, and the oldest is deleted. Read archives with
`zless`. `pm3 logs` shows past lines from the current file, then follows live
output line by line.

Files saved by older versions (`NAME.proc`) are still read and are converted to
JSON by the next `pm3 save`. A file that cannot be read is skipped with a message
in the daemon log. Process names may contain letters, digits, `.`, `_` and `-`.

The CLI and daemon must be the same version. An older `pm3` talking to a newer
daemon is told to update.

On Linux, SIGTERM/SIGINT and `systemctl stop`/`restart` stop the daemon's command
loop, send SIGTERM to each application's process group, and allow up to 10 seconds
for application shutdown before killing remaining group members. PM3 then drains
stdout/stderr to EOF, writes queued log buffers, and waits for file writes before
exiting. The system unit uses `KillMode=mixed` so systemd lets the daemon perform
this sequence first; its 30-second timeout remains the final cleanup bound.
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
