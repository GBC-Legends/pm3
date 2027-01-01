//! Another major version of a database's engine: `pm3 db upgrade DB --to 18`.
//!
//! The file says the version (`engine "postgres 18"`); until the command
//! runs, the database goes on with the version its data has, and a notice
//! says what to run. The command checks the space, installs the new build,
//! backs up (or wants `--yes` when no backup block is set up), and restarts
//! the database with a mark in its state. That start moves the data:
//!
//! - postgres: `pg_upgrade` into a new cluster next to the data, which then
//!   takes the data's place;
//! - mysql, mariadb, valkey, mongodb: a copy of the data, then the new
//!   server opens the data in place (mariadb then runs `mariadb-upgrade`,
//!   mongodb takes the new `featureCompatibilityVersion`).
//!
//! Either way the data from before stays next to it (`<data>.old-17`) until
//! `--finish`. When the new version does not come up, pm3 puts that data
//! back and starts the old version again.

use super::{Runtime, State, private_dir, variant_of};
use crate::engines::platform::Platform;
use crate::engines::store::{Build, Store};
use crate::notices::{self, Level};
use anyhow::{anyhow, bail};
use pm3_common::database::{Engine, VersionReq, compare_versions, major_of};
use std::cmp::Ordering as Cmp;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn log(state: &Path, text: &str) {
    use std::io::Write;
    let path = state.join("upgrade.log");
    let line = format!(
        "{} {text}\n",
        pm3_common::time::local_iso8601(pm3_common::time::now_unix_ms())
    );
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// `/data/shop/db` → `/data/shop/db.old-17`.
fn sibling(data: &Path, tag: &str) -> PathBuf {
    let name = data
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "data".into());
    data.with_file_name(format!("{name}.{tag}"))
}

fn dir_size(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(p) else {
        return 0;
    };
    if !m.is_dir() {
        return m.len();
    }
    std::fs::read_dir(p)
        .map(|rd| rd.flatten().map(|e| dir_size(&e.path())).sum())
        .unwrap_or(0)
}

/// The version a start takes, given what the file asks for and what the
/// data is; and, when `pm3 db upgrade` asked for this start, the version
/// the data moves from.
pub fn pin(
    name: &str,
    engine: Engine,
    req: VersionReq,
    state: &mut State,
) -> (VersionReq, Option<String>) {
    let key = format!("upgrade:{name}");
    let marker = state.upgrade_to.take();
    let Some(cur) = state.version.clone() else {
        return (req, None);
    };
    if engine == Engine::Sqlite {
        return (req, None);
    }
    let have = major_of(engine, &cur);
    let (req, want) = match (&req, &marker) {
        (VersionReq::Default, Some(m)) => (VersionReq::Major(m.clone()), m.clone()),
        (VersionReq::Default, None) => {
            notices::clear(&key);
            return (req, None);
        }
        (r, _) => {
            let w = major_of(engine, r.text().unwrap_or_default());
            (req.clone(), w)
        }
    };
    if want == have {
        notices::clear(&key);
        return (req, None);
    }
    let newer = compare_versions(&want, &have) == Cmp::Greater;
    if newer && marker.as_deref() == Some(want.as_str()) {
        notices::clear(&key);
        return (req, Some(cur));
    }
    if newer {
        notices::raise(
            &key,
            name,
            Level::Warn,
            &format!("the file asks for {engine} {want}; the data is {cur}"),
            Some(&format!("pm3 db upgrade {name} --to {want}")),
        );
    } else {
        notices::raise(
            &key,
            name,
            Level::Warn,
            &format!(
                "the file asks for {engine} {want}; the data is {cur}, and pm3 does not move data to an older version"
            ),
            Some(&format!("write engine \"{engine} {have}\" in the file")),
        );
    }
    (VersionReq::Exact(cur), None)
}

/// Moves the data at the start `pm3 db upgrade` asked for. When it fails,
/// the start goes on with the old build, and the command sees why.
pub async fn convert(
    rt: &mut Runtime,
    from: &str,
    state: &mut State,
    store: &Store,
    p: &Platform,
    variant: &[String],
) -> anyhow::Result<()> {
    let old = store
        .ensure(
            rt.engine,
            &VersionReq::Exact(from.to_string()),
            Some(from),
            p,
            variant,
        )
        .await?;
    let to = rt
        .build
        .as_ref()
        .map(|b| b.version.clone())
        .unwrap_or_default();
    log(&rt.state, &format!("--- {} {from} → {to}", rt.engine));
    let moved = match rt.engine {
        Engine::Postgres => pg_upgrade(rt, &old).await,
        _ => keep_copy(rt, from).await,
    };
    match moved {
        Ok(kept) => {
            log(
                &rt.state,
                &format!("the data from before is at {}", kept.display()),
            );
            state.old_data = Some(kept);
            state.upgrade_error = None;
        }
        Err(e) => {
            let e = format!("{e:#}");
            log(&rt.state, &format!("failed: {e}; still on {from}"));
            state.version = Some(from.to_string());
            state.build = Some(old.name.clone());
            state.upgrade_error = Some(e.clone());
            rt.env.insert("LD_LIBRARY_PATH".into(), old.ld_path());
            rt.build = Some(old);
            notices::raise(
                &format!("upgrade:{}", rt.name),
                &rt.name,
                Level::Critical,
                &format!("the upgrade to {to} failed: {e}; still on {from}"),
                Some(&format!("{}", rt.state.join("upgrade.log").display())),
            );
        }
    }
    state.write(&rt.state)
}

/// `pg_upgrade` into a new cluster, which takes the data's place; the old
/// one is kept next to it. Where the old one is.
async fn pg_upgrade(rt: &Runtime, old: &Build) -> anyhow::Result<PathBuf> {
    let new = rt
        .build
        .as_ref()
        .ok_or_else(|| anyhow!("no postgres build"))?;
    let old_major = major_of(rt.engine, &old.version);
    let new_major = major_of(rt.engine, &new.version);
    let have = std::fs::read_to_string(rt.data.join("PG_VERSION")).unwrap_or_default();
    if have.trim() != old_major {
        bail!(
            "{} holds postgres {} data, not {old_major}",
            rt.data.display(),
            have.trim()
        );
    }
    let kept = sibling(&rt.data, &format!("old-{old_major}"));
    if kept.exists() {
        bail!("{} is in the way", kept.display());
    }
    let fresh = sibling(&rt.data, &format!("new-{new_major}"));
    if fresh.exists() {
        std::fs::remove_dir_all(&fresh)?;
    }
    private_dir(&fresh, &rt.owner)?;
    private_dir(&rt.run_dir(), &rt.owner)?;
    // The new cluster checks pages as the old one does (18 does by default).
    let mut control = rt.tool_of(old, "pg_controldata");
    control.arg(&rt.data);
    let control = control
        .output()
        .await
        .map_err(|e| anyhow!("pg_controldata: {e}"))?;
    let checksums = String::from_utf8_lossy(&control.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("Data page checksum version:"))
        .is_some_and(|v| v.trim() != "0");
    let flag = if checksums {
        "--data-checksums"
    } else {
        "--no-data-checksums"
    };
    let extra: &[&str] = if checksums || compare_versions(&new_major, "18") != Cmp::Less {
        &[flag]
    } else {
        &[]
    };
    super::postgres::init(rt, &fresh, extra).await?;
    let work = rt.state.join("upgrade");
    let _ = std::fs::remove_dir_all(&work);
    private_dir(&work, &rt.owner)?;
    let bin = |b: &Build| {
        b.tool("postgres")
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default()
    };
    let mut cmd = rt.tool("pg_upgrade")?;
    cmd.current_dir(&work)
        .env(
            "LD_LIBRARY_PATH",
            format!("{}:{}", new.ld_path(), old.ld_path()),
        )
        .arg("-b")
        .arg(bin(old))
        .arg("-B")
        .arg(bin(new))
        .arg("-d")
        .arg(&rt.data)
        .arg("-D")
        .arg(&fresh)
        .args(["-U", &rt.owner.name, "-p", "50432", "-P", "50432", "-s"])
        .arg(rt.run_dir())
        .arg(format!(
            "--jobs={}",
            std::thread::available_parallelism().map_or(1, |n| n.get())
        ));
    let preload = super::postgres::preload(rt);
    if !preload.is_empty() {
        let o = format!("-c shared_preload_libraries={}", preload.join(","));
        cmd.arg("-o").arg(&o).arg("-O").arg(&o);
    }
    let out = cmd.output().await.map_err(|e| anyhow!("pg_upgrade: {e}"))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    log(&rt.state, &format!("pg_upgrade:\n{}", text.trim_end()));
    if !out.status.success() {
        // Its own logs stay, for a look.
        let _ = std::fs::rename(
            fresh.join("pg_upgrade_output.d"),
            work.join("pg_upgrade_output.d"),
        );
        let _ = std::fs::remove_dir_all(&fresh);
        let tail: Vec<&str> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .rev()
            .take(4)
            .collect();
        bail!(
            "pg_upgrade failed: {} (logs: {})",
            tail.into_iter().rev().collect::<Vec<_>>().join(" / "),
            work.display()
        );
    }
    std::fs::rename(&rt.data, &kept)?;
    if let Err(e) = std::fs::rename(&fresh, &rt.data) {
        std::fs::rename(&kept, &rt.data)?;
        bail!("cannot move {} into place: {e}", fresh.display());
    }
    let _ = std::fs::remove_dir_all(&work);
    Ok(kept)
}

/// A copy of the data for engines that move it in place. Where it is.
async fn keep_copy(rt: &Runtime, from: &str) -> anyhow::Result<PathBuf> {
    let kept = sibling(&rt.data, &format!("old-{}", major_of(rt.engine, from)));
    if kept.exists() {
        bail!("{} is in the way", kept.display());
    }
    let out = tokio::process::Command::new("cp")
        .arg("-a")
        .arg(&rt.data)
        .arg(&kept)
        .output()
        .await
        .map_err(|e| anyhow!("cp: {e}"))?;
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(&kept);
        bail!(
            "cannot copy {}: {}",
            rt.data.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(kept)
}

/// `pm3 db upgrade DB --to 18 [--yes]`.
pub async fn run(rt: &Runtime, to: &str, yes: bool) -> anyhow::Result<String> {
    let engine = rt.engine;
    let name = &rt.name;
    if engine == Engine::Sqlite {
        bail!("one sqlite build reads every 3.x file: there is nothing to upgrade");
    }
    // `--to 9` of mongodb is its series 9.0, as `engine "mongodb 9"` is.
    let to = match engine {
        Engine::Mongodb if !to.contains('.') => format!("{to}.0"),
        _ => to.to_string(),
    };
    let to = to.as_str();
    if let Some(kept) = State::read(&rt.state).old_data {
        bail!(
            "the data from before the last upgrade is still kept at {}; first: pm3 db upgrade {name} --finish",
            kept.display()
        );
    }
    let from = rt
        .build
        .as_ref()
        .map(|b| b.version.clone())
        .ok_or_else(|| anyhow!("{name} has no engine build"))?;
    let have = major_of(engine, &from);
    let example = match engine.major_parts() {
        1 => "18",
        _ => "8.4",
    };
    if major_of(engine, to) != to {
        bail!("--to takes a major version of {engine}, such as {example}");
    }
    if compare_versions(to, &have) != Cmp::Greater {
        bail!("{name} runs {engine} {from}: --to must be newer than {have}");
    }
    let req = rt.settings.version_req().map_err(|e| anyhow!("{e}"))?;
    let new_req = match &req {
        VersionReq::Default => VersionReq::Major(to.to_string()),
        r if major_of(engine, r.text().unwrap_or_default()) == to => r.clone(),
        _ => bail!(
            "the file asks for {}: write engine \"{engine} {to}\" there, run pm3 up, then this again",
            rt.settings.engine_text()
        ),
    };
    let size = dir_size(&rt.data);
    crate::disk::ensure_room(
        rt.data.parent().unwrap_or(&rt.data),
        size + size / 10 + (64 << 20),
        "the data from before the upgrade",
    )?;
    let store = Store::new(&pm3_common::paths::pm3_home_dir());
    let new = store
        .ensure(
            engine,
            &new_req,
            None,
            &Platform::detect(),
            &variant_of(&rt.settings),
        )
        .await?;
    #[allow(unused_mut)]
    let mut backed = false;
    #[cfg(feature = "backups")]
    if let Some(block) = rt.settings.backups.first() {
        let r = super::backup::run(rt, block).await?;
        if !r.ok {
            bail!(
                "the backup before the upgrade failed ({}); nothing was changed",
                r.error.unwrap_or_default()
            );
        }
        log(&rt.state, &format!("backup {} made", r.id));
        backed = true;
    }
    if !backed && !yes {
        bail!(
            "{name} has no backup block, so no backup is made first (the data from before is kept until --finish); to go on: pm3 db upgrade {name} --to {to} --yes"
        );
    }
    let mut state = State::read(&rt.state);
    state.upgrade_to = Some(to.to_string());
    state.upgrade_error = None;
    state.write(&rt.state)?;
    let limit = Duration::from_secs(3600);
    if let Err(e) = super::update::restart_and_wait(rt, to, limit, true).await {
        let state = State::read(&rt.state);
        if state.upgrade_error.is_some() {
            // The move failed and it runs the old version again.
            bail!("{e:#}; {name} runs {engine} {from} as before");
        }
        return rollback(rt, &from, to, &format!("{e:#}")).await;
    }
    let now = super::runtime(name).ok_or_else(|| anyhow!("{name} is gone"))?;
    let version = now
        .build
        .as_ref()
        .map(|b| b.version.clone())
        .unwrap_or(new.version);
    after(&now).await;
    let kept = State::read(&rt.state)
        .old_data
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let text = format!("{engine} {from} → {version}");
    log(&rt.state, &format!("upgraded: {text}"));
    notices::event(name, Level::Info, &format!("upgraded: {text}"), None);
    Ok(format!(
        "upgraded: {text}; the data from before is kept at {kept} until: pm3 db upgrade {name} --finish"
    ))
}

/// What the engine wants after it opened the moved data.
async fn after(rt: &Runtime) {
    match rt.engine {
        Engine::Mariadb => {
            let Ok(mut cmd) = rt.tool("mariadb-upgrade") else {
                return;
            };
            cmd.arg(format!(
                "--defaults-file={}",
                super::mysql::client_file(rt).display()
            ));
            match cmd.output().await {
                Ok(o) => log(
                    &rt.state,
                    &format!(
                        "mariadb-upgrade: {}{}",
                        String::from_utf8_lossy(&o.stdout).trim(),
                        String::from_utf8_lossy(&o.stderr).trim()
                    ),
                ),
                Err(e) => log(&rt.state, &format!("mariadb-upgrade: {e}")),
            }
        }
        Engine::Mongodb => {
            // The data takes on the new series: only then may it not go back.
            let series = rt
                .build
                .as_ref()
                .map(|b| major_of(rt.engine, &b.version))
                .unwrap_or_default();
            let r = super::mongodb::set_feature_version(rt, &series).await;
            log(
                &rt.state,
                &match r {
                    Ok(()) => format!("featureCompatibilityVersion {series}"),
                    Err(e) => format!("featureCompatibilityVersion {series}: {e:#}"),
                },
            );
        }
        Engine::Postgres => {
            // Planner statistics, in the background.
            let Ok(mut cmd) = rt.tool("vacuumdb") else {
                return;
            };
            cmd.args(["--all", "--analyze-in-stages", "-h"])
                .arg(rt.run_dir())
                .args(["-p", &rt.port.unwrap_or(5432).to_string()])
                .args(["-U", &rt.owner.name])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            if let Ok(mut child) = cmd.spawn() {
                tokio::spawn(async move {
                    let _ = child.wait().await;
                });
            }
        }
        _ => {}
    }
}

/// The new version did not come up: the data from before goes back, and
/// the old version starts on it.
async fn rollback(rt: &Runtime, from: &str, to: &str, why: &str) -> anyhow::Result<String> {
    let name = rt.name.clone();
    log(
        &rt.state,
        &format!("{to} did not come up ({why}); back to {from}"),
    );
    let mut state = State::read(&rt.state);
    let Some(kept) = state.old_data.clone() else {
        bail!("{to} did not come up: {why}");
    };
    let stop = name.clone();
    crate::process_runner::runner::ask(|reply| {
        crate::command_handler::commands::RunnerCommand::Stop {
            stop_programs: vec![stop],
            reply,
        }
    })
    .await?;
    let failed = sibling(&rt.data, &format!("failed-{to}"));
    let _ = std::fs::remove_dir_all(&failed);
    std::fs::rename(&rt.data, &failed)?;
    std::fs::rename(&kept, &rt.data)?;
    state.version = Some(from.to_string());
    state.build = None;
    state.old_data = None;
    state.upgrade_to = None;
    state.write(&rt.state)?;
    let back = super::update::restart_and_wait(rt, from, Duration::from_secs(300), false).await;
    let now = match &back {
        Ok(()) => format!("back on {from}"),
        Err(e) => format!("and {from} did not come back either: {e:#}"),
    };
    notices::raise(
        &format!("upgrade:{name}"),
        &name,
        Level::Critical,
        &format!("the upgrade to {to} failed ({why}); {now}"),
        Some(&format!(
            "what {to} left is at {}; the log: {}",
            failed.display(),
            rt.state.join("upgrade.log").display()
        )),
    );
    bail!(
        "{to} did not come up ({why}); {now}; what it left is at {}",
        failed.display()
    )
}

/// `pm3 db upgrade DB --finish`: the data from before goes.
pub fn finish(rt: &Runtime) -> anyhow::Result<String> {
    let mut state = State::read(&rt.state);
    let Some(kept) = state.old_data.take() else {
        bail!("{} keeps no data from before an upgrade", rt.name);
    };
    let size = dir_size(&kept);
    if kept.exists() {
        std::fs::remove_dir_all(&kept)
            .map_err(|e| anyhow!("cannot remove {}: {e}", kept.display()))?;
    }
    state.write(&rt.state)?;
    log(&rt.state, &format!("removed {}", kept.display()));
    Ok(format!(
        "removed {} ({})",
        kept.display(),
        crate::disk::human(size)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(version: &str, marker: Option<&str>) -> State {
        State {
            version: Some(version.into()),
            upgrade_to: marker.map(Into::into),
            ..Default::default()
        }
    }

    #[test]
    fn another_major_in_the_file_keeps_the_data_version() {
        let mut s = state("17.12", None);
        let (req, from) = pin(
            "t-pin-a",
            Engine::Postgres,
            VersionReq::Major("18".into()),
            &mut s,
        );
        assert_eq!(req, VersionReq::Exact("17.12".into()));
        assert_eq!(from, None);
        assert!(notices::is_active("upgrade:t-pin-a"));
    }

    #[test]
    fn the_command_moves_it() {
        let mut s = state("17.12", Some("18"));
        let (req, from) = pin(
            "t-pin-b",
            Engine::Postgres,
            VersionReq::Major("18".into()),
            &mut s,
        );
        assert_eq!(req, VersionReq::Major("18".into()));
        assert_eq!(from.as_deref(), Some("17.12"));
        assert_eq!(s.upgrade_to, None);
        // No version in the file: the command says which.
        let mut s = state("8.1.13", Some("9"));
        let (req, from) = pin("t-pin-c", Engine::Valkey, VersionReq::Default, &mut s);
        assert_eq!(req, VersionReq::Major("9".into()));
        assert_eq!(from.as_deref(), Some("8.1.13"));
    }

    #[test]
    fn never_down_and_same_major_passes() {
        let mut s = state("18.7", Some("17"));
        let (req, from) = pin(
            "t-pin-d",
            Engine::Postgres,
            VersionReq::Major("17".into()),
            &mut s,
        );
        assert_eq!(req, VersionReq::Exact("18.7".into()));
        assert_eq!(from, None);
        let mut s = state("8.4.6", None);
        let (req, _) = pin(
            "t-pin-e",
            Engine::Mysql,
            VersionReq::Exact("8.4.8".into()),
            &mut s,
        );
        assert_eq!(req, VersionReq::Exact("8.4.8".into()));
    }

    #[test]
    fn kept_next_to_the_data() {
        assert_eq!(
            sibling(Path::new("/d/shop/db"), "old-17"),
            PathBuf::from("/d/shop/db.old-17")
        );
    }
}
