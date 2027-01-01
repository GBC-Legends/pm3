---
title: Running databases
description: Postgres, MySQL, MariaDB, Valkey, MongoDB and SQLite in the project file. pm3 installs the engine, runs it as its own user on loopback, and gives the apps that use it DATABASE_URL.
order: 1
---

# Running databases

A `database` block in the [project file](/docs/process-management/projects/) is a database pm3 installs, starts, watches, backs up and updates. The apps that `uses` it get its address in their variables and start after it is ready.

```kdl
project "shop"

database "db" {
    engine "postgres 18"
    backup "0 3 * * *"
}

database "cache" {
    engine "valkey 9"
}

process "api" {
    run "node server.js"
    uses "db" "cache"
}
```

```sh
pm3 up                 # installs postgres 18 and valkey 9, starts them, then the api
pm3 db url db          # the address, the password hidden
pm3 db shell db        # psql as the application
pm3 describe db        # build, data, who uses it, backups, updates
```

No Docker: the engine is an official build of the vendor, unpacked into a store that every database of the server shares. The database listens on `127.0.0.1` and `::1` only. Under a root daemon it runs as an OS user of its own, `pm3-shop-db`; under the daemon of another user it runs as that user.

Databases run on Linux; Windows gets them after its own release (0.8.3).

## Engines

| Engine | Default | Where the build comes from |
| --- | --- | --- |
| `"postgres 18"` | 18 | PGDG packages (apt.postgresql.org), SHA-256 from the repository's `Release` index |
| `"mysql 8.4"` | 8.4 | dev.mysql.com, MD5 and SHA-256 of the vendor |
| `"mariadb 11.8"` | 11.8 | archive.mariadb.org, `sha256sums.txt` |
| `"valkey 9"` | 9 | download.valkey.io |
| `"mongodb 8"` | 8.0 | fastdl.mongodb.org, SHA-256 from MongoDB's release index, see [MongoDB](#mongodb) |
| `"sqlite"` | 3 | Debian package of the `sqlite3` tool; the database is a file |

How the version is read:

- **`"postgres 18"`** follows the newest stable 18.x: the [`update`](/docs/databases/updates/) schedule installs new minor releases.
- **`"postgres 18.1"`** stays on 18.1; a newer 18.x is only announced.
- **`"postgres 19beta2"`** is a pre-release, taken only when written in full, and stays as it is.
- **`"mysql 8"`** is an error: MySQL and MariaDB versions have two parts, `"8.4"`.
- **`"mongodb 8"`** is `"mongodb 8.0"`: a MongoDB series has two parts too, and the first number names the `.0` series; `"mongodb 8.2"` is another series.

Another major version in the file does not move the data. The database goes on with the version its data has, `pm3 ls` says what to run, and [`pm3 db upgrade`](/docs/databases/updates/#another-major-version) moves it.

## What the apps get

An entity with `uses "db"` gets these variables, starts after the database is ready, and is restarted when its password changes:

| Engine | Variables |
| --- | --- |
| postgres | `DATABASE_URL`, `PGHOST`, `PGPORT`, `PGUSER`, `PGPASSWORD`, `PGDATABASE` |
| mysql, mariadb | `DATABASE_URL`, `MYSQL_HOST`, `MYSQL_PORT`, `MYSQL_USER`, `MYSQL_PASSWORD`, `MYSQL_DATABASE` |
| valkey | `REDIS_URL`, `VALKEY_URL` |
| mongodb | `MONGODB_URI`, `DATABASE_URL` |
| sqlite | `DATABASE_URL`, `SQLITE_PATH` |

`uses "analytics" env="ANALYTICS_URL"` names the main variable for one database, so an app can use two of the same engine. A variable the project's `.env` sets wins, and `pm3 describe` says so.

The app connects as a role of the project (`shop`), which owns its databases. The password is made by pm3 and kept in the database's state directory, or read from the project's env file with `password-env "DB_PASSWORD"`. `pm3 db rotate db` makes a new one and restarts the apps that use it one at a time.

## Settings

| Setting | Default | Meaning |
| --- | --- | --- |
| `engine` | required | The engine and version, see [Engines](#engines). |
| `file` | required for sqlite | The SQLite file, relative to the project file. |
| `databases` | the entity's name | The databases made in it: `databases "shop" "shop_test"`. |
| `port` | the engine's, or the next free one | Its port. |
| `data` | `BASE/data/PROJECT/NAME`, see [Where things are](#where-things-are) | Where its data lives. |
| `memory` | 128M (postgres, valkey), 256M (mysql, mariadb, mongodb) | The memory the engine is tuned for: shared buffers, buffer pool, maxmemory, the WiredTiger cache (at least 0.25 GB). |
| `extensions` | none | Postgres extensions from PGDG packages: `extensions "vector" "postgis" "pg_cron"`. |
| `extension` | none | An extension of your own: `extension "x" from="URL" sha256="…"`. |
| `password-env` | none | A variable of the project's env file with the password. |
| `auth` | `#true` | `#false`: no password. |
| `listen` | loopback | More addresses to listen on, see [Outside access](#outside-access). |
| `tls` | none | `tls "self-signed"`, or a block with `cert` and `key`. |
| `allow` | none | Networks that may connect from outside: `allow "10.0.0.0/8"`. |
| `settings` | none | The engine's own parameters, one per line: `max_connections 200`. |
| `update` | Sundays 04:00 | When minor releases are installed, see [Updates](/docs/databases/updates/). |
| `backup` | none | A schedule, or a block, see [Backups](/docs/databases/backups/). |

A database also takes `active`, `kill-timeout`, `max-log-size`, `log-timestamps`, `log-dir`, `depends-on` and `alerts`. `pm3 explain database.settings` and the rest describe each one without the network.

`settings` takes the engine's parameters, but not the ones pm3 owns: the port, the listen addresses, authentication and the data directory are errors there, with the setting that does it.

## Outside access

A database listens on loopback. To let another server in:

```kdl
database "db" {
    engine "postgres 18"
    listen "0.0.0.0"
    allow "10.0.0.0/8"
    tls "self-signed"
}
```

`pm3 check` warns about a database that listens outside without TLS or without a password; it does not stop you.

## MongoDB

```kdl
database "db" {
    engine "mongodb 8"
    databases "shop" "events"
}
```

- **A replica set of one.** pm3 runs `mongod` as the one member of the set `rs0`, so the apps have transactions and change streams. The address ends in `directConnection=true`: the driver talks to this server and does not go looking for others. The oplog is 1 GB.
- **Users.** pm3 makes its own user `pm3` (role `root`, in `admin`) at the first start, through the server's unix socket, which only the database's OS user can open. The app's user is made in the first database, with `readWrite` and `dbAdmin` on each one of `databases`. MongoDB has no empty databases: each appears with its first write.
- **Access control.** `auth` turns on MongoDB's authorization and a key file for the set. `auth #false` starts `mongod` without it: every local user and process may read and change every database. pm3 allows it and `pm3 check` says so.
- **Outside access.** `listen` and `tls` work as for the other engines; `tls` is `preferTLS`, so local clients go on without TLS. `allow` is an error: MongoDB has no filter by address, use the firewall.
- **settings** take `mongod.conf` options by their dotted names: `net.maxIncomingConnections 2000`, `operationProfiling.mode "slowOp"`. The net, security, storage path, log and replication options are pm3's.
- **The system.** The builds are for Debian 12 and 13, Ubuntu 20.04 to 24.04, RHEL 8 to 10, Amazon Linux 2023 and SUSE 15; on another glibc system pm3 takes the newest build its glibc runs, and says so when none does. MongoDB 5.0 and later need AVX on x86_64 and ARMv8.2-A on aarch64: pm3 checks the CPU before the download. There are no Debian builds for aarch64: there pm3 takes Ubuntu's.
- **The tools.** pm3 installs `mongod` with MongoDB's Database Tools (`mongodump`, `mongorestore`) and `mongosh`, from the same hosts. It runs `mongosh` with telemetry off.

### The license

MongoDB Community Server is under the [Server Side Public License](https://www.mongodb.com/legal/licensing/server-side-public-license). pm3 does not ship it: on your server it downloads the build from MongoDB Inc.'s own host, `fastdl.mongodb.org`, checks its SHA-256, and runs it unchanged. Running MongoDB for your own apps is what the license allows; offering MongoDB itself as a service to others brings in its section 13. The Database Tools and `mongosh` are under the Apache License 2.0. The build keeps the license files: MongoDB's at its top, those of the tools and `mongosh` under `licenses/`.

## Commands

| Command | What it does |
| --- | --- |
| `pm3 db url DB [--reveal]` | The address apps use; the password is hidden unless `--reveal`. |
| `pm3 db shell DB` | `psql`, `mysql`, `mariadb`, `valkey-cli`, `mongosh` or `sqlite3`, connected as the app. |
| `pm3 db rotate DB` | A new password; the apps that use it restart one at a time. |
| `pm3 db trust DB` | Accept the changed files of its engine build after you looked at why. |
| `pm3 db backup`, `backups`, `restore`, `import` | See [Backups](/docs/databases/backups/). |
| `pm3 db update`, `upgrade` | See [Updates](/docs/databases/updates/). |
| `pm3 engines ls` | The builds in the store: size, who uses them, where they came from. |
| `pm3 engines gc` | Remove the builds no database uses (also done daily). |
| `pm3 engines repair` | Install again the builds whose files changed. |

`pm3 ls` shows each database with its engine and port, and each backup block under it with its last run and the next one.

## Where things are

| What | Where |
| --- | --- |
| Engine builds | `/var/lib/pm3/engines` |
| Data | `BASE/data/PROJECT/NAME`, or `data` |
| State, configuration, password | `BASE/databases/PROJECT/NAME` |
| Logs | in the state directory: the engine's log, `backups/BLOCK/backup.log`, `update.log`, `upgrade.log` |

`BASE` is `/var/lib/pm3` for the root daemon. The daemon of another user keeps its databases in `~/.pm3` and the builds it installs in `~/.pm3/engines`.
