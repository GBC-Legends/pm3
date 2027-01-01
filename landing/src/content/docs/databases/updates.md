---
title: Updates and upgrades
description: Minor releases of a database's engine on a schedule, with a backup first and a way back; another major version with pm3 db upgrade, the old data kept until you say.
order: 3
---

# Updates and upgrades

## Minor releases

A database whose version follows a major one, `engine "postgres 18"`, gets new 18.x releases on its `update` schedule: Sundays at 04:00 by default.

```kdl
database "db" {
    engine "postgres 18"
    update {
        schedule "0 4 * * 0"
        mode "auto"
        backup #true
    }
}
```

| `mode` | What happens |
| --- | --- |
| `"auto"` | The default for a version that follows. A backup first (when the database has a backup block and `backup` is not `#false`), the new build, a restart, then the database must answer within 2 minutes. If it does not, pm3 starts the old build again and says why. |
| `"notify"` | The default for an exact version such as `"postgres 18.1"`. A notice in `pm3 ls` and an alert that a newer release is out. |
| `"off"` | Nothing. |

`update "off"` is short for a block with `mode "off"`. Each step goes to `update.log` in the database's state directory. Postgres extensions are moved along with `ALTER EXTENSION … UPDATE` at each start.

```sh
pm3 db update db          # is there a newer release?
pm3 db update db --now    # install it now, as auto would
```

Betas and release candidates are never installed by themselves: only when the file names one in full, such as `"postgres 19beta2"`.

## Another major version

Changing `"postgres 17"` to `"postgres 18"` in the file does not touch the data. The database goes on with 17, and `pm3 ls` says what to run:

```
▲ db: the file asks for postgres 18; the data is 17.12
  pm3 db upgrade db --to 18
```

```sh
pm3 db upgrade db --to 18     # move the data
pm3 db upgrade db --finish    # later: drop the copy of the data from before
```

`pm3 db upgrade` checks that the disk has room for a copy of the data, installs the new build, makes a backup (without a backup block it asks, or takes `--yes`), and restarts the database. That start moves the data:

| Engine | How |
| --- | --- |
| postgres | `pg_upgrade` into a new cluster next to the data, with the same page checksums as the old one, which then takes the data's place. Statistics are gathered again in the background. |
| mysql | The new server opens the data in place. |
| mariadb | The same, then `mariadb-upgrade`. |
| valkey | A restart: the new server reads the old data. |
| mongodb | The new server opens the data in place, then pm3 sets `featureCompatibilityVersion` to the new series. MongoDB takes one series at a time, from the one before: 7.0 → 8.0 → 9.0. |

The data from before stays next to it, `…/db.old-17`, until `--finish`. When the new version does not come up, pm3 puts that data back, starts the old version again, and keeps what the new one left at `…/db.failed-18` for a look. Each step goes to `upgrade.log`.

Data never moves to an older major version. With an older version in the file than the data has, the database keeps its version and `pm3 ls` says so.

## The store of builds

Every database of the server shares one store of engine builds, `/var/lib/pm3/engines`. A build is checked when it is installed and at each start; a changed file stops the start until `pm3 db trust DB` or `pm3 engines repair`. `pm3 engines gc`, also run daily, removes builds no database uses. pm3 does not install an engine when the disk is at the `free` level.
