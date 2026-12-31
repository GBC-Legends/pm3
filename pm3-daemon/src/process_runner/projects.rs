//! Projects (`pm3 up`, `pm3 down`), clusters (`pm3 scale`, `pm3 reload`).
//!
//! A project is the set of entities brought up from one file. What it had at
//! its last `up` is kept in `~/.pm3/projects/NAME.kdl`; its entities are
//! those whose definition says `project "NAME"`.

use super::env_file;
use super::pm3_process::{PmProcess, RestartReason};
use super::runner::{ProcessRunner, batch_reply, forget, outcome};
use crate::metrics::metrics_service::MetricsService;
use crate::utils::pm3_safe_cfg_handler::{Problems, Staged, configs_dir, save_config};
use pm3_common::config::{Kind, MAX_INSTANCES};
use pm3_common::daemon_files::ProjectManifest;
use pm3_common::protocol::{ErrorReport, JobAction, TargetOutcome};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::oneshot;

pub(crate) fn projects_dir() -> PathBuf {
    crate::utils::pm3_safe_dir::pm3_home_dir_safe().join("projects")
}

/// Prepares `~/.pm3/projects/NAME.kdl`.
pub(crate) fn stage_manifest(m: &ProjectManifest) -> std::io::Result<Staged> {
    let dir = projects_dir();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}.kdl", m.name));
    Staged::write(
        path.clone(),
        path.with_extension("kdl.tmp"),
        &m.render(),
        false,
    )
}

pub(crate) fn remove_manifest(project: &str) {
    let path = projects_dir().join(format!("{project}.kdl"));
    if let Err(e) = std::fs::remove_file(&path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!("[pm3] cannot remove {}: {e}", path.display());
    }
}

/// The projects that cannot be started whole at boot: one of their saved
/// definitions is invalid, or one of the entities their manifest lists is
/// missing.
pub(crate) fn broken(problems: &Problems) -> HashSet<String> {
    let mut out = HashSet::new();
    let Ok(entries) = std::fs::read_dir(projects_dir()) else {
        return out;
    };
    let configs = configs_dir();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "kdl") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(m) = ProjectManifest::parse(&text) else {
            eprintln!(
                "[pm3] {} is not a project manifest; ignored",
                path.display()
            );
            continue;
        };
        for name in &m.entities {
            let file = configs.join(format!("{name}.kdl"));
            if !file.exists() || problems.iter().any(|(p, _)| *p == file) {
                eprintln!(
                    "[pm3] project {} is not started: the definition of {name} is missing or invalid ({})",
                    m.name,
                    file.display()
                );
                out.insert(m.name.clone());
                break;
            }
        }
    }
    out
}

/// The instances each project file asked for at its last `up`:
/// (project, cluster) -> instances.
pub(crate) fn declared() -> std::collections::HashMap<(String, String), u32> {
    let mut out = std::collections::HashMap::new();
    let Ok(entries) = std::fs::read_dir(projects_dir()) else {
        return out;
    };
    for entry in entries.flatten() {
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        if let Ok(m) = ProjectManifest::parse(&text) {
            for (name, n) in m.instances {
                out.insert((m.name.clone(), name), n);
            }
        }
    }
    out
}

/// Entity names in the order to start them: each layer only depends on
/// those before it. Names a dependency outside `deps` points to are ignored
/// (already running, or not part of this change).
pub(crate) fn layers(deps: &[(String, Vec<String>)]) -> Vec<Vec<String>> {
    let names: HashSet<&str> = deps.iter().map(|(n, _)| n.as_str()).collect();
    let mut done: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    while done.len() < deps.len() {
        let layer: Vec<String> = deps
            .iter()
            .filter(|(n, _)| !done.contains(n))
            .filter(|(_, d)| {
                d.iter()
                    .all(|d| !names.contains(d.as_str()) || done.contains(d))
            })
            .map(|(n, _)| n.clone())
            .collect();
        if layer.is_empty() {
            // A cycle (checked earlier): the rest at once.
            out.push(
                deps.iter()
                    .filter(|(n, _)| !done.contains(n))
                    .map(|(n, _)| n.clone())
                    .collect(),
            );
            break;
        }
        done.extend(layer.iter().cloned());
        out.push(layer);
    }
    out
}

/// `6`, `+2`, `-1` against `current`.
fn scale_count(text: &str, current: u32) -> Result<u32, String> {
    let bad = || format!("'{text}' is not a number of instances; write 6, +2 or -1");
    let n = if let Some(d) = text.strip_prefix('+') {
        current.saturating_add(d.parse::<u32>().map_err(|_| bad())?)
    } else if let Some(d) = text.strip_prefix('-') {
        let d = d.parse::<u32>().map_err(|_| bad())?;
        current
            .checked_sub(d)
            .ok_or_else(|| format!("it has {current} instances; it cannot lose {d}"))?
    } else {
        text.parse::<u32>().map_err(|_| bad())?
    };
    if n == 0 {
        return Err("a cluster keeps at least one instance; stop it instead: pm3 stop NAME".into());
    }
    if n > MAX_INSTANCES {
        return Err(format!("at most {MAX_INSTANCES} instances"));
    }
    Ok(n)
}

impl ProcessRunner {
    /// Entities of a project, in list order, by entity.
    async fn project_entities(&self, project: &str) -> Vec<(u64, Vec<Arc<PmProcess>>)> {
        let copies = self.find(&format!("@{project}")).await;
        Self::entities(&copies)
    }

    pub(super) async fn down(
        &mut self,
        project: String,
        delete: bool,
        reply: oneshot::Sender<anyhow::Result<String>>,
    ) {
        let entities = self.project_entities(&project).await;
        if entities.is_empty() {
            let _ = reply.send(Err(self.not_found(&format!("@{project}")).await.into()));
            return;
        }
        // Dependents first: the layers backwards.
        let mut deps = Vec::new();
        for (_, copies) in &entities {
            let cfg = copies[0].config().await;
            deps.push((cfg.proc_name.clone(), cfg.dependencies()));
        }
        let mut order = layers(&deps);
        order.reverse();
        let dir = configs_dir();
        let mut groups: Vec<Vec<Arc<PmProcess>>> = Vec::new();
        for layer in order {
            let mut group = Vec::new();
            for name in layer {
                for (_, copies) in &entities {
                    if *copies[0].proc_name == *name {
                        group.extend(copies.iter().cloned());
                    }
                }
            }
            for p in &group {
                p.set_desired_active(false).await;
            }
            groups.push(group);
        }
        if delete {
            for (_, copies) in &entities {
                crate::utils::pm3_safe_cfg_handler::remove_config(&copies[0].proc_name, &dir);
            }
            remove_manifest(&project);
            self.processes
                .retain(|p| !entities.iter().any(|(id, _)| *id == p.id));
        } else {
            // The stop is kept: a reboot leaves the project down.
            for (_, copies) in &entities {
                let cfg = copies[0].config().await;
                if let Err(e) = save_config(&cfg, &dir) {
                    eprintln!("[pm3] cannot save {}: {e:#}", cfg.proc_name);
                }
            }
        }
        let subs = self.subs_sender.clone();
        tokio::spawn(async move {
            let mut results: Vec<TargetOutcome> = Vec::new();
            for group in groups {
                let mut set = tokio::task::JoinSet::new();
                for p in group {
                    let subs = subs.clone();
                    set.spawn(async move {
                        let started = std::time::Instant::now();
                        let mut o = outcome(&p.display_name(), Some(&p));
                        match p.terminate(None).await {
                            Ok(was) => {
                                o.note =
                                    Some(if was { "stopped" } else { "was not running" }.into());
                            }
                            Err(e) => o.error = Some(ErrorReport::new(format!("{e:#}"))),
                        }
                        if delete {
                            forget(&subs, p.idx).await;
                            if p.instance.unwrap_or(0) == 0 {
                                env_file::remove(&p.proc_name);
                            }
                        }
                        o.ms = started.elapsed().as_millis() as u64;
                        o
                    });
                }
                while let Some(Ok(o)) = set.join_next().await {
                    results.push(o);
                }
            }
            let action = if delete { "deleted" } else { "stopped" };
            let _ = reply.send(Ok(batch_reply(action, results)));
        });
    }

    pub(super) async fn scale(
        &mut self,
        target: String,
        count: String,
        reply: oneshot::Sender<anyhow::Result<String>>,
    ) {
        let copies = self.find(&target).await;
        let Some(first) = copies.first().cloned() else {
            let _ = reply.send(Err(self.not_found(&target).await.into()));
            return;
        };
        let cfg = first.config().await;
        if cfg.kind != Kind::Cluster {
            let _ = reply.send(Err(ErrorReport::new(format!(
                "{} is a {}, not a cluster",
                first.proc_name, cfg.kind
            ))
            .hint(format!(
                "in its project file write: cluster \"{}\" {{ instances 2 ... }}, then pm3 up",
                first.proc_name
            ))
            .into()));
            return;
        }
        let all: Vec<Arc<PmProcess>> = self
            .processes
            .iter()
            .filter(|p| p.id == first.id)
            .cloned()
            .collect();
        let current = all.len() as u32;
        let n = match scale_count(&count, current) {
            Ok(n) => n,
            Err(e) => {
                let _ = reply.send(Err(ErrorReport::new(e).into()));
                return;
            }
        };
        if let Some(port) = cfg.port
            && u32::from(port) + n - 1 > u32::from(u16::MAX)
        {
            let _ = reply.send(Err(ErrorReport::new(format!(
                "port {port} + {} instances goes past 65535",
                n
            ))
            .into()));
            return;
        }
        let mut cfg = cfg;
        cfg.instances = n;
        cfg.instance = None;
        if let Err(e) = save_config(&cfg, &configs_dir()) {
            let _ = reply.send(Err(e));
            return;
        }
        for p in &all {
            p.set_instances(n).await;
        }
        let mut added = Vec::new();
        for k in current..n {
            let p = Arc::new(PmProcess::new_instance(cfg.clone(), first.id, k));
            if let Err(e) = MetricsService::sync_new_process(p.metrics_entry().await).await {
                eprintln!("[pm3] metrics registration failed: {e}");
            }
            self.processes.push(Arc::clone(&p));
            added.push(p);
        }
        let removed: Vec<Arc<PmProcess>> = all
            .iter()
            .filter(|p| p.instance.unwrap_or(0) >= n)
            .cloned()
            .collect();
        self.processes
            .retain(|p| !removed.iter().any(|r| r.idx == p.idx));
        let subs = self.subs_sender.clone();
        let active = cfg.active;
        tokio::spawn(async move {
            let mut results = Vec::new();
            for p in added {
                let started = std::time::Instant::now();
                let mut o = outcome(&p.display_name(), Some(&p));
                if active {
                    match p.awake().await {
                        Ok(()) => o.note = Some("added and started".into()),
                        Err(e) => o.error = Some(ErrorReport::new(format!("{e:#}"))),
                    }
                } else {
                    o.note = Some("added; not started (the cluster is stopped)".into());
                }
                o.ms = started.elapsed().as_millis() as u64;
                results.push(o);
            }
            for p in removed.into_iter().rev() {
                let started = std::time::Instant::now();
                let mut o = outcome(&p.display_name(), Some(&p));
                p.set_desired_active(false).await;
                match p.terminate(None).await {
                    Ok(_) => o.note = Some("stopped and removed".into()),
                    Err(e) => o.error = Some(ErrorReport::new(format!("{e:#}"))),
                }
                forget(&subs, p.idx).await;
                o.ms = started.elapsed().as_millis() as u64;
                results.push(o);
            }
            let _ = reply.send(Ok(batch_reply(&format!("scaled to {n}"), results)));
        });
    }

    /// Restarts one copy at a time; each waits for the one before to be
    /// ready. A copy that does not get ready stops the reload there.
    pub(super) async fn reload(
        &mut self,
        programs: Vec<String>,
        reply: oneshot::Sender<anyhow::Result<String>>,
    ) {
        let (procs, mut missing) = self.resolve(&programs).await;
        tokio::spawn(async move {
            let mut results = Vec::new();
            let mut failed: Option<String> = None;
            for p in procs {
                let mut o = outcome(&p.display_name(), Some(&p));
                if let Some(f) = &failed {
                    o.error = Some(
                        ErrorReport::new("not restarted: the reload stopped")
                            .detail("because", f.clone()),
                    );
                    results.push(o);
                    continue;
                }
                if p.is_job().await {
                    o.note = Some("a job: nothing runs to reload".into());
                    results.push(o);
                    continue;
                }
                let started = std::time::Instant::now();
                p.set_desired_active(true).await;
                let r = async {
                    p.cycle(None, RestartReason::Reload).await?;
                    p.wait_ready().await
                }
                .await;
                match r {
                    Ok(()) => o.note = Some("restarted; ready".into()),
                    Err(e) => {
                        failed = Some(format!("{e:#}"));
                        o.error = Some(ErrorReport::new(format!("{e:#}")).hint(
                            "the copies after it still run the old version; see: pm3 logs NAME",
                        ));
                    }
                }
                o.ms = started.elapsed().as_millis() as u64;
                results.push(o);
            }
            results.append(&mut missing);
            let _ = reply.send(Ok(batch_reply("reloaded", results)));
        });
    }

    pub(super) async fn job(
        &mut self,
        action: JobAction,
        target: String,
        reply: oneshot::Sender<anyhow::Result<String>>,
    ) {
        let copies = self.find(&target).await;
        let Some(p) = copies.first().cloned() else {
            let _ = reply.send(Err(self.not_found(&target).await.into()));
            return;
        };
        let kind = p.config().await.kind;
        if kind != Kind::Job {
            let _ = reply.send(Err(ErrorReport::new(format!(
                "{} is a {kind}, not a job",
                p.proc_name
            ))
            .into()));
            return;
        }
        super::jobs::handle(p, action, reply);
    }

    pub(super) async fn db(
        &mut self,
        action: pm3_common::protocol::DbAction,
        target: String,
        reveal: bool,
        arg: Option<String>,
        from: Option<String>,
        reply: oneshot::Sender<anyhow::Result<String>>,
    ) {
        let copies = self.find(&target).await;
        let Some(p) = copies.first().cloned() else {
            let _ = reply.send(Err(self.not_found(&target).await.into()));
            return;
        };
        let cfg = p.config().await;
        if cfg.kind != Kind::Database {
            let _ = reply.send(Err(ErrorReport::new(format!(
                "{} is a {}, not a database",
                p.proc_name, cfg.kind
            ))
            .into()));
            return;
        }
        // Those that use it, to restart after a new password.
        let mut users = Vec::new();
        for q in &self.processes {
            let c = q.config().await;
            if c.project == cfg.project
                && c.uses.iter().any(|u| *u.name == *cfg.proc_name)
                && !users.contains(&c.proc_name.to_string())
            {
                users.push(c.proc_name.to_string());
            }
        }
        tokio::spawn(async move {
            let result = crate::databases::commands::run(action, &cfg, reveal, arg, from)
                .await
                .and_then(|out| {
                    let mut v: serde_json::Value = serde_json::from_str(&out)?;
                    v["users"] = serde_json::json!(users);
                    Ok(v.to_string())
                })
                .map_err(|e| {
                    ErrorReport::new(format!("pm3 db: {}", cfg.proc_name))
                        .detail("because", format!("{e:#}"))
                        .into()
                });
            let _ = reply.send(result);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(n: &str, deps: &[&str]) -> (String, Vec<String>) {
        (n.into(), deps.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn layers_follow_dependencies() {
        let l = layers(&[
            d("web", &["api"]),
            d("api", &["db", "migrate"]),
            d("db", &[]),
            d("migrate", &["db"]),
            d("worker", &["outside"]),
        ]);
        assert_eq!(
            l,
            vec![
                vec!["db".to_string(), "worker".into()],
                vec!["migrate".into()],
                vec!["api".into()],
                vec!["web".into()]
            ]
        );
    }

    #[test]
    fn scale_counts() {
        assert_eq!(scale_count("6", 4), Ok(6));
        assert_eq!(scale_count("+2", 4), Ok(6));
        assert_eq!(scale_count("-1", 4), Ok(3));
        assert!(scale_count("-4", 4).is_err());
        assert!(scale_count("-5", 4).is_err());
        assert!(scale_count("x", 4).is_err());
        assert!(scale_count("2000", 4).is_err());
    }
}
