//! Backups of a database (cargo feature `backups`): each `backup` block runs
//! on its schedule while the database runs, or by hand (`pm3 db backup`).
//!
//! A backup is one file per database (postgres) or one file:
//! `<entity>-<block>-<UTC yyyymmddThhmmssZ>[-<database>].<ext>`, written
//! under a temporary name, synced and renamed, mode 0600, in
//! `<state>/backups/`. `backups.jsonl` there records each run. Then each `to`
//! gets the files through dsync, and `keep`/`keep=`/`keep-local` remove
//! the old ones, by the names pm3 gave them.

use super::{Runtime, app_databases, mongodb, mysql, valkey};
use anyhow::{Context, anyhow, bail};
use pm3_common::database::{Backup, Compress, Engine, Keep, Target};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::io::AsyncWriteExt;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRec {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sent {
    pub to: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One run, as `backups.jsonl` keeps it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    /// `20261229T031000Z`.
    pub id: String,
    /// `backup` or `backup:hourly`.
    pub block: String,
    pub at: i64,
    pub format: String,
    pub compress: String,
    pub files: Vec<FileRec>,
    pub ms: u64,
    pub engine: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub sent: Vec<Sent>,
    /// Still on the local disk.
    #[serde(default = "yes")]
    pub local: bool,
    /// Sealed with `encrypt-env`: the files end in `.enc`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub encrypted: bool,
}

fn yes() -> bool {
    true
}

pub fn dir(rt: &Runtime) -> PathBuf {
    rt.state.join("backups")
}

fn records_file(rt: &Runtime) -> PathBuf {
    dir(rt).join("backups.jsonl")
}

/// `backups/<block>/backup.log`: what each run of a block did.
pub fn log_path(state: &Path, block_label: &str) -> PathBuf {
    let name = block_label.strip_prefix("backup:").unwrap_or("backup");
    state.join("backups").join(name).join("backup.log")
}

/// Appends a line to the log of `block`; past 1 MB the log starts anew and
/// the previous one stays as `backup.1.log`.
fn log(rt: &Runtime, block: &Backup, text: &str) {
    let path = log_path(&rt.state, &block.label());
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = std::fs::rename(&path, path.with_file_name("backup.1.log"));
    }
    let now = pm3_common::time::now_unix_ms();
    let line = format!("{} {text}\n", pm3_common::time::local_iso8601(now));
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

pub fn records(state: &Path) -> Vec<Record> {
    std::fs::read_to_string(state.join("backups").join("backups.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn write_records(rt: &Runtime, all: &[Record]) -> anyhow::Result<()> {
    let mut text = String::new();
    for r in all {
        text.push_str(&serde_json::to_string(r)?);
        text.push('\n');
    }
    crate::engines::lock::write_private(&records_file(rt), text.as_bytes())
}

/// The block of the database named `label` (`backup`, `backup:hourly`,
/// `hourly`), or the first one.
pub fn block<'a>(rt: &'a Runtime, label: Option<&str>) -> anyhow::Result<&'a Backup> {
    let all = &rt.settings.backups;
    if all.is_empty() {
        bail!(
            "{} has no backup block; add one: backup \"0 3 * * *\"",
            rt.name
        );
    }
    match label {
        None => Ok(&all[0]),
        Some(l) => all
            .iter()
            .find(|b| b.label() == l || b.name.as_deref() == Some(l))
            .ok_or_else(|| {
                anyhow!(
                    "{} has no backup block {l}; it has: {}",
                    rt.name,
                    all.iter().map(Backup::label).collect::<Vec<_>>().join(", ")
                )
            }),
    }
}

/// One timer per block, while this run of the database lasts.
pub fn schedule(rt: Arc<Runtime>) {
    for (i, b) in rt.settings.backups.iter().enumerate() {
        let Ok(cron) = pm3_common::cron::Cron::parse(&b.schedule) else {
            continue;
        };
        let zone = match &b.timezone {
            Some(z) => {
                pm3_common::tz::Zone::named(z).unwrap_or_else(|_| pm3_common::tz::Zone::utc())
            }
            None => pm3_common::time::local_zone().clone(),
        };
        let rt = Arc::clone(&rt);
        tokio::spawn(async move {
            loop {
                let now = pm3_common::time::now_unix_ms() / 1000;
                let Some(next) = cron.next_in(now, &zone, None) else {
                    return;
                };
                let wait = (next - now).max(1) as u64;
                // Woken every minute to see whether this run is over.
                let until = tokio::time::Instant::now() + std::time::Duration::from_secs(wait);
                while tokio::time::Instant::now() < until {
                    if !rt.alive.load(Ordering::Relaxed) {
                        return;
                    }
                    let left = until - tokio::time::Instant::now();
                    tokio::time::sleep(left.min(std::time::Duration::from_secs(60))).await;
                }
                if !rt.alive.load(Ordering::Relaxed) {
                    return;
                }
                let block = rt.settings.backups[i].clone();
                // A failed run is tried again after 1, 5 and 30 minutes,
                // unless the schedule comes first.
                for wait in [0u64, 60, 300, 1800] {
                    if wait > 0 {
                        let now = pm3_common::time::now_unix_ms() / 1000;
                        if cron
                            .next_in(now, &zone, None)
                            .is_some_and(|n| n - now <= wait as i64)
                        {
                            break;
                        }
                        log(&rt, &block, &format!("trying again in {}m", wait / 60));
                        tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                        if !rt.alive.load(Ordering::Relaxed) {
                            return;
                        }
                    }
                    let error = match run(&rt, &block).await {
                        Ok(r) if r.ok => None,
                        Ok(r) => Some(r.error.unwrap_or_default()),
                        Err(e) => Some(format!("{e:#}")),
                    };
                    let Some(error) = error else { break };
                    eprintln!("[pm3] {} {}: {error}", rt.name, block.label());
                }
            }
        });
    }
}

/// One `bk=` value per block for `pm3 ls`:
/// `label,result,last_at,next_at,sent_ok/sent_total` (empty when unknown).
pub fn summary(rt: &Runtime) -> Vec<String> {
    let all = records(&rt.state);
    let now = pm3_common::time::now_unix_ms() / 1000;
    rt.settings
        .backups
        .iter()
        .map(|b| {
            let label = b.label();
            let last = all.iter().rev().find(|r| r.block == label);
            let next = pm3_common::cron::Cron::parse(&b.schedule)
                .ok()
                .and_then(|c| {
                    let zone = match &b.timezone {
                        Some(z) => pm3_common::tz::Zone::named(z)
                            .unwrap_or_else(|_| pm3_common::tz::Zone::utc()),
                        None => pm3_common::time::local_zone().clone(),
                    };
                    c.next_in(now, &zone, None)
                });
            let (result, at, sent) = match last {
                Some(r) => (
                    if r.ok { "ok" } else { "failed" },
                    r.at.to_string(),
                    format!("{}/{}", r.sent.iter().filter(|s| s.ok).count(), b.to.len()),
                ),
                None => ("", String::new(), format!("0/{}", b.to.len())),
            };
            format!(
                "{},{result},{at},{},{sent}",
                b.name.as_deref().unwrap_or(""),
                next.map(|n| n.to_string()).unwrap_or_default()
            )
        })
        .collect()
}

/// One at a time per database.
static RUNNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Makes a backup now, sends it, removes old ones. The record says how it went.
pub async fn run(rt: &Runtime, block: &Backup) -> anyhow::Result<Record> {
    let _one = RUNNING.lock().await;
    let started = std::time::Instant::now();
    // Ids are seconds: one run per second and database.
    let taken: Vec<String> = records(&rt.state).into_iter().map(|r| r.id).collect();
    let mut at = pm3_common::time::now_unix_ms() / 1000;
    while taken.contains(&stamp(at)) {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        at = pm3_common::time::now_unix_ms() / 1000;
    }
    let id = stamp(at);
    let format = block.format_of(rt.engine);
    let compress = block.compress_of(rt.engine);
    let mut record = Record {
        id: id.clone(),
        block: block.label(),
        at,
        format: format.clone(),
        compress: compress.text(),
        files: Vec::new(),
        ms: 0,
        engine: rt
            .build
            .as_ref()
            .map(|b| format!("{} {}", b.engine, b.version))
            .unwrap_or_else(|| rt.engine.to_string()),
        ok: false,
        error: None,
        sent: Vec::new(),
        local: true,
        encrypted: block.encrypt_env.is_some(),
    };
    let out = dir(rt);
    std::fs::create_dir_all(&out)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o700))?;
    }
    let timeout = std::time::Duration::from_millis(
        block
            .timeout_ms
            .unwrap_or(pm3_common::database::DEFAULT_BACKUP_TIMEOUT_MS),
    );
    log(rt, block, &format!("--- {id} {format} {}", compress.text()));
    // About the size of the last good run of this block.
    let need: u64 = records(&rt.state)
        .iter()
        .rev()
        .find(|r| r.block == record.block && r.ok)
        .map(|r| r.files.iter().map(|f| f.size).sum())
        .unwrap_or(0);
    let critical = crate::disk::critical_at(&out);
    let refused = match critical {
        Some(pct) if block.to.is_empty() => Some(format!(
            "the disk of {} is {pct}% full: no local backup is made without a `to` to send it to",
            out.display()
        )),
        _ => crate::disk::ensure_room(&out, need, "the backup")
            .err()
            .map(|e| format!("{e:#}")),
    };
    // The key first: a backup that cannot be sealed is not made at all.
    let key = match &block.encrypt_env {
        Some(var) => match seal_key(var) {
            Ok(k) => Some(k),
            Err(e) => {
                record.error = Some(format!("{e:#}"));
                None
            }
        },
        None => None,
    };
    let refused = refused.or_else(|| record.error.clone());
    let refused = match (&refused, &block.before) {
        (None, Some(before)) => hook(rt, block, "before", before, None, None)
            .await
            .err()
            .map(|e| format!("{e:#}; the backup is not made")),
        _ => refused,
    };
    if let Some(why) = refused {
        record.error = Some(why);
    } else {
        let made =
            tokio::time::timeout(timeout, make(rt, block, &format, compress, &id, &out)).await;
        match made {
            Ok(Ok(files)) => {
                record.files = files;
                record.ok = true;
            }
            Ok(Err(e)) => record.error = Some(format!("{e:#}")),
            Err(_) => record.error = Some(format!("took longer than {}s", timeout.as_secs())),
        }
        if record.ok
            && let Some(k) = &key
            && let Err(e) = seal_files(&out, &mut record.files, k).await
        {
            for f in &record.files {
                let _ = std::fs::remove_file(out.join(&f.name));
            }
            record.files.clear();
            record.ok = false;
            record.error = Some(format!("encryption: {e:#}"));
        }
    }
    for f in &record.files {
        log(
            rt,
            block,
            &format!("made {} ({})", f.name, crate::disk::human(f.size)),
        );
    }
    if record.ok {
        for t in &block.to {
            let sent = send(rt, block, t, &record, &out).await;
            match &sent {
                Ok(()) => log(rt, block, &format!("sent to {}", t.url)),
                Err(e) => {
                    log(rt, block, &format!("not sent to {}: {e:#}", t.url));
                    record.ok = false;
                    record
                        .error
                        .get_or_insert_with(|| format!("{}: {e:#}", t.url));
                }
            }
            record.sent.push(Sent {
                to: t.url.clone(),
                ok: sent.is_ok(),
                error: sent.err().map(|e| format!("{e:#}")),
            });
        }
    }
    record.ms = started.elapsed().as_millis() as u64;
    let mut all = records(&rt.state);
    // On a full disk a backup stays only where it was sent.
    if critical.is_some() && record.ok && !record.sent.is_empty() {
        for f in &record.files {
            let _ = std::fs::remove_file(out.join(&f.name));
        }
        record.local = false;
        log(rt, block, "the disk is full: the local copy is removed");
    }
    if let Some(after) = &block.after {
        let file = record.files.first().map(|f| out.join(&f.name));
        let status = if record.ok { "ok" } else { "failed" };
        if let Err(e) = hook(rt, block, "after", after, file.as_deref(), Some(status)).await {
            // It reports; the backup stands.
            log(rt, block, &format!("after: {e:#}"));
        }
    }
    all.push(record.clone());
    keep_local(rt, block, &mut all)?;
    write_records(rt, &all)?;
    let key = format!("backup:{}:{}", rt.name, record.block);
    match &record.error {
        None => {
            log(
                rt,
                block,
                &format!("ok in {:.1}s", record.ms as f64 / 1000.0),
            );
            crate::notices::clear(&key);
        }
        Some(e) => {
            log(rt, block, &format!("failed: {e}"));
            let level = if record.files.is_empty() {
                crate::notices::Level::Critical
            } else {
                crate::notices::Level::Warn
            };
            crate::notices::raise(
                &key,
                &rt.name,
                level,
                &format!("{} failed: {e}", record.block),
                Some(&format!(
                    "pm3 logs {} --backup {}",
                    rt.name,
                    block.name.as_deref().unwrap_or("backup")
                )),
            );
        }
    }
    Ok(record)
}

/// Removes local copies of runs that every `to` has, all but the newest
/// of each block; what it freed.
pub fn drop_sent(rt: &Runtime) -> u64 {
    let mut all = records(&rt.state);
    let out = dir(rt);
    let mut newest: std::collections::HashMap<String, String> = Default::default();
    for r in all.iter().filter(|r| r.ok && r.local) {
        let e = newest.entry(r.block.clone()).or_default();
        if r.id > *e {
            *e = r.id.clone();
        }
    }
    let mut freed = 0;
    for r in all.iter_mut() {
        let sent = !r.sent.is_empty() && r.sent.iter().all(|s| s.ok);
        if r.ok && r.local && sent && newest.get(&r.block) != Some(&r.id) {
            for f in &r.files {
                let p = out.join(&f.name);
                let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                if std::fs::remove_file(&p).is_ok() {
                    freed += size;
                }
            }
            r.local = false;
        }
    }
    if freed > 0 {
        let _ = write_records(rt, &all);
    }
    freed
}

/// `'it''s'` for sh.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The value of `encrypt-env`, from `~/.pm3/.env` or the daemon's environment.
fn seal_key(var: &str) -> anyhow::Result<String> {
    crate::alerts::secret(var)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!("encrypt-env \"{var}\": {var} is not set; put it in ~/.pm3/.env"))
}

/// Runs a command of a block (`run`, `restore`, `before`, `after`): in the
/// project's directory, as the database's account, with the database's
/// variables and `PM3_BACKUP_*`; its output goes to `backup.log`.
async fn hook(
    rt: &Runtime,
    block: &Backup,
    what: &str,
    command: &str,
    file: Option<&Path>,
    status: Option<&str>,
) -> anyhow::Result<()> {
    let text = command
        .replace(
            "{file}",
            &file
                .map(|f| sh_quote(&f.to_string_lossy()))
                .unwrap_or_default(),
        )
        .replace("{status}", status.unwrap_or(""));
    let mut cmd = tokio::process::Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(&text)
        .env_clear()
        .envs(&rt.env)
        .current_dir(&rt.project_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut path = String::from("/usr/local/bin:/usr/bin:/bin");
    if let Some(b) = &rt.build {
        path = format!("{}:{path}", b.bin.display());
    }
    cmd.env("PATH", path).env("HOME", &rt.state);
    if let Ok(c) = super::connection(&rt.project, &rt.name) {
        cmd.envs(c.vars(None));
    }
    if let Some(f) = file {
        cmd.env("PM3_BACKUP_FILE", f)
            .env("PM3_BACKUP_DIR", f.parent().unwrap_or(Path::new("/")))
            .env(
                "PM3_BACKUP_NAME",
                f.file_name().unwrap_or_default().to_string_lossy().as_ref(),
            );
    }
    if let Some(st) = status {
        cmd.env("PM3_BACKUP_STATUS", st);
    }
    #[cfg(unix)]
    if rt.owner.switch {
        cmd.uid(rt.owner.uid).gid(rt.owner.gid);
    }
    log(rt, block, &format!("{what}: {text}"));
    let timeout = std::time::Duration::from_millis(
        block
            .timeout_ms
            .unwrap_or(pm3_common::database::DEFAULT_BACKUP_TIMEOUT_MS),
    );
    let child = cmd.spawn().with_context(|| {
        format!(
            "{what}: cannot run it in {} as {}",
            rt.project_dir.display(),
            rt.owner.name
        )
    })?;
    let o = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| anyhow!("{what} took longer than {}s", timeout.as_secs()))??;
    for line in String::from_utf8_lossy(&o.stdout)
        .lines()
        .chain(String::from_utf8_lossy(&o.stderr).lines())
    {
        log(rt, block, &format!("  {line}"));
    }
    if !o.status.success() {
        bail!(
            "{what} exited with {}",
            o.status
                .code()
                .map_or("a signal".to_string(), |c| format!("code {c}"))
        );
    }
    Ok(())
}

/// A directory the database's account may write to, for a `run` command.
#[cfg_attr(not(unix), allow(unused_variables))]
fn handoff_dir(rt: &Runtime, out: &Path, id: &str) -> anyhow::Result<PathBuf> {
    let d = out.join(format!(".run-{id}"));
    std::fs::create_dir_all(&d)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700))?;
        if rt.owner.switch {
            std::os::unix::fs::chown(&d, Some(rt.owner.uid), Some(rt.owner.gid))?;
            // The account passes through the backups dir to reach it.
            std::fs::set_permissions(out, std::fs::Permissions::from_mode(0o711))?;
        }
    }
    Ok(d)
}

/// Seals every file of a run in place: `x.sql.zst` → `x.sql.zst.enc`.
async fn seal_files(out: &Path, files: &mut [FileRec], secret: &str) -> anyhow::Result<()> {
    for f in files.iter_mut() {
        let src = out.join(&f.name);
        let name = format!("{}{}", f.name, super::seal::SUFFIX);
        let dest = out.join(&name);
        let part = out.join(format!(".{name}.part"));
        let (s2, p2, k2) = (src.clone(), part.clone(), secret.to_string());
        tokio::task::spawn_blocking(move || super::seal::seal_file(&s2, &p2, &k2)).await??;
        std::fs::rename(&part, &dest)?;
        let _ = std::fs::remove_file(&src);
        f.size = std::fs::metadata(&dest)?.len();
        f.sha256 = pm3_common::net::sha256_file(&dest)?;
        f.name = name;
    }
    Ok(())
}

fn stamp(at: i64) -> String {
    let c = pm3_common::time::at_offset(at, 0);
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        c.year, c.month, c.day, c.hour, c.minute, c.second
    )
}

/// `db-backup-20261229T031000Z`: what every file of one run starts with.
fn base(rt: &Runtime, block: &Backup, id: &str) -> String {
    format!("{}-{}-{id}", rt.name, block.label().replace(':', "-"))
}

/// The prefix of a block's files, for `keep`.
fn block_prefix(rt: &Runtime, block: &Backup) -> String {
    format!("{}-{}-", rt.name, block.label().replace(':', "-"))
}

async fn make(
    rt: &Runtime,
    block: &Backup,
    format: &str,
    compress: Compress,
    id: &str,
    out: &Path,
) -> anyhow::Result<Vec<FileRec>> {
    let base = base(rt, block, id);
    let mut files = Vec::new();
    if let Some(command) = &block.run {
        let hand = handoff_dir(rt, out, id)?;
        let file = hand.join(format!("{base}.out"));
        let r = hook(rt, block, "run", command, Some(&file), None).await;
        let made = match r {
            Ok(()) => {
                let name = format!("{base}.out{}", compress.suffix());
                copy_in(&file, &out.join(&name), compress)
                    .await
                    .map_err(|e| anyhow!("run: {e:#} (it must write {{file}})"))
            }
            Err(e) => Err(e),
        };
        let _ = std::fs::remove_dir_all(&hand);
        files.push(made?);
        return Ok(files);
    }
    match (rt.engine, format) {
        (Engine::Postgres, "custom" | "sql" | "tar") => {
            let major: u32 = rt
                .build
                .as_ref()
                .and_then(|b| b.version.split('.').next()?.parse().ok())
                .unwrap_or(16);
            for db in app_databases(&rt.settings, &rt.project) {
                let mut cmd = rt.tool("pg_dump")?;
                cmd.arg("-h")
                    .arg(rt.run_dir())
                    .args(["-p", &rt.port.unwrap_or(5432).to_string()])
                    .args(["-U", &rt.owner.name, "-d", &db]);
                let (ext, ours) = match format {
                    "custom" => {
                        cmd.arg("-Fc");
                        match compress {
                            Compress::None => cmd.arg("--compress=0"),
                            Compress::Zstd { level } if major >= 16 => {
                                cmd.arg(format!("--compress=zstd:{level}"))
                            }
                            Compress::Zstd { .. } => cmd.arg("--compress=6"),
                            Compress::Gzip { level } => cmd.arg(format!("--compress={level}")),
                        };
                        ("dump", Compress::None)
                    }
                    "tar" => {
                        cmd.arg("-Ft");
                        ("tar", compress)
                    }
                    _ => {
                        // Restoring it replaces what is there.
                        cmd.args(["-Fp", "--clean", "--if-exists"]);
                        ("sql", compress)
                    }
                };
                let name = format!("{base}-{db}.{ext}{}", ours.suffix());
                files.push(capture(cmd, &out.join(&name), ours).await?);
            }
        }
        (Engine::Postgres, "directory") => {
            // pg_dump writes a directory with several jobs, each table
            // compressed by itself; pm3 keeps it as one tar.
            for db in app_databases(&rt.settings, &rt.project) {
                let hand = handoff_dir(rt, out, &format!("{id}-{db}"))?;
                let dump_dir = hand.join("dump");
                let mut cmd = rt.tool("pg_dump")?;
                cmd.arg("-h")
                    .arg(rt.run_dir())
                    .args(["-p", &rt.port.unwrap_or(5432).to_string()])
                    .args(["-U", &rt.owner.name, "-d", &db, "-Fd"])
                    .arg(format!("-j{}", block.jobs.unwrap_or(2).max(1)))
                    .arg("-f")
                    .arg(&dump_dir)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped());
                let major: u32 = rt
                    .build
                    .as_ref()
                    .and_then(|b| b.version.split('.').next()?.parse().ok())
                    .unwrap_or(16);
                match compress {
                    Compress::None => cmd.arg("--compress=0"),
                    Compress::Zstd { level } if major >= 16 => {
                        cmd.arg(format!("--compress=zstd:{level}"))
                    }
                    Compress::Zstd { .. } => cmd.arg("--compress=6"),
                    Compress::Gzip { level } => cmd.arg(format!("--compress={level}")),
                };
                let o = cmd.output().await.context("pg_dump")?;
                let made = if o.status.success() {
                    let name = format!("{base}-{db}.dir.tar");
                    let tar_part = hand.join("dump.tar");
                    let (d2, t2) = (dump_dir.clone(), tar_part.clone());
                    let packed = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
                        let mut b = tar::Builder::new(std::fs::File::create(&t2)?);
                        b.append_dir_all(".", &d2)?;
                        b.into_inner()?.sync_all()?;
                        Ok(())
                    })
                    .await?;
                    match packed {
                        Ok(()) => copy_in(&tar_part, &out.join(&name), Compress::None).await,
                        Err(e) => Err(e),
                    }
                } else {
                    Err(anyhow!("{}", String::from_utf8_lossy(&o.stderr).trim()))
                };
                let _ = std::fs::remove_dir_all(&hand);
                files.push(made?);
            }
        }
        (Engine::Postgres, f) => bail!("postgres has no backup format {f}"),
        (Engine::Mysql | Engine::Mariadb, "sql") => {
            // One transaction's view of InnoDB; routines, triggers, events.
            for db in app_databases(&rt.settings, &rt.project) {
                let mut cmd = rt.tool(mysql::tools(rt.engine).dump)?;
                cmd.arg(format!(
                    "--defaults-file={}",
                    mysql::client_file(rt).display()
                ))
                .args([
                    "--single-transaction",
                    "--routines",
                    "--triggers",
                    "--events",
                    "--no-tablespaces",
                    "--databases",
                    &db,
                ]);
                let name = format!("{base}-{db}.sql{}", compress.suffix());
                files.push(capture(cmd, &out.join(&name), compress).await?);
            }
        }
        (Engine::Valkey, _) => {
            let before = valkey::admin(rt, &["LASTSAVE"])
                .await
                .map_err(|e| anyhow!("LASTSAVE: {e}"))?;
            // LASTSAVE counts seconds: a save in the same second as the
            // last one would not show.
            let last: i64 = before.trim().trim_start_matches(':').parse().unwrap_or(0);
            if pm3_common::time::now_unix_ms() / 1000 <= last {
                tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
            }
            let reply = valkey::admin(rt, &["BGSAVE"])
                .await
                .map_err(|e| anyhow!("BGSAVE: {e}"))?;
            if reply.starts_with('-') && !reply.contains("already in progress") {
                bail!("BGSAVE: {}", reply.trim());
            }
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                let now = valkey::admin(rt, &["LASTSAVE"])
                    .await
                    .map_err(|e| anyhow!("LASTSAVE: {e}"))?;
                if now != before {
                    break;
                }
            }
            let name = format!("{base}.rdb{}", compress.suffix());
            files.push(copy_in(&rt.data.join("dump.rdb"), &out.join(&name), compress).await?);
        }
        (Engine::Sqlite, f) => {
            let file = rt.data.clone();
            if f == "sql" {
                let mut cmd = rt.tool("sqlite3")?;
                cmd.arg(&file).arg(".dump");
                let name = format!("{base}.sql{}", compress.suffix());
                files.push(capture(cmd, &out.join(&name), compress).await?);
            } else {
                // A consistent copy while applications write.
                let tmp = out.join(format!(".{base}.db.part"));
                let mut cmd = rt.tool("sqlite3")?;
                cmd.arg(&file)
                    .arg(format!(
                        ".backup '{}'",
                        tmp.to_string_lossy().replace('\'', "''")
                    ))
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped());
                let o = cmd.output().await.context("sqlite3")?;
                if !o.status.success() {
                    bail!(
                        "sqlite3 .backup: {}",
                        String::from_utf8_lossy(&o.stderr).trim()
                    );
                }
                let name = format!("{base}.db{}", compress.suffix());
                let r = copy_in(&tmp, &out.join(&name), compress).await;
                let _ = std::fs::remove_file(&tmp);
                files.push(r?);
            }
        }
        (Engine::Mongodb, "archive") => {
            // One archive per database, as mongodump streams it; pm3
            // compresses it.
            for db in app_databases(&rt.settings, &rt.project) {
                let mut cmd = rt.tool("mongodump")?;
                cmd.arg(format!("--config={}", mongodb::tools_file(rt).display()))
                    .arg(format!("--db={db}"))
                    .args(["--archive", "--quiet"]);
                let name = format!("{base}-{db}.archive{}", compress.suffix());
                files.push(capture(cmd, &out.join(&name), compress).await?);
            }
        }
        (Engine::Mongodb, "bson") => {
            // mongodump's directory of .bson files, kept as one tar.
            for db in app_databases(&rt.settings, &rt.project) {
                let hand = handoff_dir(rt, out, &format!("{id}-{db}"))?;
                let dump_dir = hand.join("dump");
                let mut cmd = rt.tool("mongodump")?;
                cmd.arg(format!("--config={}", mongodb::tools_file(rt).display()))
                    .arg(format!("--db={db}"))
                    .arg(format!("--out={}", dump_dir.display()))
                    .arg("--quiet")
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped());
                let o = cmd.output().await.context("mongodump")?;
                let made = if o.status.success() {
                    let name = format!("{base}-{db}.bson.tar{}", compress.suffix());
                    let tar_part = hand.join("dump.tar");
                    let (d2, t2) = (dump_dir.clone(), tar_part.clone());
                    let packed = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
                        let mut b = tar::Builder::new(std::fs::File::create(&t2)?);
                        b.append_dir_all(".", &d2)?;
                        b.into_inner()?.sync_all()?;
                        Ok(())
                    })
                    .await?;
                    match packed {
                        Ok(()) => copy_in(&tar_part, &out.join(&name), compress).await,
                        Err(e) => Err(e),
                    }
                } else {
                    Err(anyhow!("{}", String::from_utf8_lossy(&o.stderr).trim()))
                };
                let _ = std::fs::remove_dir_all(&hand);
                files.push(made?);
            }
        }
        (e, f) => bail!("{e} has no backup format {f}"),
    }
    Ok(files)
}

/// Runs a dump tool and writes what it prints to `dest`, compressed.
async fn capture(
    mut cmd: tokio::process::Command,
    dest: &Path,
    compress: Compress,
) -> anyhow::Result<FileRec> {
    let raw = dest.with_file_name(format!(
        ".{}.raw",
        dest.file_name().unwrap_or_default().to_string_lossy()
    ));
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().context("cannot start the dump tool")?;
    let mut stdout = child.stdout.take().ok_or_else(|| anyhow!("no output"))?;
    let mut file = tokio::fs::File::create(&raw).await?;
    tokio::io::copy(&mut stdout, &mut file).await?;
    file.flush().await?;
    let o = child.wait_with_output().await?;
    if !o.status.success() {
        let _ = std::fs::remove_file(&raw);
        bail!("{}", String::from_utf8_lossy(&o.stderr).trim());
    }
    let r = copy_in(&raw, dest, compress).await;
    let _ = std::fs::remove_file(&raw);
    r
}

/// Copies (and compresses) `src` into `dest` atomically, mode 0600.
async fn copy_in(src: &Path, dest: &Path, compress: Compress) -> anyhow::Result<FileRec> {
    let src = src.to_path_buf();
    let dest = dest.to_path_buf();
    tokio::task::spawn_blocking(move || -> anyhow::Result<FileRec> {
        let part = dest.with_file_name(format!(
            ".{}.part",
            dest.file_name().unwrap_or_default().to_string_lossy()
        ));
        let mut input = std::fs::File::open(&src).with_context(|| src.display().to_string())?;
        if input.metadata()?.len() == 0 {
            bail!("the backup is empty");
        }
        let out = private_file(&part)?;
        let out = match compress {
            Compress::None => {
                let mut out = out;
                std::io::copy(&mut input, &mut out)?;
                out
            }
            Compress::Zstd { level } => {
                let mut z = zstd::stream::write::Encoder::new(out, i32::from(level))?;
                std::io::copy(&mut input, &mut z)?;
                z.finish()?
            }
            Compress::Gzip { level } => {
                let mut z =
                    flate2::write::GzEncoder::new(out, flate2::Compression::new(u32::from(level)));
                std::io::copy(&mut input, &mut z)?;
                z.finish()?
            }
        };
        out.sync_all()?;
        drop(out);
        std::fs::rename(&part, &dest)?;
        Ok(FileRec {
            name: dest
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            size: std::fs::metadata(&dest)?.len(),
            sha256: pm3_common::net::sha256_file(&dest)?,
        })
    })
    .await?
}

fn private_file(path: &Path) -> anyhow::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    Ok(o.open(path)?)
}

/// dsync settings of one `to`: keys and tokens from the database's env file.
fn dsync_config(rt: &Runtime, t: &Target) -> anyhow::Result<dsync::Config> {
    let mut cfg = dsync::Config::default();
    let env = crate::process_runner::env_file::load(&rt.name).unwrap_or_default();
    let get = |name: &str| -> anyhow::Result<String> {
        env.get(name)
            .cloned()
            .or_else(|| std::env::var(name).ok())
            .ok_or_else(|| anyhow!("{name} is not set in the env file of {}", rt.name))
    };
    let p = &t.props;
    if t.url.starts_with("s3://") {
        if let Some(e) = p.get("endpoint") {
            cfg.set("s3-endpoint", e)?;
        }
        if let Some(r) = p.get("region") {
            cfg.set("s3-region", r)?;
        }
        let access = p
            .get("access-key-env")
            .map_or("AWS_ACCESS_KEY_ID", String::as_str);
        let secret = p
            .get("secret-key-env")
            .map_or("AWS_SECRET_ACCESS_KEY", String::as_str);
        if let (Ok(a), Ok(s)) = (get(access), get(secret)) {
            cfg.set("s3-access-key", &a)?;
            cfg.set("s3-secret-key", &s)?;
        }
    }
    if let Some(name) = p.get("token-env") {
        cfg.token = Some(get(name)?);
    }
    if let Some(id) = p.get("identity") {
        cfg.set("ssh", &format!("ssh -i {id} -o BatchMode=yes"))?;
    } else if !t.url.starts_with("s3://")
        && !t.url.starts_with("dsync://")
        && !t.url.starts_with('/')
    {
        cfg.set("ssh", "ssh -o BatchMode=yes")?;
    }
    if let Some(r) = p.get("remote-dsync") {
        cfg.set("remote-dsync", r)?;
    }
    cfg.retries = 3;
    Ok(cfg)
}

/// Sends the files of one run to one `to`, then applies its `keep=`.
async fn send(
    rt: &Runtime,
    block: &Backup,
    t: &Target,
    record: &Record,
    out: &Path,
) -> anyhow::Result<()> {
    let cfg = dsync_config(rt, t)?;
    let dest = format!("{}/", t.url.trim_end_matches('/'));
    if t.url.starts_with('/') {
        std::fs::create_dir_all(&t.url)?;
    }
    for f in &record.files {
        let src = out.join(&f.name);
        let (s2, d2, c2) = (
            src.to_string_lossy().into_owned(),
            dest.clone(),
            cfg.clone(),
        );
        let report =
            pm3_common::net::on_dsync_runtime(
                async move { dsync::sync_async(&s2, &d2, &c2).await },
            )
            .await
            .map_err(|e| anyhow!("{e}"))?;
        if report.errors() > 0 {
            bail!("{} could not be sent ({} errors)", f.name, report.errors());
        }
    }
    let keep = match t.props.get("keep") {
        Some(k) => Keep::Count {
            n: k.parse().map_err(|_| anyhow!("keep={k} is not a number"))?,
        },
        None => block.keep,
    };
    let (u2, c2) = (t.url.clone(), cfg.clone());
    let listed =
        match pm3_common::net::on_dsync_runtime(async move { dsync::list_async(&u2, &c2).await })
            .await
        {
            Ok(l) => l,
            // Nothing to rotate yet.
            Err(_) => return Ok(()),
        };
    let prefix = block_prefix(rt, block);
    let mut runs: Vec<(String, Vec<String>)> = Vec::new();
    for e in listed {
        if e.path.contains('/') || !e.path.starts_with(&prefix) {
            continue;
        }
        let id: String = e.path[prefix.len()..].chars().take(16).collect();
        match runs.iter_mut().find(|(i, _)| *i == id) {
            Some((_, files)) => files.push(e.path),
            None => runs.push((id, vec![e.path])),
        }
    }
    runs.sort_by(|a, b| b.0.cmp(&a.0));
    let ids: Vec<String> = runs.iter().map(|(id, _)| id.clone()).collect();
    let kept = kept(&ids, &keep);
    let old: Vec<String> = runs
        .into_iter()
        .filter(|(id, _)| !kept.contains(id))
        .flat_map(|(_, f)| f)
        .collect();
    if !old.is_empty() {
        let (u2, c2) = (t.url.clone(), cfg.clone());
        let report =
            pm3_common::net::on_dsync_runtime(
                async move { dsync::remove_async(&u2, &old, &c2).await },
            )
            .await
            .map_err(|e| anyhow!("removing old backups: {e}"))?;
        if report.errors() > 0 {
            bail!("{} old backups could not be removed", report.errors());
        }
    }
    Ok(())
}

/// The ids (newest first) that `keep` keeps.
pub fn kept(ids: &[String], keep: &Keep) -> Vec<String> {
    match keep {
        Keep::Count { n } => ids.iter().take(*n as usize).cloned().collect(),
        Keep::Calendar {
            daily,
            weekly,
            monthly,
        } => {
            let mut out: Vec<String> = Vec::new();
            let mut take = |key: &dyn Fn(&str) -> String, n: u32| {
                let mut seen: Vec<String> = Vec::new();
                for id in ids {
                    let k = key(id);
                    if seen.len() >= n as usize {
                        break;
                    }
                    if !seen.contains(&k) {
                        seen.push(k);
                        if !out.contains(id) {
                            out.push(id.clone());
                        }
                    }
                }
            };
            take(&|id: &str| id[..8].to_string(), *daily);
            take(&|id: &str| week_of(id), *weekly);
            take(&|id: &str| id[..6].to_string(), *monthly);
            out
        }
    }
}

/// `20261229T...` → the Monday of its week, as days since 1970.
fn week_of(id: &str) -> String {
    let y: i32 = id[..4].parse().unwrap_or(1970);
    let m: u32 = id[4..6].parse().unwrap_or(1);
    let d: u32 = id[6..8].parse().unwrap_or(1);
    let days = pm3_common::time::days_from_civil(y, m, d);
    // 1970-01-01 was a Thursday.
    ((days + 3).div_euclid(7)).to_string()
}

/// Removes local files beyond `keep-local` (or `keep`).
fn keep_local(rt: &Runtime, block: &Backup, all: &mut [Record]) -> anyhow::Result<()> {
    let keep = match block.keep_local {
        Some(n) => Keep::Count { n },
        None => block.keep,
    };
    let label = block.label();
    let mut ids: Vec<String> = all
        .iter()
        .filter(|r| r.block == label && r.ok && r.local)
        .map(|r| r.id.clone())
        .collect();
    ids.sort_by(|a, b| b.cmp(a));
    let kept = kept(&ids, &keep);
    let out = dir(rt);
    for r in all.iter_mut() {
        if r.block == label && r.local && (!r.ok || !kept.contains(&r.id)) {
            for f in &r.files {
                let _ = std::fs::remove_file(out.join(&f.name));
            }
            // A failed run leaves nothing worth keeping; a sent one is still
            // listed for where it went.
            r.local = false;
        }
    }
    Ok(())
}

/// Restores run `id` (or the newest good one) into the running database.
/// postgres: `pg_restore --clean` / `psql`; sqlite: the file is replaced
/// (the caller stopped what uses it); valkey: the caller stops the server,
/// this puts `dump.rdb` in place. `from` takes the files from a `to` of the
/// block instead of this disk.
pub async fn restore(rt: &Runtime, id: Option<&str>, from: Option<&str>) -> anyhow::Result<String> {
    let all = records(&rt.state);
    let sent_ok = |r: &Record| r.sent.iter().any(|s| s.ok);
    let r = match id {
        Some(i) if i != "latest" => all.iter().find(|r| r.id == i).ok_or_else(|| {
            anyhow!(
                "{} has no backup {i}; see them: pm3 db backups {}",
                rt.name,
                rt.name
            )
        })?,
        _ => all
            .iter()
            .rev()
            .find(|r| r.ok && if from.is_some() { sent_ok(r) } else { r.local })
            .ok_or_else(|| match from {
                Some(_) => anyhow!("{} has no good backup that was sent anywhere", rt.name),
                None => anyhow!("{} has no backup on this disk yet", rt.name),
            })?,
    };
    let block = rt
        .settings
        .backups
        .iter()
        .find(|b| b.label() == r.block)
        .cloned();
    let out = dir(rt);
    let mut temp: Vec<PathBuf> = Vec::new();
    let result = restore_files(rt, r, block.as_ref(), from, &out, &mut temp).await;
    for t in temp.iter().rev() {
        if t.is_dir() {
            let _ = std::fs::remove_dir_all(t);
        } else {
            let _ = std::fs::remove_file(t);
        }
    }
    result.map(|()| r.id.clone())
}

/// The `to` of `r` to restore from: named by `from` (its URL, or s3, ssh,
/// dsync, local), or the first that has it.
fn source<'a>(
    r: &Record,
    block: Option<&'a Backup>,
    from: Option<&str>,
) -> anyhow::Result<&'a Target> {
    let block = block.ok_or_else(|| {
        anyhow!(
            "the block {} of backup {} is no longer in the file; its `to` is not known",
            r.block,
            r.id
        )
    })?;
    let has = |t: &Target| r.sent.iter().any(|s| s.ok && s.to == t.url);
    let kind = |url: &str| -> &'static str {
        if url.starts_with("s3://") {
            "s3"
        } else if url.starts_with("dsync://") {
            "dsync"
        } else if url.starts_with('/') {
            "local"
        } else {
            "ssh"
        }
    };
    let found = block
        .to
        .iter()
        .filter(|t| has(t))
        .find(|t| from.is_none_or(|f| t.url == f || kind(&t.url) == f));
    found.ok_or_else(|| {
        let reached: Vec<&str> = r
            .sent
            .iter()
            .filter(|s| s.ok)
            .map(|s| s.to.as_str())
            .collect();
        match from {
            Some(f) => anyhow!(
                "backup {} did not reach {f}; it reached: {}",
                r.id,
                if reached.is_empty() {
                    "nothing".to_string()
                } else {
                    reached.join(", ")
                }
            ),
            None => anyhow!("backup {} is not on this disk and reached no `to`", r.id),
        }
    })
}

async fn restore_files(
    rt: &Runtime,
    r: &Record,
    block: Option<&Backup>,
    from: Option<&str>,
    out: &Path,
    temp: &mut Vec<PathBuf>,
) -> anyhow::Result<()> {
    // Where the files are: here, or fetched from a `to`.
    let src_dir = if r.local && from.is_none() {
        out.to_path_buf()
    } else {
        let t = source(r, block, from)?;
        let need: u64 = r.files.iter().map(|f| f.size).sum();
        crate::disk::ensure_room(out, need.saturating_mul(2), "the fetched backup")?;
        let d = out.join(format!(".fetch-{}", r.id));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d)?;
        temp.push(d.clone());
        let block = block.expect("source() found the block");
        let cfg = dsync_config(rt, t)?;
        for f in &r.files {
            let url = format!("{}/{}", t.url.trim_end_matches('/'), f.name);
            let dest = format!("{}/", d.display());
            let (u2, d2, c2) = (url.clone(), dest, cfg.clone());
            let report =
                pm3_common::net::on_dsync_runtime(
                    async move { dsync::sync_async(&u2, &d2, &c2).await },
                )
                .await
                .map_err(|e| anyhow!("fetching {url}: {e}"))?;
            if report.errors() > 0 {
                bail!("{url} could not be fetched ({} errors)", report.errors());
            }
        }
        log(rt, block, &format!("fetched {} from {}", r.id, t.url));
        d
    };
    for f in &r.files {
        let path = src_dir.join(&f.name);
        let sum = pm3_common::net::sha256_file(&path)
            .with_context(|| format!("{} is missing", path.display()))?;
        if sum != f.sha256 {
            bail!("{} does not match its sha256; it is not restored", f.name);
        }
    }
    // Readable files: decrypted, then decompressed.
    let compress = Compress::parse(&r.compress).unwrap_or(Compress::None);
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for f in &r.files {
        let mut name = f.name.clone();
        let mut path = src_dir.join(&f.name);
        if let Some(plain) = name.strip_suffix(super::seal::SUFFIX).map(str::to_string) {
            let var = block
                .and_then(|b| b.encrypt_env.as_deref())
                .ok_or_else(|| {
                    anyhow!(
                        "backup {} is encrypted, but its block {} has no encrypt-env now",
                        r.id,
                        r.block
                    )
                })?;
            let key = seal_key(var)?;
            let dest = out.join(format!(".{plain}.open"));
            temp.push(dest.clone());
            let (s2, d2) = (path.clone(), dest.clone());
            tokio::task::spawn_blocking(move || super::seal::open_file(&s2, &d2, &key)).await??;
            path = dest;
            name = plain;
        }
        let plain = unpack_named(&path, &name, compress, out).await?;
        if plain != path {
            temp.push(plain.clone());
        }
        files.push((name, plain));
    }
    if r.format == "custom-command" {
        let block =
            block.ok_or_else(|| anyhow!("the block {} is no longer in the file", r.block))?;
        let command = block.restore.as_deref().ok_or_else(|| {
            anyhow!(
                "{} has no restore \"…\" command; restore {} by hand from {}",
                r.block,
                r.id,
                files[0].1.display()
            )
        })?;
        let hand = handoff_dir(rt, out, &format!("restore-{}", r.id))?;
        temp.push(hand.clone());
        let file = hand.join(&files[0].0);
        std::fs::copy(&files[0].1, &file)?;
        #[cfg(unix)]
        if rt.owner.switch {
            std::os::unix::fs::chown(&file, Some(rt.owner.uid), Some(rt.owner.gid))?;
        }
        return hook(rt, block, "restore", command, Some(&file), None).await;
    }
    match rt.engine {
        Engine::Postgres => {
            for (name, plain) in &files {
                let db = database_of(name, rt).ok_or_else(|| anyhow!("{name}: which database?"))?;
                if r.format == "directory" {
                    let d = out.join(format!(".{name}.dir"));
                    let _ = std::fs::remove_dir_all(&d);
                    temp.push(d.clone());
                    let (p2, d2) = (plain.clone(), d.clone());
                    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
                        tar::Archive::new(std::fs::File::open(&p2)?).unpack(&d2)?;
                        Ok(())
                    })
                    .await??;
                    #[cfg(unix)]
                    if rt.owner.switch {
                        // pg_restore runs as the database's account.
                        chown_tree(&d, rt.owner.uid, rt.owner.gid)?;
                        use std::os::unix::fs::PermissionsExt;
                        std::fs::set_permissions(out, std::fs::Permissions::from_mode(0o711))?;
                    }
                    let mut c = rt.tool("pg_restore")?;
                    c.args(["--clean", "--if-exists", "--no-owner", "--role"])
                        .arg(super::app_role(&rt.project))
                        .args(["-d", &db, "-Fd"])
                        .arg(format!(
                            "-j{}",
                            block.and_then(|b| b.jobs).unwrap_or(2).max(1)
                        ))
                        .arg("-h")
                        .arg(rt.run_dir())
                        .args(["-p", &rt.port.unwrap_or(5432).to_string()])
                        .args(["-U", &rt.owner.name])
                        .arg(&d)
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::piped());
                    let o = c.output().await?;
                    if !o.status.success() {
                        bail!("{name}: {}", String::from_utf8_lossy(&o.stderr).trim());
                    }
                    continue;
                }
                let mut cmd = if r.format == "custom" || r.format == "tar" {
                    let mut c = rt.tool("pg_restore")?;
                    c.args(["--clean", "--if-exists", "--no-owner", "--role"])
                        .arg(super::app_role(&rt.project))
                        .args(["-d", &db]);
                    c
                } else {
                    let mut c = rt.tool("psql")?;
                    c.args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", &db]);
                    c
                };
                cmd.arg("-h")
                    .arg(rt.run_dir())
                    .args(["-p", &rt.port.unwrap_or(5432).to_string()])
                    .args(["-U", &rt.owner.name])
                    .stdin(std::fs::File::open(plain)?)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped());
                let o = cmd.output().await?;
                if !o.status.success() {
                    bail!("{name}: {}", String::from_utf8_lossy(&o.stderr).trim());
                }
            }
        }
        Engine::Sqlite => {
            let plain = &files[0].1;
            if r.format == "sql" {
                let tmp = rt.data.with_extension("restoring");
                let _ = std::fs::remove_file(&tmp);
                let mut c = rt.tool("sqlite3")?;
                c.arg(&tmp).stdin(std::fs::File::open(plain)?);
                let o = c.output().await?;
                if !o.status.success() {
                    bail!("sqlite3: {}", String::from_utf8_lossy(&o.stderr).trim());
                }
                std::fs::rename(&tmp, &rt.data)?;
            } else {
                std::fs::copy(plain, rt.data.with_extension("restoring"))?;
                std::fs::rename(rt.data.with_extension("restoring"), &rt.data)?;
            }
            for side in ["-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{side}", rt.data.display()));
            }
        }
        Engine::Valkey => {
            let dest = rt.data.join("dump.rdb");
            std::fs::copy(&files[0].1, &dest)?;
            #[cfg(unix)]
            if rt.owner.switch {
                std::os::unix::fs::chown(&dest, Some(rt.owner.uid), Some(rt.owner.gid))?;
            }
        }
        Engine::Mysql | Engine::Mariadb => {
            for (name, plain) in &files {
                let mut cmd = rt.tool(mysql::tools(rt.engine).client)?;
                cmd.arg(format!(
                    "--defaults-file={}",
                    mysql::client_file(rt).display()
                ))
                .stdin(std::fs::File::open(plain)?)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped());
                let o = cmd.output().await?;
                if !o.status.success() {
                    bail!("{name}: {}", String::from_utf8_lossy(&o.stderr).trim());
                }
            }
        }
        Engine::Mongodb => {
            // Each database as it was: its collections dropped and made
            // anew from the dump. Users are not in a dump: the
            // application's password stays the one in use.
            for (name, plain) in &files {
                let db = database_of(name, rt).ok_or_else(|| anyhow!("{name}: which database?"))?;
                let mut cmd = rt.tool("mongorestore")?;
                cmd.arg(format!("--config={}", mongodb::tools_file(rt).display()))
                    .arg(format!("--nsInclude={db}.*"))
                    .args(["--drop", "--quiet"]);
                if r.format == "bson" {
                    let d = out.join(format!(".{name}.dir"));
                    let _ = std::fs::remove_dir_all(&d);
                    temp.push(d.clone());
                    let (p2, d2) = (plain.clone(), d.clone());
                    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
                        tar::Archive::new(std::fs::File::open(&p2)?).unpack(&d2)?;
                        Ok(())
                    })
                    .await??;
                    #[cfg(unix)]
                    if rt.owner.switch {
                        // mongorestore runs as the database's account.
                        chown_tree(&d, rt.owner.uid, rt.owner.gid)?;
                        use std::os::unix::fs::PermissionsExt;
                        std::fs::set_permissions(out, std::fs::Permissions::from_mode(0o711))?;
                    }
                    cmd.arg(format!("--dir={}", d.display()))
                        .stdin(std::process::Stdio::null());
                } else {
                    cmd.arg("--archive").stdin(std::fs::File::open(plain)?);
                }
                cmd.stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped());
                let o = cmd.output().await?;
                if !o.status.success() {
                    bail!("{name}: {}", String::from_utf8_lossy(&o.stderr).trim());
                }
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn chown_tree(dir: &Path, uid: u32, gid: u32) -> anyhow::Result<()> {
    std::os::unix::fs::chown(dir, Some(uid), Some(gid))?;
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            chown_tree(&p, uid, gid)?;
        } else {
            std::os::unix::fs::chown(&p, Some(uid), Some(gid))?;
        }
    }
    Ok(())
}

/// `db-backup-20261229T031000Z-shop.dump` → `shop`.
fn database_of(file: &str, rt: &Runtime) -> Option<String> {
    let rest = file.split_once('Z')?.1.strip_prefix('-')?;
    let db = rest.split('.').next()?;
    app_databases(&rt.settings, &rt.project)
        .into_iter()
        .find(|d| d == db)
}

/// A readable copy of a compressed backup file named `name` (the file
/// itself when it is not compressed).
async fn unpack_named(
    path: &Path,
    name: &str,
    compress: Compress,
    dir: &Path,
) -> anyhow::Result<PathBuf> {
    if compress == Compress::None || !(name.ends_with(".zst") || name.ends_with(".gz")) {
        return Ok(path.to_path_buf());
    }
    let src = path.to_path_buf();
    let dest = dir.join(format!(".{name}.restore"));
    let d2 = dest.clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let input = std::fs::File::open(&src)?;
        let mut out = private_file(&d2)?;
        match compress {
            Compress::Zstd { .. } => {
                let mut z = zstd::stream::read::Decoder::new(input)?;
                std::io::copy(&mut z, &mut out)?;
            }
            Compress::Gzip { .. } => {
                let mut z = flate2::read::GzDecoder::new(input);
                std::io::copy(&mut z, &mut out)?;
            }
            Compress::None => {}
        }
        out.flush()?;
        Ok(())
    })
    .await??;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_by_count_and_calendar() {
        let ids: Vec<String> = [
            "20261229T030000Z",
            "20261228T150000Z",
            "20261228T030000Z",
            "20261221T030000Z",
            "20261130T030000Z",
            "20261031T030000Z",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(kept(&ids, &Keep::Count { n: 2 }).len(), 2);
        let k = kept(
            &ids,
            &Keep::Calendar {
                daily: 2,
                weekly: 2,
                monthly: 3,
            },
        );
        // Days: 29th, 28th (the later one). Weeks: 28/29 Dec share the week
        // of the 28th, 21st another. Months: Dec, Nov, Oct.
        assert!(k.contains(&"20261229T030000Z".to_string()));
        assert!(k.contains(&"20261228T150000Z".to_string()));
        assert!(!k.contains(&"20261228T030000Z".to_string()));
        assert!(k.contains(&"20261221T030000Z".to_string()));
        assert!(k.contains(&"20261130T030000Z".to_string()));
        assert!(k.contains(&"20261031T030000Z".to_string()));
    }

    #[test]
    fn stamps_are_utc() {
        assert_eq!(stamp(0), "19700101T000000Z");
    }
}
