---
title: Save and revive
description: Persist your process list and restore it at boot or on demand.
order: 5
---

# Save and revive

## Save

```sh
pm3 save
```

`pm3 save` writes the definition of every process — name, command, arguments, working directory, log size limit and whether it is running — to `~/.pm3/configs/`. The previous snapshot is kept in `~/.pm3/configs.old/`. `pm3 dump` is an alias.

Run it whenever you have started, deleted or stopped processes and want the change to persist.

## Restore at boot

The systemd service the installer creates sets `PM3_RESTORE=1`, so the daemon restores the saved list whenever the service starts — at boot, and after `systemctl restart pm3-USER`.

Processes that were **stopped** when you saved stay stopped after a restore.

## Revive manually

```sh
pm3 revive
```

`pm3 revive` replaces the daemon's current list with the saved one: it stops the processes that are running now, then starts the saved processes. `pm3 resurrect` is an alias.

Use it to roll back after experimenting, or after starting a daemon by hand without `PM3_RESTORE=1`.

> `pm3 revive` discards unsaved changes to the process list. Run `pm3 save` first if you want to keep them.
