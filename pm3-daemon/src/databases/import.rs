//! `pm3 db import DB --from URL | --from-file FILE`: data from another
//! database or a dump file, into a database pm3 runs (its first database,
//! or `--database`). What is there is replaced where the dump says so
//! (`--clean` of postgres, `DROP TABLE` of mysqldump).
//!
//! - postgres: `postgres://…` is read with pm3's `pg_dump -Fc`; files: plain
//!   SQL (psql) or a custom/tar dump (pg_restore);
//! - mysql, mariadb: `mysql://user:pass@host:port/db` with pm3's dump tool;
//!   files: SQL;
//! - sqlite: a database file or SQL; valkey: an `.rdb` file (the caller
//!   stops the server around it);
//! - mongodb: `mongodb://…/db` with pm3's `mongodump`; files: an archive of
//!   mongodump, or a tar of its directory; the collections go into the
//!   target database whatever database they came from.
//!
//! `.gz` and `.zst` files are unpacked first.

use super::{Runtime, app_databases, app_role, mongodb, mysql};
use anyhow::{Context, anyhow, bail};
use pm3_common::database::Engine;
use std::io::Read;
use std::path::{Path, PathBuf};

/// A readable copy of `file` in `dir` when it is compressed.
fn plain(file: &Path, dir: &Path) -> anyhow::Result<(PathBuf, bool)> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let input = std::fs::File::open(file).with_context(|| file.display().to_string())?;
    let reader: Box<dyn Read> = if name.ends_with(".zst") {
        Box::new(zstd::stream::read::Decoder::new(input)?)
    } else if name.ends_with(".gz") {
        Box::new(flate2::read::GzDecoder::new(input))
    } else {
        return Ok((file.to_path_buf(), false));
    };
    let dest = dir.join(format!(".import-{}", std::process::id()));
    let mut out = std::fs::File::create(&dest)?;
    let mut reader = reader;
    std::io::copy(&mut reader, &mut out)?;
    Ok((dest, true))
}

/// What kind of file: `sql`, `pgdump` (custom), `tar`, `sqlite`, `rdb`,
/// `mongoarchive`.
fn sniff(file: &Path) -> anyhow::Result<&'static str> {
    let mut head = [0u8; 512];
    let n = std::fs::File::open(file)?.read(&mut head)?;
    let h = &head[..n];
    let tar = h.len() >= 262 && &h[257..262] == b"ustar";
    Ok(if h.starts_with(b"PGDMP") {
        "pgdump"
    } else if tar {
        "tar"
    } else if h.starts_with(&[0x6d, 0xe2, 0x99, 0x81]) {
        "mongoarchive"
    } else if h.starts_with(b"SQLite format 3\0") {
        "sqlite"
    } else if h.starts_with(b"REDIS") {
        "rdb"
    } else {
        "sql"
    })
}

async fn run(mut cmd: tokio::process::Command, what: &str) -> anyhow::Result<()> {
    cmd.stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let o = cmd.output().await.with_context(|| what.to_string())?;
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        // The last lines say what went wrong.
        let tail: Vec<&str> = err.lines().rev().take(6).collect();
        bail!(
            "{what}: {}",
            tail.into_iter().rev().collect::<Vec<_>>().join("; ")
        );
    }
    Ok(())
}

fn target_db(rt: &Runtime, database: Option<&str>) -> anyhow::Result<String> {
    let all = app_databases(&rt.settings, &rt.project);
    match database {
        None => Ok(all[0].clone()),
        Some(d) if all.iter().any(|a| a == d) => Ok(d.to_string()),
        Some(d) => bail!(
            "{} has no database {d}; it has: {}",
            rt.name,
            all.join(", ")
        ),
    }
}

/// Imports from a URL (`url`) or a file (`file`); what was done.
pub async fn import(
    rt: &Runtime,
    url: Option<&str>,
    file: Option<&Path>,
    database: Option<&str>,
) -> anyhow::Result<String> {
    let work = rt.state.join("backups");
    std::fs::create_dir_all(&work)?;
    let db = target_db(rt, database)?;
    if let Some(url) = url {
        return from_url(rt, url, &db, &work).await;
    }
    let file = file.ok_or_else(|| anyhow!("--from or --from-file"))?;
    if !file.is_file() {
        bail!("{} is not a file", file.display());
    }
    let size = std::fs::metadata(file)?.len();
    crate::disk::ensure_room(&work, size.saturating_mul(3), "the import")?;
    let (path, temp) = plain(file, &work)?;
    let r = from_file(rt, &path, &db, &work).await;
    if temp {
        let _ = std::fs::remove_file(&path);
    }
    let into = match rt.engine {
        Engine::Sqlite | Engine::Valkey => rt.name.clone(),
        _ => db,
    };
    r.map(|kind| format!("imported {} ({kind}) into {into}", file.display()))
}

async fn from_file(
    rt: &Runtime,
    path: &Path,
    db: &str,
    work: &Path,
) -> anyhow::Result<&'static str> {
    let kind = sniff(path)?;
    match (rt.engine, kind) {
        // A pg_dump custom file, or its tar format.
        (Engine::Postgres, "pgdump" | "tar") => {
            let mut c = rt.tool("pg_restore")?;
            c.args(["--clean", "--if-exists", "--no-owner", "--no-acl", "--role"])
                .arg(app_role(&rt.project))
                .args(["-d", db])
                .arg("-h")
                .arg(rt.run_dir())
                .args(["-p", &rt.port.unwrap_or(5432).to_string()])
                .args(["-U", &rt.owner.name])
                .stdin(std::fs::File::open(path)?);
            run(c, "pg_restore").await?;
        }
        (Engine::Postgres, "sql") => {
            let mut c = rt.tool("psql")?;
            c.args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", db])
                .arg("-h")
                .arg(rt.run_dir())
                .args(["-p", &rt.port.unwrap_or(5432).to_string()])
                .args(["-U", &rt.owner.name])
                .stdin(std::fs::File::open(path)?);
            run(c, "psql").await?;
            // What the import made belongs to the server's owner; the
            // application's role gets it, as with pg_restore --role.
            let mut c = rt.tool("psql")?;
            c.args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", db, "-c"])
                .arg(give_to_app(&app_role(&rt.project)))
                .arg("-h")
                .arg(rt.run_dir())
                .args(["-p", &rt.port.unwrap_or(5432).to_string()])
                .args(["-U", &rt.owner.name]);
            run(c, "giving the imported tables to the application").await?;
        }
        (Engine::Mysql | Engine::Mariadb, "sql") => {
            let mut c = rt.tool(mysql::tools(rt.engine).client)?;
            c.arg(format!(
                "--defaults-file={}",
                mysql::client_file(rt).display()
            ))
            .arg(db)
            .stdin(std::fs::File::open(path)?);
            run(c, mysql::tools(rt.engine).client).await?;
        }
        (Engine::Sqlite, "sqlite") => {
            let tmp = rt.data.with_extension("importing");
            std::fs::copy(path, &tmp)?;
            std::fs::rename(&tmp, &rt.data)?;
            for side in ["-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{side}", rt.data.display()));
            }
        }
        (Engine::Sqlite, "sql") => {
            let mut c = rt.tool("sqlite3")?;
            c.arg(&rt.data).stdin(std::fs::File::open(path)?);
            run(c, "sqlite3").await?;
        }
        (Engine::Valkey, "rdb") => {
            let dest = rt.data.join("dump.rdb");
            std::fs::copy(path, &dest)?;
            #[cfg(unix)]
            if rt.owner.switch {
                std::os::unix::fs::chown(&dest, Some(rt.owner.uid), Some(rt.owner.gid))?;
            }
        }
        (Engine::Mongodb, "mongoarchive") => {
            let mut c = mongorestore_into(rt, db)?;
            c.arg("--archive").stdin(std::fs::File::open(path)?);
            run(c, "mongorestore").await?;
        }
        (Engine::Mongodb, "tar") => {
            let d = work.join(format!(".import-{}.dir", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            let (p2, d2) = (path.to_path_buf(), d.clone());
            let unpacked = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
                tar::Archive::new(std::fs::File::open(&p2)?).unpack(&d2)?;
                Ok(())
            })
            .await?;
            let r = async {
                unpacked?;
                #[cfg(unix)]
                if rt.owner.switch {
                    // mongorestore runs as the database's account.
                    chown_all(&d, rt.owner.uid, rt.owner.gid)?;
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(work, std::fs::Permissions::from_mode(0o711))?;
                }
                let mut c = mongorestore_into(rt, db)?;
                c.arg(format!("--dir={}", d.display()));
                run(c, "mongorestore").await
            }
            .await;
            let _ = std::fs::remove_dir_all(&d);
            r?;
        }
        (e, k) => bail!(
            "{e} cannot import this file (it looks like {})",
            match k {
                "pgdump" => "a postgres dump",
                "tar" => "a tar archive",
                "mongoarchive" => "a mongodump archive",
                "sqlite" => "a sqlite database",
                "rdb" => "a valkey/redis rdb",
                _ => "SQL",
            }
        ),
    }
    let _ = work;
    Ok(kind)
}

async fn from_url(rt: &Runtime, url: &str, db: &str, work: &Path) -> anyhow::Result<String> {
    let shown = redact(url);
    match rt.engine {
        Engine::Postgres if url.starts_with("postgres://") || url.starts_with("postgresql://") => {
            let dump = work.join(format!(".import-{}.dump", std::process::id()));
            let pg_dump = rt
                .build
                .as_ref()
                .ok_or_else(|| anyhow!("no engine build"))?
                .tool("pg_dump");
            // The URL goes in the environment, not in the process list.
            let mut sh = tokio::process::Command::new("/bin/sh");
            sh.arg("-c")
                .arg(format!(
                    "exec '{}' -Fc --no-owner --no-acl -f '{}' -d \"$PM3_IMPORT_URL\"",
                    pg_dump.display(),
                    dump.display()
                ))
                .env_clear()
                .envs(&rt.env)
                .env("PM3_IMPORT_URL", url)
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true);
            let r = run(sh, &format!("pg_dump {shown}")).await;
            let r = match r {
                Ok(()) => {
                    #[cfg(unix)]
                    if rt.owner.switch {
                        std::os::unix::fs::chown(&dump, Some(rt.owner.uid), Some(rt.owner.gid))?;
                    }
                    from_file(rt, &dump, db, work).await.map(|_| ())
                }
                Err(e) => Err(e),
            };
            let _ = std::fs::remove_file(&dump);
            r?;
        }
        Engine::Mysql | Engine::Mariadb
            if url.starts_with("mysql://") || url.starts_with("mariadb://") =>
        {
            let u = parse_url(url)?;
            let source_db =
                u.db.clone()
                    .ok_or_else(|| anyhow!("{shown} names no database"))?;
            let dump = work.join(format!(".import-{}.sql", std::process::id()));
            let mut c = rt.tool(mysql::tools(rt.engine).dump)?;
            c.args(["-h", &u.host, "-P", &u.port.unwrap_or(3306).to_string()])
                .args(["-u", &u.user])
                .args([
                    "--single-transaction",
                    "--routines",
                    "--triggers",
                    "--events",
                    "--no-tablespaces",
                ]);
            if rt.engine == Engine::Mysql {
                // A dump of a GTID server would otherwise set gtid_purged here.
                c.arg("--set-gtid-purged=OFF");
            }
            c.arg(&source_db).stdout(std::fs::File::create(&dump)?);
            if let Some(p) = &u.password {
                c.env("MYSQL_PWD", p);
            }
            let r = match run(c, &format!("dump of {shown}")).await {
                Ok(()) => from_file(rt, &dump, db, work).await.map(|_| ()),
                Err(e) => Err(e),
            };
            let _ = std::fs::remove_file(&dump);
            r?;
        }
        Engine::Mongodb if url.starts_with("mongodb://") || url.starts_with("mongodb+srv://") => {
            let source_db = parse_url(url)?
                .db
                .ok_or_else(|| anyhow!("{shown} names no database: mongodb://…/DB"))?;
            let id = std::process::id();
            let conf = work.join(format!(".import-{id}.yaml"));
            let dump = work.join(format!(".import-{id}.archive"));
            // The address (and its password) in a file of the daemon's, not
            // in the process list; the daemon's account runs the dump.
            crate::engines::lock::write_private(
                &conf,
                format!("uri: {}\n", serde_json::to_string(url).unwrap_or_default()).as_bytes(),
            )?;
            let build = rt
                .build
                .as_ref()
                .ok_or_else(|| anyhow!("no engine build"))?;
            let mut c = tokio::process::Command::new(build.tool("mongodump"));
            c.arg(format!("--config={}", conf.display()))
                .arg(format!("--db={source_db}"))
                .arg(format!("--archive={}", dump.display()))
                .arg("--quiet")
                .env_clear()
                .envs(&rt.env)
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true);
            let r = match run(c, &format!("mongodump {shown}")).await {
                Ok(()) => from_file(rt, &dump, db, work).await.map(|_| ()),
                Err(e) => Err(e),
            };
            let _ = std::fs::remove_file(&conf);
            let _ = std::fs::remove_file(&dump);
            r?;
        }
        e => bail!(
            "{e} cannot import from {shown}; give a file instead: pm3 db import {} --from-file FILE",
            rt.name
        ),
    }
    Ok(format!("imported {shown} into {db}"))
}

/// `mongorestore` as pm3, every collection of the dump into database `db`
/// (replaced where it is there), the server's own databases left out.
fn mongorestore_into(rt: &Runtime, db: &str) -> anyhow::Result<tokio::process::Command> {
    let mut c = rt.tool("mongorestore")?;
    c.arg(format!("--config={}", mongodb::tools_file(rt).display()))
        .args([
            "--drop",
            "--quiet",
            "--nsExclude=admin.*",
            "--nsExclude=config.*",
            "--nsExclude=local.*",
            "--nsFrom=$db$.$collection$",
        ])
        .arg(format!("--nsTo={db}.$collection$"));
    Ok(c)
}

#[cfg(unix)]
fn chown_all(dir: &Path, uid: u32, gid: u32) -> anyhow::Result<()> {
    std::os::unix::fs::chown(dir, Some(uid), Some(gid))?;
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            chown_all(&p, uid, gid)?;
        } else {
            std::os::unix::fs::chown(&p, Some(uid), Some(gid))?;
        }
    }
    Ok(())
}

/// SQL that gives the relations and schemas the current user owns (outside
/// the system's) to `role`. Sequences of a column follow their table.
fn give_to_app(role: &str) -> String {
    let role = role.replace('"', "\"\"");
    format!(
        r#"DO $pm3$
DECLARE r record;
BEGIN
  FOR r IN SELECT n.nspname AS s FROM pg_namespace n
    WHERE pg_get_userbyid(n.nspowner) = current_user
      AND n.nspname NOT IN ('public', 'information_schema') AND n.nspname NOT LIKE 'pg\_%'
  LOOP EXECUTE format('ALTER SCHEMA %I OWNER TO "{role}"', r.s); END LOOP;
  FOR r IN SELECT c.relkind AS k, n.nspname AS s, c.relname AS t FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE pg_get_userbyid(c.relowner) = current_user
      AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg\_toast%'
      AND c.relkind IN ('r', 'p', 'v', 'm', 'f', 'S')
    ORDER BY c.relkind = 'S'
  LOOP
    BEGIN
      EXECUTE format('ALTER %s %I.%I OWNER TO "{role}"',
        CASE r.k WHEN 'v' THEN 'VIEW' WHEN 'm' THEN 'MATERIALIZED VIEW'
          WHEN 'f' THEN 'FOREIGN TABLE' WHEN 'S' THEN 'SEQUENCE' ELSE 'TABLE' END, r.s, r.t);
    EXCEPTION WHEN feature_not_supported OR object_not_in_prerequisite_state THEN NULL;
    END;
  END LOOP;
END $pm3$"#
    )
}

/// The URL without its password.
pub fn redact(url: &str) -> String {
    match (url.find("://"), url.rfind('@')) {
        (Some(s), Some(at)) if at > s => {
            let creds = &url[s + 3..at];
            match creds.split_once(':') {
                Some((user, _)) => format!("{}{user}:***{}", &url[..s + 3], &url[at..]),
                None => url.to_string(),
            }
        }
        _ => url.to_string(),
    }
}

struct DbUrl {
    user: String,
    password: Option<String>,
    host: String,
    port: Option<u16>,
    db: Option<String>,
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_url(url: &str) -> anyhow::Result<DbUrl> {
    let rest = url
        .split_once("://")
        .map(|(_, r)| r)
        .ok_or_else(|| anyhow!("not a URL"))?;
    let (auth, hostpart) = rest.rsplit_once('@').unwrap_or(("", rest));
    let (user, password) = match auth.split_once(':') {
        Some((u, p)) => (decode(u), Some(decode(p))),
        None => (decode(auth), None),
    };
    let (hostport, db) = match hostpart.split_once('/') {
        Some((h, d)) => (h, Some(d.split('?').next().unwrap_or(d).to_string())),
        None => (hostpart, None),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() => (h.to_string(), p.parse().ok()),
        _ => (hostport.to_string(), None),
    };
    Ok(DbUrl {
        user: if user.is_empty() { "root".into() } else { user },
        password,
        host: if host.is_empty() {
            "127.0.0.1".into()
        } else {
            host
        },
        port,
        db: db.filter(|d| !d.is_empty()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let u = parse_url("mysql://app:p%40ss@db.example.com:3307/shop?x=1").unwrap();
        assert_eq!(
            (
                u.user.as_str(),
                u.password.as_deref(),
                u.host.as_str(),
                u.port,
                u.db.as_deref()
            ),
            (
                "app",
                Some("p@ss"),
                "db.example.com",
                Some(3307),
                Some("shop")
            )
        );
        assert_eq!(
            redact("postgres://u:secret@h:5432/d"),
            "postgres://u:***@h:5432/d"
        );
        assert_eq!(redact("postgres://h/d"), "postgres://h/d");
    }
}
