---
title: Updating
description: Update PM3 to the latest or a specific release.
order: 4
---

# Updating

From 0.7 on, pm3 updates itself:

```sh
pm3 update --check     # is a newer release out?
pm3 update             # asks, then installs the latest release
pm3 update v0.7.1      # a given release
```

`pm3 update` downloads the release archive and its `SHA256SUMS` from GitHub, over several connections and resumed after a break, checks the archive and unpacks it. Then the new build installs itself with `sudo` (`pm3 self-install`; a release older than 0.8 runs its `install.sh`), so everything in [What happens during an update](#what-happens-during-an-update) applies: the processes of every pm3 service are saved, the new daemon is checked against `~/.pm3` before the switch, the services restart, and the old binaries come back if a service does not. It works for a pm3 that `install.sh` put in `/opt/pm3`, on Linux, and needs no `curl`. It does not go back to a release older than 0.7.0, which cannot read what 0.7 writes.

```text
$ pm3 update
▲ Update pm3 0.8.0 → 0.8.1? Every pm3 service on this server restarts; their processes are saved first and started again. [y/N] y
the installer needs root: sudo may ask for your password
Verified pm3-linux-x86_64.tar.gz (SHA-256).
Installed pm3-ubuntu.service. Daemon and applications run as ubuntu.
…
√ pm3 0.8.1 installed · what changed: https://github.com/StegailoDev/pm3/releases/tag/v0.8.1
```

`--dry-run` shows the installer command without running it; `--json` with `--check` prints `{"current", "latest", "newer", "tag", "url"}`. Without a terminal, `pm3 update` needs `--yes`.

### Updating on a schedule

`pm3 update --yes` can run as a [job](/docs/process-management/jobs/) of root's pm3:

```kdl
job "pm3-update" {
    run "pm3 update --yes"
    schedule "0 4 * * 0"        // Sundays at 04:00
}
```

The installer runs in a systemd unit of its own (`pm3-update-TIME-PID`), so the restart of the pm3 services does not cut it off halfway; the job's own run ends with that restart and shows as cancelled. The installer's output is in the journal: `journalctl -u 'pm3-update-*'`; `pm3 update` prints it when it is still there to see the end. A job of another account cannot use `sudo` (its service has `NoNewPrivileges`); put `pm3 update --yes` in root's crontab instead. Run as root, it refreshes the service of the one account that has pm3.

## With the installer

`pm3 update` arrived in 0.7; to get from 0.6 to 0.7, and whenever you prefer, run the installer again for an account that already has PM3:

```sh
sudo sh /opt/pm3/current/install.sh --yes --user ubuntu
```

Or fetch the latest installer from this site:

```sh
curl -fsSL https://pm3.stegailo.com/install.sh | sudo sh -s -- --yes
```

To install a specific release, pass its tag:

```sh
sudo sh install.sh --yes --user ubuntu --version vX.Y.Z
```

## What happens during an update

1. The installer downloads the release and checks it in a staging directory before touching anything that is running.
2. Because the binaries in `/opt/pm3/current` are shared by every account, it **saves and restarts every active PM3 service** on the host, plus the selected user's service. Expect a brief interruption for the apps of those accounts.
3. If a service fails its readiness check, the installer switches back to the previous binaries, restores the previous service definition and restarts the services that were running before.

Other accounts' settings, homes and data are left as they are. Running the installer twice at the same time is refused.

> The rollback restores binaries, not data. Older releases remain in `/opt/pm3/releases` if you need to recover manually.

## After updating

Check that your daemon came back up:

```sh
systemctl status pm3-ubuntu
pm3 list
```

## Updating from 0.6 to 0.7

Back up `~/.pm3` first. 0.7 rewrites its files in a form 0.6 cannot read, so the only way back to 0.6 is to restore that copy:

```sh
cp -a ~/.pm3 ~/pm3-backup-0.6
```

Then run the installer as above. What changes:

- **Every file of pm3 is KDL.** The daemon writes `~/.pm3/daemon.kdl` and removes `config.proc`. A `~/.pm3/pm3.env` is moved into [`~/.pm3/pm3.kdl`](/docs/configuration/pm3-env/#from-pm3env) once, the first time the daemon starts.
- **Saved definitions** in `~/.pm3/configs` written by 0.3 to 0.6.1 are read as they are, and the daemon rewrites each one in the current form when it loads it: `run "/usr/bin/node" "server.js"` instead of `exec` and `args`, `kill-timeout "5s"` instead of `kill-timeout-ms 5000`, no `format=`. The daemon log lists each file it rewrote. See [Save and revive](/docs/process-management/save-and-revive/#the-saved-files).
- **Project files** with `format=` blocks keep working. The first `pm3 up` brings the project up as before, then rewrites `infra.pm3.kdl` in the short current form, with only the settings that differ from the defaults, and keeps the old file as `infra.pm3.kdl.old`. Commit the new file. See [Files of older releases](/docs/process-management/projects/#files-of-older-releases).
- **`pm3 apply` is now `pm3 up`.** The old name still works.
- **`pm3 reload`** used to be another name for `pm3 restart`. It now restarts one process or instance at a time and waits for each to be ready. See [Clusters](/docs/process-management/clusters/#reload-one-at-a-time).
- **`pm3 ls`** shows a tree of projects. `pm3 ls --flat` shows the table of 0.6. `pm3 ls --json` now prints an object with `projects` and `entities`; scripts that read the array of 0.6 should use `pm3 ls --flat --json`. See [Listing processes](/docs/process-management/list/#json-output).
- **`pm3 start --port`** is pm3's own option now, for the `PORT` of the process, but only before the program: after the program it goes to the program, as before. `-i`/`--instances` starts a cluster.
- **Definitions of 0.1 and 0.2** (`NAME.proc`, `NAME.json`) are no longer read. 0.6.1 converted them; if one is still there, `pm3 check` and the daemon log say so. A server still on 0.1 updates through 0.6.1 first; see [below](#updating-from-01).

`pm3 check` shows the state of each saved file without the daemon.

## Updating from 0.5 to 0.6

These notes are about the update to 0.6. Going from 0.5 straight to 0.7 works too: 0.7 reads the files of 0.5; see [above](#updating-from-06-to-07).

Run the installer again, as above. It also writes a new systemd unit, so that at shutdown each process gets its own kill timeout instead of a fixed 10 seconds. See [systemd and multiple users](/docs/configuration/systemd/#managing-the-service).

Saved process files keep working: `format=3` (0.5) and `format=2` (0.4) files are read as they are, with the new settings off. The next `pm3 save` or `pm3 apply` of 0.6 writes them as `format=4`, with every new line. pm3 0.5 cannot read `format=4`, so after a save or an apply you cannot go back to 0.5 with those files; copy `~/.pm3/configs` first if you may want to.

An `infra.pm3.kdl` with `format=3` blocks still applies. With 0.7, `pm3 up` rewrites it in the current form.

CPU and memory now count the whole process tree, so an app started through `npm start` or a shell script shows more than before: what it really uses.

The wire protocol has not changed: a 0.6 CLI works with a 0.5 daemon for the commands both know. `pm3 reset` sent to a 0.5 daemon asks you to restart the daemon.

## Updating from 0.4 to 0.5

Saved process files keep working: `format=2` files are read as they are. The next `pm3 save` or `pm3 apply` of 0.5 writes them as `format=3`, with two more settings that say which [infra file](/docs/process-management/infra-file/) a process belongs to. pm3 0.4 cannot read `format=3`, so copy `~/.pm3/configs` first if you may want to go back.

Two restarts of the same process at the same time used to be able to leave two copies of it running. They now happen one after the other.

## Updating from 0.3 to 0.4

Saved process files keep working. Files written by 0.3 have no `format=` on the `process` line and may leave out `args` and `max-log-size-mb`; the daemon loads them with the old defaults for those two and rewrites them. Run `pm3 check` to see the state of each file. See [Save and revive](/docs/process-management/save-and-revive/#older-saved-files).

`pm3 start` keeps accepting its options before or after the program. Flags it does not know go to the program, and everything after `--` goes to the program unchanged — the way to pass the program a flag pm3 also has: `pm3 start app.js --name api -- --name x`.

The CLI and the daemon must be the same version. The installer updates both; until the daemon has restarted, an older daemon is reported with a hint to restart it.

## Updating from 0.1

pm3 0.1 ran as a per-user systemd *user* unit. The installer of 0.7 does not move it and stops with `this server runs pm3 0.1; update it with the 0.6.1 installer first …`. Update in two steps:

1. Run the installer of 0.6.1 itself; the installer of 0.7 stops even with `--version v0.6.1`:

   ```sh
   curl -fsSL https://raw.githubusercontent.com/StegailoDev/pm3/v0.6.1/install.sh | sudo sh -s -- --yes --version v0.6.1
   ```

   It saves the running processes and moves them to `pm3-USER.service` with the same `~/.pm3`, and its daemon converts the `.proc` files of 0.1 into `.kdl`.
2. Check with `pm3 list` that everything runs, then run the current installer as above.
