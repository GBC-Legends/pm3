---
title: Updating
description: Update PM3 to the latest or a specific release.
order: 4
---

# Updating

Updating uses the same installer. Run it again for an account that already has PM3:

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

## Updating from 0.3 to 0.4

Saved process files keep working. Files written by 0.3 have no `format=` on the `process` line and may leave out `args` and `max-log-size-mb`; the daemon loads them with the old defaults for those two and rewrites them as `format=2` files, in which every setting is required. Run `pm3 check` to see the state of each file. See [Save and revive](/docs/process-management/save-and-revive/#older-saved-files).

`pm3 start` keeps accepting its options before or after the program. Flags it does not know go to the program, and everything after `--` goes to the program unchanged — the way to pass the program a flag pm3 also has: `pm3 start app.js --name api -- --name x`.

The CLI and the daemon must be the same version. The installer updates both; until the daemon has restarted, an older daemon is reported with a hint to restart it.
