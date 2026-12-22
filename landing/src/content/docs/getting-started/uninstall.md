---
title: Uninstall
description: Remove a user's PM3 service, and optionally PM3 itself.
order: 4
---

# Uninstall

## Remove one account's service

```sh
sudo sh /opt/pm3/current/install.sh --yes --user ubuntu --uninstall
```

This stops and disables `pm3-ubuntu.service` and deletes its unit file. Processes managed by that daemon are stopped with it.

It deliberately **keeps**:

- the account's `~/.pm3` directory — saved processes, logs and settings;
- the shared binaries in `/opt/pm3` and `/usr/local/bin/pm3`, which other accounts may still use.

## Remove PM3 completely

After uninstalling the service for every account that uses PM3, you can delete the shared files by hand. List the remaining services first:

```sh
systemctl list-units --all 'pm3-*.service'
```

If none are left:

```sh
sudo rm -rf /opt/pm3
sudo rm -f /usr/local/bin/pm3
```

To also delete an account's processes, logs and settings, remove its `.pm3` directory, for example `rm -rf ~/.pm3` as that user. This cannot be undone.
