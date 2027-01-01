---
title: Backups
description: Backups of a database on a schedule, kept here and sent to a directory, S3, SSH or dsync, encrypted if you want; restore, import from another database, and the backup log.
order: 2
---

# Backups

A database has no backups until it has a `backup` block. One line is enough:

```kdl
database "db" {
    engine "postgres 18"
    backup "0 3 * * *"
}
```

That makes a backup every night at 03:00 in the engine's own format, packed with zstd, and keeps the last 7 next to the database. `pm3 ls` shows the block under the database with its last run and the next one.

```sh
pm3 db backup db              # one now
pm3 db backups db             # when, how big, where they went
pm3 db restore db             # the newest, after a question
pm3 logs db --backup          # what each run did
```

## A block

```kdl
database "db" {
    engine "postgres 18"
    backup {
        schedule "0 3 * * *"
        keep {
            daily 7
            weekly 4
            monthly 6
        }
        to "s3://backups/shop" region="eu-central-1" access-key-env="S3_KEY" secret-key-env="S3_SECRET"
        to "/mnt/nas/shop"
        keep-local 2
        encrypt-env "BACKUP_KEY"
    }
    backup "hourly" {
        schedule "0 * * * *"
        format "sql"
        keep 24
    }
}
```

A database may have several blocks; a block other than the first has a name (`backup:hourly` in `pm3 ls`).

| Setting | Default | Meaning |
| --- | --- | --- |
| `schedule` | required | Cron fields or `@daily`, as for [jobs](/docs/process-management/jobs/#schedules). |
| `timezone` | the server's | The time zone of the schedule. |
| `format` | the engine's first | postgres `custom`, `sql`, `tar`, `directory`; mysql and mariadb `sql`; valkey `rdb`; mongodb `archive` (a `mongodump --archive` per database), `bson` (its directory of `.bson` files, as a tar); sqlite `db`, `sql`. |
| `compress` | `"zstd"` | `"zstd"`, `"zstd:19"`, `"gzip"`, `"gzip:9"` or `"none"`. |
| `keep` | `7` | How many to keep, or a block of `daily`, `weekly`, `monthly`. |
| `to` | none | Where copies go; may be given more than once. See [Where copies go](#where-copies-go). |
| `keep-local` | as `keep` | How many to keep on this server when `to` has them. |
| `encrypt-env` | none | Encrypt each file with the key in this variable, see [Encryption](#encryption). |
| `before`, `after` | none | Commands run before and after each backup, see [Hooks](#hooks). |
| `run`, `restore` | none | Your own backup and restore commands, see [Your own commands](#your-own-commands). |
| `timeout` | `"1h"` | A backup that takes longer fails. |
| `jobs` | none | Parallel workers of `pg_dump` for the `directory` format. |

A scheduled backup that fails is tried again after 1, 5 and 30 minutes, unless the schedule comes first. A failed backup is a notice in `pm3 ls` and an [alert](/docs/monitoring/alerts/).

## Where copies go

| `to` | Properties |
| --- | --- |
| `"/mnt/nas/shop"` | a directory of this server |
| `"s3://bucket/path"` | `region=`, `endpoint=` (MinIO, R2, …), `access-key-env=`, `secret-key-env=` |
| `"ssh://user@host/path"` | `identity=` (a key file) |
| `"dsync://host/path"` | `token-env=`, `remote-dsync=` |

Each `to` may have its own `keep=`. Keys and tokens are always names of variables, read from `~/.pm3/.env`; values never appear in the file, in `pm3 describe` or in the logs.

## Encryption

```kdl
backup {
    schedule "0 3 * * *"
    to "s3://backups/shop" access-key-env="S3_KEY" secret-key-env="S3_SECRET"
    encrypt-env "BACKUP_KEY"
}
```

With `encrypt-env`, each file is sealed with ChaCha20-Poly1305 before it leaves the server and ends in `.enc`. The key comes from that variable in `~/.pm3/.env`. Keep a copy of the key somewhere else: without it the backups cannot be read, by pm3 or anyone.

## Hooks

`before` runs before each backup and `after` after it, as the database's user, in the project's directory:

```kdl
backup {
    schedule "0 3 * * *"
    before "./maintenance.sh on"
    after "./notify.sh {status} {file}"
}
```

`{file}` is the backup's file and `{status}` is `ok` or `failed`. The same are in `PM3_BACKUP_FILE`, `PM3_BACKUP_STATUS`, `PM3_BACKUP_DIR` and `PM3_BACKUP_NAME`, together with the database's variables. A `before` that fails stops the backup. The output of both goes to the backup log.

## Your own commands

For a tool pm3 does not know, `run` makes the backup and `restore` puts it back:

```kdl
backup {
    schedule "0 3 * * *"
    run "pgbackrest --stanza=shop backup > {file}"
    restore "pgbackrest --stanza=shop restore < {file}"
}
```

pm3 still keeps, packs, encrypts, sends and logs what `{file}` holds.

## Restore

```sh
pm3 db backups db                      # the list, with ids
pm3 db restore db 20261229T030000Z     # one of them
pm3 db restore db --from s3            # when the copy here is gone: take it from a `to`
```

Restore stops the apps that use the database, makes a safety backup of what is there now, restores, and starts the apps again. It asks first; `--yes` does not.

## Import

Data from another database, or from a dump file:

```sh
pm3 db import db --from "postgres://user@old-server/shop"
pm3 db import db --from-file shop.sql.gz
```

`--from` reads a live postgres, MySQL, MariaDB or MongoDB (`mongodb://user:pass@host/db`) with the engine's own dump tool; the password in the URL is not shown or logged. `--from-file` takes a `pg_dump` file, SQL, an RDB file, an SQLite database, a `mongodump` archive or a tar of a `mongodump` directory, plain, gzip or zstd. MongoDB collections go into the target database (the first one, or `--database`), whatever database they came from. The tables become the app's role's, so the app can change them. Import works like restore: the apps stop, a safety backup is made, the data comes in, the apps start.

## Space

Before a backup pm3 checks that the disk has room for one more like the last. When the disk is at the [`critical`](/docs/monitoring/alerts/#the-disk) level, a block without `to` makes no backup, and a block with `to` removes its local copy once it is sent. At the `free` level, old copies that were sent go first.

## Not yet

`verify` is read, but a backup is not restored aside to check it in this release.
