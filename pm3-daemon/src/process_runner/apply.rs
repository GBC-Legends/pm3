//! `pm3 apply`: makes the processes of one infra file match it.
//!
//! The CLI sends the whole file, checked and with absolute paths. Here it is
//! compared with what pm3 has, then either only reported (`--dry-run`) or
//! carried out in this order:
//!
//! 1. every new definition and `.env` is written next to its final place and
//!    synced; if one cannot be written, nothing has changed;
//! 2. they are renamed into place, so a reboot from here on brings back the
//!    new set;
//! 3. the applications are started, restarted or stopped, off the dispatch
//!    loop.
//!
//! A process belongs to the file it was applied from (`infra-file` in its
//! definition). Those of other files, and those started by hand, are never
//! changed or deleted; if the file wants one of their names, nothing is
//! applied unless `adopt` is set.

use super::runner::{ProcessRunner, batch, forget};
use super::{env_file, idx};
use crate::metrics::metrics_service::MetricsService;
use crate::models::pm3_config::PmProcessConfig;
use crate::process_runner::pm3_process::{PmProcess, RestartReason};
use crate::utils::pm3_safe_cfg_handler::{
    Staged, configs_dir, recover_interrupted_save, remove_config, stage_config, sync_dir,
};
use pm3_common::kdl_config::settings_of;
use pm3_common::protocol::{
    ApplyReply, ApplyRequest, BatchReply, EnvChange, ErrorReport, PlanChange, PlanEntry,
    SettingChange,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::oneshot;

/// What to do with the application once the files are in place.
#[derive(Clone, Copy)]
enum Step {
    Create,
    /// Stop it, allowing the time its previous definition allowed, then
    /// start the current definition.
    Restart(Duration),
    Stop(Duration),
    Start,
    Remove,
    /// Only pm3's own records change.
    Record,
}

/// A process of the file, next to the one pm3 has under that name.
struct Wanted {
    config: PmProcessConfig,
    env: BTreeMap<String, String>,
    existing: Option<Arc<PmProcess>>,
    entry: PlanEntry,
    step: Option<Step>,
}

fn setting_changes(current: &PmProcessConfig, wanted: &PmProcessConfig) -> Vec<SettingChange> {
    settings_of(current)
        .into_iter()
        .zip(settings_of(wanted))
        .filter(|(from, to)| from != to)
        .map(|((setting, from), (_, to))| SettingChange {
            setting: setting.to_string(),
            from,
            to,
        })
        .collect()
}

fn env_change(current: &BTreeMap<String, String>, wanted: &BTreeMap<String, String>) -> EnvChange {
    let mut change = EnvChange::default();
    for (key, value) in wanted {
        match current.get(key) {
            None => change.added.push(key.clone()),
            Some(old) if old != value => change.changed.push(key.clone()),
            Some(_) => {}
        }
    }
    change.removed = current
        .keys()
        .filter(|k| !wanted.contains_key(*k))
        .cloned()
        .collect();
    change
}

fn owner(infra_file: Option<&Path>) -> String {
    match infra_file {
        None => "it was started by hand".into(),
        Some(file) if file.exists() => format!("it belongs to {}", file.display()),
        Some(file) => format!("it belongs to {} (no longer there)", file.display()),
    }
}

/// Requests come from this account's CLI, but the files written from them
/// decide what runs at boot: check them like files.
fn check(req: &ApplyRequest) -> Result<(), ErrorReport> {
    let mut report = ErrorReport::new("the infra file is not valid; nothing was changed");
    if !req.infra_file.is_absolute() {
        report = report.detail("infra file", "its path must be absolute");
    }
    let mut names = HashSet::new();
    for cfg in &req.processes {
        for problem in cfg.problems() {
            report = report.detail(&cfg.proc_name, problem);
        }
        if !names.insert(&cfg.proc_name) {
            report = report.detail(&cfg.proc_name, "is defined twice");
        }
    }
    if req.processes.is_empty() {
        report = report.detail("infra file", "it has no processes");
    }
    if report.details.is_empty() {
        Ok(())
    } else {
        Err(report)
    }
}

impl ProcessRunner {
    pub(super) async fn apply(
        &mut self,
        req: ApplyRequest,
        reply: oneshot::Sender<anyhow::Result<String>>,
    ) {
        match self.plan_and_commit(req).await {
            Ok((plan, None)) => {
                let _ = reply.send(json(&ApplyReply {
                    plan,
                    applied: None,
                }));
            }
            Ok((plan, Some(steps))) => {
                let subs = self.subs_sender.clone();
                let by_id: HashMap<u64, Step> = steps.iter().map(|(p, s)| (p.idx, *s)).collect();
                let procs = steps.into_iter().map(|(p, _)| p).collect();
                let results = batch(procs, move |p| {
                    let step = by_id[&p.idx];
                    let subs = subs.clone();
                    async move {
                        let note = match step {
                            Step::Create if !p.config().await.active => {
                                "created; not started (active #false)"
                            }
                            Step::Create => {
                                p.awake().await?;
                                "created and started"
                            }
                            Step::Restart(grace) => {
                                p.cycle(Some(grace), RestartReason::Apply).await?;
                                "restarted"
                            }
                            Step::Start => {
                                p.cycle(None, RestartReason::Apply).await?;
                                "was not running; started"
                            }
                            Step::Stop(grace) => {
                                p.terminate(Some(grace)).await?;
                                "stopped (active #false)"
                            }
                            Step::Remove => {
                                p.terminate(None).await?;
                                forget(&subs, p.idx).await;
                                env_file::remove(&p.proc_name);
                                "deleted"
                            }
                            Step::Record => "updated; not restarted",
                        };
                        Ok(Some(note.to_string()))
                    }
                });
                tokio::spawn(async move {
                    let applied = BatchReply {
                        action: "applied".into(),
                        results: results.await,
                    };
                    let _ = reply.send(json(&ApplyReply {
                        plan,
                        applied: Some(applied),
                    }));
                });
            }
            Err(e) => {
                let _ = reply.send(Err(e));
            }
        }
    }

    /// Compares, writes the files and updates the process list. Returns the
    /// plan and, unless it is a dry run, what is left to do per process.
    #[allow(clippy::type_complexity)]
    async fn plan_and_commit(
        &mut self,
        req: ApplyRequest,
    ) -> anyhow::Result<(Vec<PlanEntry>, Option<Vec<(Arc<PmProcess>, Step)>>)> {
        check(&req)?;
        let mut wanted = Vec::with_capacity(req.processes.len());
        let mut taken = Vec::new();
        for mut config in req.processes {
            let from_file = std::mem::take(&mut config.env);
            config.id = None;
            config.infra_file = Some(req.infra_file.clone());
            let existing = self
                .processes
                .iter()
                .find(|p| *p.proc_name == *config.proc_name)
                .cloned();
            if let Some(p) = &existing {
                let current = p.config().await;
                if current.infra_file != config.infra_file && !req.adopt {
                    taken.push((
                        format!("{} ({})", p.proc_name, p.idx),
                        owner(current.infra_file.as_deref()),
                    ));
                    continue;
                }
            }
            wanted.push(self.compare(config, from_file, existing, req.restart).await);
        }
        // Two processes writing the same log files would mix them up.
        for w in &wanted {
            let Some(dir) = &w.config.log_dir else {
                continue;
            };
            for p in &self.processes {
                if *p.proc_name == *w.config.proc_name
                    || wanted.iter().any(|o| *o.config.proc_name == *p.proc_name)
                {
                    continue;
                }
                if p.config().await.log_dir.as_ref() == Some(dir) {
                    return Err(ErrorReport::new(
                        "two processes would share log files; nothing was changed",
                    )
                    .detail(&w.config.proc_name, format!("log-dir {}", dir.display()))
                    .detail(
                        format!("{} ({})", p.proc_name, p.idx),
                        "already writes its logs there",
                    )
                    .hint("give each process its own log-dir")
                    .into());
                }
            }
        }
        if !taken.is_empty() {
            let mut report = ErrorReport::new(format!(
                "{} already taken; nothing was changed",
                if taken.len() == 1 {
                    "a process name is".to_string()
                } else {
                    format!("{} process names are", taken.len())
                }
            ));
            report.details = taken;
            return Err(report
                .hint("if they are the same processes, let this file take them over: pm3 apply --adopt (add --dry-run to see what would change)")
                .hint("if not, use other names in the infra file, or remove the old ones: pm3 delete NAME")
                .into());
        }

        let mut plan: Vec<PlanEntry> = wanted.iter().map(|w| w.entry.clone()).collect();
        let mut gone = Vec::new();
        for p in &self.processes {
            let mine = p.config().await.infra_file.as_ref() == Some(&req.infra_file);
            if !mine || wanted.iter().any(|w| w.entry.name == *p.proc_name) {
                continue;
            }
            plan.push(PlanEntry {
                name: p.proc_name.to_string(),
                id: Some(p.idx),
                change: if req.prune {
                    PlanChange::Remove
                } else {
                    PlanChange::Orphan
                },
                restart: false,
                settings: Vec::new(),
                env: EnvChange::default(),
                env_file: None,
                env_keys: Vec::new(),
                note: None,
            });
            if req.prune {
                gone.push(Arc::clone(p));
            }
        }
        if req.dry_run {
            return Ok((plan, None));
        }

        // 1. Everything on disk, not in place yet.
        let dir = configs_dir();
        let staged = stage_all(&mut wanted, &dir).map_err(|e| {
            ErrorReport::new("cannot write the new definitions; nothing was changed")
                .detail("cause", format!("{e:#}"))
                .hint("check that ~/.pm3 is writable by this user and the disk is not full")
        })?;
        // 2. In place: from here on a reboot starts the new set.
        for file in staged {
            let path = file.path().display().to_string();
            file.commit().map_err(|e| {
                ErrorReport::new("could not put every new definition in place; no process was restarted")
                    .detail("file", path)
                    .detail("cause", e)
                    .hint("each file is still either the old or the new one; fix the cause and run pm3 apply again")
            })?;
        }
        for p in &gone {
            remove_config(&p.proc_name, &dir);
        }
        sync_dir(&dir);

        // 3. The process list; the applications follow in the background.
        let mut steps = Vec::new();
        for w in wanted {
            let process = match w.existing {
                Some(p) => {
                    if w.step.is_some() {
                        p.set_config(w.config).await;
                    }
                    p
                }
                None => {
                    let p = Arc::new(PmProcess::new(
                        w.config.clone(),
                        w.config.id.unwrap_or_else(idx::alloc_id),
                    ));
                    if let Err(e) =
                        MetricsService::sync_new_process((p.idx, p.proc_name.to_string())).await
                    {
                        eprintln!("[pm3] metrics registration failed: {e}");
                    }
                    self.processes.push(Arc::clone(&p));
                    p
                }
            };
            if let Some(step) = w.step {
                steps.push((process, step));
            }
        }
        self.processes
            .retain(|p| !gone.iter().any(|g| g.idx == p.idx));
        for p in gone {
            p.set_desired_active(false).await;
            steps.push((p, Step::Remove));
        }
        Ok((plan, Some(steps)))
    }

    async fn compare(
        &self,
        mut config: PmProcessConfig,
        from_file: BTreeMap<String, String>,
        existing: Option<Arc<PmProcess>>,
        restart: bool,
    ) -> Wanted {
        let mut entry = PlanEntry {
            name: config.proc_name.clone(),
            id: None,
            change: PlanChange::Create,
            restart: config.active,
            settings: Vec::new(),
            env: EnvChange::default(),
            env_file: config.env_file.clone(),
            env_keys: from_file.keys().cloned().collect(),
            note: None,
        };
        let env = env_file::with_base(from_file);
        let Some(p) = existing else {
            return Wanted {
                config,
                env,
                existing: None,
                entry,
                step: Some(Step::Create),
            };
        };

        let current = p.config().await;
        config.id = Some(p.idx);
        entry.id = Some(p.idx);
        entry.settings = setting_changes(&current, &config);
        entry.env = env_change(&env_file::read_or_empty(&config.proc_name), &env);
        // Being taken over changes nothing for the application itself.
        let differs =
            entry.settings.iter().any(|c| c.setting != "infra-file") || !entry.env.is_empty();
        let grace = Duration::from_millis(current.kill_timeout_ms);
        let stalled = p.stalled().await;
        let step = if differs {
            if config.active {
                Some(Step::Restart(grace))
            } else if current.active {
                Some(Step::Stop(grace))
            } else {
                Some(Step::Record)
            }
        } else if let Some(status) = stalled {
            entry.note = Some(format!("{status}; will be started"));
            Some(Step::Start)
        } else if restart && config.active {
            entry.note = Some("restarted because of --restart".into());
            Some(Step::Restart(grace))
        } else if !entry.settings.is_empty() {
            Some(Step::Record)
        } else {
            None
        };
        entry.change = if differs || !entry.settings.is_empty() {
            PlanChange::Update
        } else {
            PlanChange::Unchanged
        };
        entry.restart = matches!(step, Some(Step::Restart(_) | Step::Start));
        Wanted {
            config,
            env,
            existing: Some(p),
            entry,
            step,
        }
    }
}

/// Writes the files that are not on disk as they should be. That includes
/// definitions of unchanged processes that were never saved, or saved in
/// another state: after `apply` all of them survive a reboot.
fn stage_all(wanted: &mut [Wanted], dir: &Path) -> anyhow::Result<Vec<Staged>> {
    recover_interrupted_save(dir)?;
    std::fs::create_dir_all(dir)?;
    let mut staged = Vec::new();
    for w in wanted {
        if w.existing.is_none() {
            w.config.id = Some(idx::alloc_id());
        }
        // An unchanged process may still have been created but not have its file.
        if w.existing.is_none() || !w.entry.env.is_empty() {
            staged.push(env_file::stage(
                &w.config.proc_name,
                &w.env,
                w.config.env_file.as_deref(),
            )?);
        }
        staged.extend(stage_config(&w.config, dir)?);
    }
    Ok(staged)
}

fn json(reply: &ApplyReply) -> anyhow::Result<String> {
    Ok(serde_json::to_string(reply)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(name: &str) -> PmProcessConfig {
        let root = if cfg!(windows) { "C:\\x" } else { "/x" };
        PmProcessConfig::new(name.into(), root.into(), root.into(), vec!["a b".into()])
    }

    #[test]
    fn only_real_differences_are_changes() {
        let mut a = cfg("a");
        let mut b = cfg("a");
        // The daemon's id and an unwritten default are not differences.
        a.id = Some(4);
        b.max_log_size = Some(pm3_common::config::DEFAULT_MAX_LOG_SIZE_MB);
        assert!(setting_changes(&a, &b).is_empty());
        b.exec_args.push("c".into());
        b.kill_timeout_ms = 1;
        let changes = setting_changes(&a, &b);
        assert_eq!(
            changes
                .iter()
                .map(|c| (c.setting.as_str(), c.from.as_str(), c.to.as_str()))
                .collect::<Vec<_>>(),
            [
                ("args", "\"a b\"", "\"a b\" \"c\""),
                ("kill-timeout-ms", "5000", "1")
            ]
        );
    }

    #[test]
    fn env_changes_name_variables_only() {
        let map = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>()
        };
        let old = map(&[("KEPT", "1"), ("NEWVAL", "secret-old"), ("GONE", "x")]);
        let new = map(&[("KEPT", "1"), ("NEWVAL", "secret-new"), ("ADDED", "y")]);
        let change = env_change(&old, &new);
        assert_eq!(change.added, ["ADDED"]);
        assert_eq!(change.changed, ["NEWVAL"]);
        assert_eq!(change.removed, ["GONE"]);
        assert!(!serde_json::to_string(&change).unwrap().contains("secret"));
        assert!(env_change(&old, &old).is_empty());
    }

    #[test]
    fn requests_are_checked_like_files() {
        let root = if cfg!(windows) { "C:\\x" } else { "/x" };
        let mut bad = cfg("b");
        bad.exec_dir = "relative".into();
        let req = |processes| ApplyRequest {
            infra_file: root.into(),
            processes,
            prune: false,
            adopt: false,
            restart: false,
            dry_run: false,
        };
        assert!(check(&req(vec![cfg("a"), cfg("b")])).is_ok());
        assert!(check(&req(vec![])).is_err());
        let report = check(&req(vec![cfg("a"), cfg("a"), bad])).unwrap_err();
        assert_eq!(report.details.len(), 2, "{report:?}");
    }
}
