//! `pm3 engines`: the builds in the store, who uses them, removing the
//! unused ones, reinstalling a changed one.

use super::platform::Platform;
use super::store::{Build, Store};
use crate::databases::{self, State};
use anyhow::bail;
use pm3_common::protocol::EnginesAction;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// At the daemon's start: what interrupted installs left; then once a day
/// the unused builds.
pub fn keep_clean() {
    tokio::spawn(async {
        let mut first = true;
        loop {
            if !first {
                tokio::time::sleep(std::time::Duration::from_secs(86_400)).await;
            }
            let _one = super::store::installing().await;
            let once = first;
            let _ = tokio::task::spawn_blocking(move || {
                let store = Store::new(&pm3_common::paths::pm3_home_dir());
                if once {
                    store.clean_tmp();
                } else if let Err(e) = gc(&store, &Platform::detect()) {
                    eprintln!("[pm3] engines gc: {e:#}");
                }
            })
            .await;
            first = false;
        }
    });
}

/// Carries out `action`: `OK <json>`.
pub async fn run(action: EnginesAction, target: Option<String>) -> anyhow::Result<String> {
    let store = Store::new(&pm3_common::paths::pm3_home_dir());
    let p = Platform::detect();
    let out = match action {
        EnginesAction::Ls => ls(&store, &p),
        EnginesAction::Gc => {
            let _one = super::store::installing().await;
            json!({ "removed": gc(&store, &p)? })
        }
        EnginesAction::Repair => {
            let _one = super::store::installing().await;
            json!({ "repaired": repair(&store, &p, target.as_deref()).await? })
        }
    };
    Ok(out.to_string())
}

/// The databases of the daemons this one can see, by build name: its own
/// (all of `/var/lib/pm3` for root), plus, for root, the builds users'
/// daemons hold in their locks.
fn users(store: &Store, p: &Platform) -> BTreeMap<String, Vec<String>> {
    let tag = p.tag();
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut bases = vec![databases::base_dir()];
    if store.root {
        bases = vec![PathBuf::from("/var/lib/pm3")];
        if let Ok(rd) = std::fs::read_dir("/var/lib/pm3/instances") {
            bases.extend(rd.flatten().map(|d| d.path()));
        }
    }
    for base in bases {
        for (project, name, dir) in database_dirs(&base.join("databases")) {
            let s = State::read(&dir);
            let build = match (s.build, s.engine, s.version) {
                (Some(b), _, _) => b,
                (None, Some(e), Some(v)) => format!("{e}/{v}-{tag}"),
                _ => continue,
            };
            out.entry(build)
                .or_default()
                .push(format!("{project}/{name}"));
        }
    }
    if store.root {
        let mut homes: Vec<PathBuf> = vec![PathBuf::from("/root/.pm3")];
        if let Ok(rd) = std::fs::read_dir("/home") {
            homes.extend(rd.flatten().map(|d| d.path().join(".pm3")));
        }
        for home in homes {
            if home == pm3_common::paths::pm3_home_dir() {
                continue;
            }
            for name in super::lock::Lock::new(&home).names() {
                out.entry(name)
                    .or_default()
                    .push(format!("daemon in {}", home.display()));
            }
        }
    }
    out
}

fn database_dirs(root: &Path) -> Vec<(String, String, PathBuf)> {
    let mut out = Vec::new();
    let Ok(projects) = std::fs::read_dir(root) else {
        return out;
    };
    for p in projects.flatten() {
        let Ok(names) = std::fs::read_dir(p.path()) else {
            continue;
        };
        for n in names.flatten() {
            out.push((
                p.file_name().to_string_lossy().into_owned(),
                n.file_name().to_string_lossy().into_owned(),
                n.path(),
            ));
        }
    }
    out
}

fn size(dir: &Path) -> u64 {
    let mut total = 0;
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    for e in rd.flatten() {
        let Ok(m) = e.path().symlink_metadata() else {
            continue;
        };
        if m.is_dir() {
            total += size(&e.path());
        } else {
            total += m.len();
        }
    }
    total
}

fn check(store: &Store, b: &Build) -> String {
    if !store.lock.knows(&b.name) {
        return "not used here".into();
    }
    match store.lock.check(&b.name, &b.dir) {
        Ok(c) if c.is_empty() => "ok".into(),
        Ok(c) => format!("modified: {}", c.join(", ")),
        Err(e) => format!("{e:#}"),
    }
}

fn ls(store: &Store, p: &Platform) -> serde_json::Value {
    let users = users(store, p);
    let builds: Vec<_> = store
        .all_installed(p)
        .iter()
        .map(|b| {
            json!({
                "name": b.name,
                "engine": b.engine,
                "version": b.version,
                "dir": b.dir,
                "size": size(&b.dir),
                "used_by": users.get(&b.name).cloned().unwrap_or_default(),
                "source": b.source,
                "check": check(store, b),
                "shared": !store.writes(b) || store.root,
            })
        })
        .collect();
    json!({ "platform": p.tag(), "builds": builds })
}

/// Removes the builds no database uses, and what interrupted installs left
/// (the caller holds [`super::store::installing`]). A build installed in the
/// last hour stays: a database may be about to start on it.
pub fn gc(store: &Store, p: &Platform) -> anyhow::Result<Vec<serde_json::Value>> {
    store.clean_tmp();
    let fresh = |b: &Build| {
        std::fs::metadata(b.dir.join("build.json"))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age < std::time::Duration::from_secs(3600))
    };
    let users = users(store, p);
    let used: BTreeSet<&String> = users.keys().collect();
    // This daemon's lock keeps only what its databases use.
    for name in store.lock.names() {
        if !used.contains(&name) && databases::runtime_of_build(&name).is_none() {
            store.lock.forget(&name)?;
        }
    }
    let mut removed = Vec::new();
    for b in store.all_installed(p) {
        if used.contains(&b.name)
            || fresh(&b)
            || !store.writes(&b)
            || databases::runtime_of_build(&b.name).is_some()
        {
            continue;
        }
        let bytes = size(&b.dir);
        store.remove(&b)?;
        removed.push(json!({ "name": b.name, "size": bytes }));
    }
    Ok(removed)
}

/// Installs again the builds that changed since they were installed (or
/// the one named: `postgres/18.7-debian13-amd64`, `postgres 18.7`).
async fn repair(
    store: &Store,
    p: &Platform,
    target: Option<&str>,
) -> anyhow::Result<Vec<serde_json::Value>> {
    let all = store.all_installed(p);
    let wanted: Vec<&Build> = match target {
        Some(t) => {
            let t = t.replace(' ', "/");
            let found: Vec<&Build> = all
                .iter()
                .filter(|b| b.name == t || b.name.starts_with(&format!("{t}-")))
                .collect();
            if found.is_empty() {
                bail!("no build {t} here; see them: pm3 engines ls");
            }
            found
        }
        None => all
            .iter()
            .filter(|b| store.lock.knows(&b.name) && check(store, b) != "ok")
            .collect(),
    };
    let mut out = Vec::new();
    for b in wanted {
        if !store.writes(b) {
            bail!(
                "{} is in the shared store; repair it as root: sudo pm3 engines repair {}",
                b.name,
                b.name
            );
        }
        let new = store.reinstall(b, p).await?;
        out.push(json!({ "name": new.name, "source": new.source }));
    }
    Ok(out)
}
