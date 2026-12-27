---
title: Installation
description: Install PM3 on a Linux server with systemd using the official installer.
order: 1
---

# Installation

PM3 is installed with a shell script that downloads a release from GitHub, puts the binaries under `/opt/pm3`, and creates a systemd service for one user account.

## Requirements

- Linux with a running **systemd** system manager.
- **glibc**. Release builds target x86-64 (Ubuntu 22.04, glibc 2.35 baseline) and ARM64 (Ubuntu 24.04, glibc 2.39 baseline).
- `curl`, `tar`, standard coreutils, `getent`, `runuser` and `flock`. Most distributions ship these already.
- Root access through `sudo`.

## Install for your account

Run the installer with `sudo`. By default it installs PM3 for the account that called `sudo`:

```sh
curl -fsSL https://pm3.stegailo.com/install.sh | sudo sh -s -- --yes
```

If you prefer to read the script before running it, download it first:

```sh
curl -fsSLO https://pm3.stegailo.com/install.sh
less install.sh
sudo sh install.sh --yes
```

When it finishes you have:

| What | Where |
| --- | --- |
| The `pm3` command | `/usr/local/bin/pm3` |
| Shared binaries | `/opt/pm3/current` (previous releases are kept in `/opt/pm3/releases`) |
| Your daemon's service | `/etc/systemd/system/pm3-USER.service` |
| Your processes, logs and settings | `~/.pm3/` |

Check that your daemon is running:

```sh
pm3 ping
pm3 list
```

## Install for a different account

Use `--user` to choose the account explicitly. It takes precedence over the account that called `sudo`. Running the installer directly as root, without `--user`, installs `pm3-root`.

```sh
sudo sh install.sh --yes --user ubuntu   # pm3-ubuntu.service
sudo sh install.sh --yes --user root     # pm3-root.service
```

The account must already exist and have a home directory. Each account gets its own daemon; see [systemd and multiple users](/docs/configuration/systemd/).

## Installer options

| Option | Meaning |
| --- | --- |
| `--user USER` | Account to install for. Defaults to the `sudo` caller, otherwise root. |
| `--version TAG` | Install a specific GitHub release tag instead of the latest. |
| `--from-dir DIR` | Install from a local bundle containing `pm3` and `pm3-daemon`. |
| `--uninstall` | Remove this user's service. See [Uninstall](/docs/getting-started/uninstall/). |
| `-y`, `--yes` | Do not ask for confirmation. |
| `-h`, `--help` | Show help. |

## Coming from an older PM3

Earlier versions ran PM3 as a per-user systemd *user* unit (`/etc/systemd/user/pm3.service`). The installer detects this for the selected account: it saves the running processes, disables the old unit, and starts `pm3-USER.service` using the **same** `~/.pm3` directory. If migration fails, the old service is restored. Other accounts can be migrated one at a time by running the installer with their `--user`.

The old `/usr/bin/pm3/pm3` path keeps working and forwards to the new CLI.

## Shell completions

To complete `pm3` commands and options with `Tab`, install the completion script for your shell, for example for bash:

```sh
pm3 completions bash | sudo tee /etc/bash_completion.d/pm3 > /dev/null
```

zsh, fish, PowerShell and elvish are covered in the [CLI reference](/docs/reference/cli/#shell-completions).

## Next steps

Continue with the [Quick start](/docs/getting-started/quick-start/). If your apps run under PM2 today, see [Migrating from PM2](/docs/getting-started/migrating-from-pm2/).
