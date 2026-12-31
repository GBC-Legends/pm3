//! `pm3 up` (and `pm3 apply`): makes the entities of one project file
//! match it.
//!
//! The CLI sends the whole file, checked and with absolute paths. Here it is
//! compared with what pm3 has, then either only reported (`--dry-run`) or
//! carried out in this order:
//!
//! 1. every new definition, `.env` and the project manifest is written next
//!    to its final place and synced; if one cannot be written, nothing has
//!    changed;
//! 2. they are renamed into place, so a reboot from here on brings back the
//!    new set;
//! 3. the applications are started, restarted or stopped, off the dispatch
//!    loop, in layers by `depends-on`: an entity starts once what it depends
//!    on is ready (healthy, or up for its min-uptime). Instances of a
//!    cluster are restarted one at a time.
//!
//! An entity belongs to its project (`project` in its definition). Those of
//! other projects, and those started by hand, are never changed or deleted;
//! if the file wants one of their names, nothing is applied unless `adopt`
//! is set.

use super::projects::{layers, stage_manifest};
use super::runner::{ProcessRunner, forget, outcome};
use super::{env_file, idx};
use crate::metrics::metrics_service::MetricsService;
use crate::models::pm3_config::PmProcessConfig;
use crate::process_runner::pm3_process::{PmProcess, RestartReason};
use crate::utils::pm3_safe_cfg_handler::{
    Staged, configs_dir, recover_interrupted_save, remove_config, stage_config, sync_dir,
};
use pm3_common::config::Kind;
use pm3_common::daemon_files::ProjectManifest;
use pm3_common::format::lines as settings_of;
use pm3_common::protocol::{
    ApplyReply, ApplyRequest, BatchReply, EnvChange, ErrorReport, PlanChange, PlanEntry,
    SettingChange, TargetOutcome,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

/// What to do with the application once the files are in place.
#[derive(Clone, Copy, PartialEq)]
enum Step {
    Create,
    /// Stop it, allowing the time its previous definition allowed, then
    /// start the current definition; instance by instance for a cluster.
    Restart(Duration),
    Stop(Duration),
    Start,
    Remove,
    /// Another kind (process, job, cluster): the old copies go, new ones start.
    Replace(Duration),
    /// Only pm3's own records change, and maybe the number of instances.
    Record,
}

/// An entity of the file, next to what pm3 has under that name.
struct Wanted {
    config: PmProcessConfig,
    env: BTreeMap<String, String>,
    /// Its copies, by instance.
    existing: Vec<Arc<PmProcess>>,
    entry: PlanEntry,
    step: Option<Step>,
}

/// One entity's share of the work after the files are written.
struct Action {
    name: String,
    id: u64,
    kind: Kind,
    depends_on: Vec<String>,
    step: Step,
    /// Copies that stay and are restarted, stopped or started.
    kept: Vec<Arc<PmProcess>>,
    /// New copies, started after `kept`.
    added: Vec<Arc<PmProcess>>,
    /// Copies that go.
    removed: Vec<Arc<PmProcess>>,
    /// Something else waits for it to be ready.
    awaited: bool,
    /// It starts or restarts a process or cluster (not a job, not with
    /// `active #false`).
    starts: bool,
    /// The jobs among its `depends-on`: each runs once, and must succeed,
    /// before it starts.
    jobs_first: Vec<Arc<PmProcess>>,
    /// A job with `on "up"`: it runs once what it waits for is ready.
    run_up: bool,
    /// Nothing of it changed (only `run_up` brought it here).
    unchanged: bool,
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

fn owner(project: Option<&str>, infra_file: Option<&Path>) -> String {
    match (project, infra_file) {
        (_, None) => "it was started by hand".into(),
        (Some(p), Some(file)) if file.exists() => {
            format!("it belongs to project {p} ({})", file.display())
        }
        (None, Some(file)) if file.exists() => format!("it belongs to {}", file.display()),
        (_, Some(file)) => format!("it belongs to {} (no longer there)", file.display()),
    }
}

/// Requests come from this account's CLI, but the files written from them
/// decide what runs at boot: check them like files.
fn check(req: &ApplyRequest) -> Result<(), ErrorReport> {
    let mut report = ErrorReport::new("the project file is not valid; nothing was changed");
    if !req.infra_file.is_absolute() {
        report = report.detail("project file", "its path must be absolute");
    }
    if let Err(e) = pm3_common::config::validate_proc_name(&req.project) {
        report = report.detail("project", e);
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
    let all_deps: Vec<(String, Vec<String>)> = req
        .processes
        .iter()
        .map(|c| (c.proc_name.clone(), c.dependencies()))
        .collect();
    let deps: HashMap<&str, &[String]> = all_deps
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect();
    if let Some(cycle) = pm3_common::infra::find_cycle(&deps) {
        report = report.detail("depends-on", format!("a cycle: {}", cycle.join(" -> ")));
    }
    if req.processes.is_empty() {
        report = report.detail("project file", "it has nothing to run");
    }
    if report.details.is_empty() {
        Ok(())
    } else {
        Err(report)
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Carries out one entity's action. Errors say what went wrong.
async fn act(
    a: &Action,
    subs: &tokio::sync::mpsc::Sender<
        crate::logging::logging_subscription::LoggingSubscriptionAction,
    >,
) -> anyhow::Result<String> {
    for p in &a.removed {
        p.set_desired_active(false).await;
        p.terminate(None).await?;
        forget(subs, p.idx).await;
    }
    let active = match a.kept.first().or(a.added.first()) {
        Some(p) => p.config().await.active,
        None => false,
    };
    let rolling = a.kept.len() > 1 || (a.kept.len() == 1 && !a.added.is_empty());
    let mut note = match a.step {
        Step::Create if !active => "created; not started (active #false)".to_string(),
        Step::Create if a.kind == Kind::Job => "created; runs on its schedule".to_string(),
        Step::Create => "created and started".to_string(),
        Step::Restart(grace) => {
            for p in &a.kept {
                p.cycle(Some(grace), RestartReason::Apply).await?;
                if rolling {
                    p.wait_ready().await?;
                }
            }
            if rolling {
                format!(
                    "restarted {} instance{} one by one",
                    a.kept.len(),
                    plural(a.kept.len())
                )
            } else {
                "restarted".to_string()
            }
        }
        Step::Start => {
            for p in &a.kept {
                if p.stalled().await.is_some() {
                    p.cycle(None, RestartReason::Apply).await?;
                }
            }
            "was not running; started".to_string()
        }
        Step::Stop(grace) => {
            for p in &a.kept {
                p.terminate(Some(grace)).await?;
            }
            "stopped (active #false)".to_string()
        }
        Step::Remove => {
            for p in &a.kept {
                p.set_desired_active(false).await;
                p.terminate(None).await?;
                forget(subs, p.idx).await;
            }
            env_file::remove(&a.name);
            "deleted".to_string()
        }
        Step::Replace(_) => format!("now a {}", a.kind),
        Step::Record if a.unchanged => String::new(),
        Step::Record => "updated; not restarted".to_string(),
    };
    if !matches!(a.step, Step::Stop(_) | Step::Remove) && active && a.kind != Kind::Job {
        for p in &a.added {
            p.awake().await?;
            if rolling {
                p.wait_ready().await?;
            }
        }
    }
    if a.step != Step::Create && a.step != Step::Remove {
        if !a.added.is_empty() {
            note.push_str(&format!(
                "; {} instance{} added",
                a.added.len(),
                plural(a.added.len())
            ));
        }
        if !a.removed.is_empty() && !matches!(a.step, Step::Replace(_)) {
            note.push_str(&format!(
                "; {} instance{} removed",
                a.removed.len(),
                plural(a.removed.len())
            ));
        }
    }
    if a.awaited && active && a.kind != Kind::Job && !matches!(a.step, Step::Stop(_) | Step::Remove)
    {
        for p in a.kept.iter().chain(&a.added) {
            p.wait_ready().await?;
        }
        note.push_str("; ready");
    }
    Ok(note)
}

/// Runs the actions layer by layer; one that fails holds back what
/// depends on it.
async fn carry_out(
    actions: Vec<Action>,
    subs: tokio::sync::mpsc::Sender<
        crate::logging::logging_subscription::LoggingSubscriptionAction,
    >,
) -> Vec<TargetOutcome> {
    let deps: Vec<(String, Vec<String>)> = actions
        .iter()
        .map(|a| (a.name.clone(), a.depends_on.clone()))
        .collect();
    let mut by_name: HashMap<String, Action> =
        actions.into_iter().map(|a| (a.name.clone(), a)).collect();
    let order: Vec<String> = deps.iter().map(|(n, _)| n.clone()).collect();
    let mut failed: HashSet<String> = HashSet::new();
    let mut results: HashMap<String, TargetOutcome> = HashMap::new();
    // Jobs run for their dependents: name -> what the run ended with.
    let mut job_runs: HashMap<String, Result<String, String>> = HashMap::new();
    let mut job_lines: Vec<TargetOutcome> = Vec::new();
    for layer in layers(&deps) {
        // The jobs this layer's starting entities depend on, once each.
        let mut due: Vec<Arc<PmProcess>> = Vec::new();
        for name in &layer {
            let Some(a) = by_name.get(name) else {
                continue;
            };
            if !a.starts || a.depends_on.iter().any(|d| failed.contains(d)) {
                continue;
            }
            for job in &a.jobs_first {
                if !job_runs.contains_key(&*job.proc_name)
                    && !due.iter().any(|d| d.proc_name == job.proc_name)
                {
                    due.push(Arc::clone(job));
                }
            }
        }
        for job in due {
            let started = Instant::now();
            let r = job.run_for_dependents().await.map_err(|e| format!("{e:#}"));
            let name = job.proc_name.to_string();
            let note = match &r {
                Ok(n) => format!("ran first: {n}"),
                Err(e) => format!("ran first: {e}"),
            };
            match results.get_mut(&name) {
                Some(o) => match &mut o.note {
                    Some(n) => n.push_str(&format!("; {note}")),
                    None => o.note = Some(note),
                },
                None => {
                    let mut o = outcome(&name, Some(job.as_ref()));
                    o.ms = started.elapsed().as_millis() as u64;
                    o.note = Some(note);
                    job_lines.push(o);
                }
            }
            job_runs.insert(name, r);
        }
        let mut set = tokio::task::JoinSet::new();
        let mut up_jobs: Vec<Arc<PmProcess>> = Vec::new();
        for name in layer {
            let Some(a) = by_name.remove(&name) else {
                continue;
            };
            let first = a
                .kept
                .first()
                .or(a.added.first())
                .or(a.removed.first())
                .cloned();
            let mut o = outcome(&a.name, first.as_deref());
            o.name = Some(a.name.clone());
            o.id = Some(a.id);
            if let Some(dep) = a.depends_on.iter().find(|d| failed.contains(*d)) {
                o.error = Some(
                    ErrorReport::new(format!("{} was not started", a.name))
                        .detail("because", format!("{dep}, which it depends on, failed")),
                );
                failed.insert(a.name.clone());
                results.insert(a.name.clone(), o);
                continue;
            }
            if a.starts
                && let Some((job, Err(why))) = a.jobs_first.iter().find_map(|j| {
                    job_runs
                        .get(&*j.proc_name)
                        .filter(|r| r.is_err())
                        .map(|r| (j.proc_name.to_string(), r.clone()))
                })
            {
                o.error = Some(
                    ErrorReport::new(format!("{} was not started", a.name))
                        .detail(
                            "because",
                            format!("job {job}, which it depends on, failed: {why}"),
                        )
                        .hint(format!("see the run: pm3 logs {job} --run last --nostream")),
                );
                failed.insert(a.name.clone());
                results.insert(a.name.clone(), o);
                continue;
            }
            if a.run_up
                && let Some(job) = a.kept.first().or(a.added.first())
            {
                up_jobs.push(Arc::clone(job));
            }
            let subs = subs.clone();
            set.spawn(async move {
                let started = Instant::now();
                let r = act(&a, &subs).await;
                o.ms = started.elapsed().as_millis() as u64;
                match r {
                    Ok(note) => o.note = Some(note),
                    Err(e) => {
                        o.error = Some(ErrorReport::new(format!("{e:#}")).hint(format!(
                            "see what it printed: pm3 logs {} --nostream",
                            a.name
                        )))
                    }
                }
                o
            });
        }
        while let Some(Ok(o)) = set.join_next().await {
            let name = o.target.clone();
            if o.error.is_some() {
                failed.insert(name.clone());
            }
            results.insert(name, o);
        }
        // Jobs with `on "up"`, now that what they wait for is ready.
        for job in up_jobs {
            let name = job.proc_name.to_string();
            if failed.contains(&name) || job_runs.contains_key(&name) {
                continue;
            }
            let started = Instant::now();
            let r = job.run_for_dependents().await.map_err(|e| format!("{e:#}"));
            if let Some(o) = results.get_mut(&name) {
                o.ms += started.elapsed().as_millis() as u64;
                let note = match &r {
                    Ok(n) => format!("ran (on up): {n}"),
                    Err(e) => {
                        o.error = Some(ErrorReport::new(format!("job {name} failed: {e}")).hint(
                            format!("see the run: pm3 logs {name} --run last --nostream"),
                        ));
                        failed.insert(name.clone());
                        String::new()
                    }
                };
                match &mut o.note {
                    Some(n) if !n.is_empty() && !note.is_empty() => {
                        n.push_str(&format!("; {note}"))
                    }
                    _ if !note.is_empty() => o.note = Some(note),
                    _ => {}
                }
            }
            job_runs.insert(name, r);
        }
    }
    let mut out: Vec<TargetOutcome> = order
        .into_iter()
        .filter_map(|n| results.remove(&n))
        .collect();
    out.extend(job_lines);
    out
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
            Ok((plan, Some(actions))) => {
                let subs = self.subs_sender.clone();
                tokio::spawn(async move {
                    let applied = BatchReply {
                        action: "applied".into(),
                        results: carry_out(actions, subs).await,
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

    /// Whether an entity of `current` belongs to the project of `req`.
    fn mine(current: &PmProcessConfig, req: &ApplyRequest) -> bool {
        if current.infra_file.as_ref() == Some(&req.infra_file) {
            return true;
        }
        // The same project from a file that moved.
        current.project.as_deref() == Some(req.project.as_str())
            && current.infra_file.as_ref().is_some_and(|f| !f.exists())
    }

    /// Compares, writes the files and updates the process list. Returns the
    /// plan and, unless it is a dry run, what is left to do per entity.
    async fn plan_and_commit(
        &mut self,
        req: ApplyRequest,
    ) -> anyhow::Result<(Vec<PlanEntry>, Option<Vec<Action>>)> {
        check(&req)?;
        let entities = Self::entities(&self.processes);
        let mut wanted = Vec::with_capacity(req.processes.len());
        let mut taken = Vec::new();
        for mut config in req.processes.clone() {
            let from_file = std::mem::take(&mut config.env);
            config.id = None;
            config.instance = None;
            config.infra_file = Some(req.infra_file.clone());
            config.project = Some(req.project.clone());
            let existing: Vec<Arc<PmProcess>> = entities
                .iter()
                .find(|(_, copies)| *copies[0].proc_name == *config.proc_name)
                .map(|(_, copies)| copies.clone())
                .unwrap_or_default();
            if let Some(p) = existing.first() {
                let current = p.config().await;
                if !Self::mine(&current, &req) && !req.adopt {
                    taken.push((
                        format!("{} ({})", p.proc_name, p.id),
                        owner(current.project.as_deref(), current.infra_file.as_deref()),
                    ));
                    continue;
                }
            }
            wanted.push(self.compare(config, from_file, existing, req.restart).await);
        }
        // Two entities writing the same log files would mix them up.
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
                        format!("{} ({})", p.proc_name, p.id),
                        "already writes its logs there",
                    )
                    .hint("give each one its own log-dir")
                    .into());
                }
            }
        }
        if !taken.is_empty() {
            let mut report = ErrorReport::new(format!(
                "{} already taken; nothing was changed",
                if taken.len() == 1 {
                    "a name is".to_string()
                } else {
                    format!("{} names are", taken.len())
                }
            ));
            report.details = taken;
            return Err(report
                .hint("if they are the same processes, let this project take them over: pm3 up --adopt (add --dry-run to see what would change)")
                .hint("if not, use other names in the project file, or remove the old ones: pm3 delete NAME")
                .into());
        }

        let mut plan: Vec<PlanEntry> = wanted.iter().map(|w| w.entry.clone()).collect();
        let mut gone: Vec<Vec<Arc<PmProcess>>> = Vec::new();
        for (id, copies) in &entities {
            let current = copies[0].config().await;
            if !Self::mine(&current, &req)
                || wanted.iter().any(|w| w.entry.name == *copies[0].proc_name)
            {
                continue;
            }
            plan.push(PlanEntry {
                name: copies[0].proc_name.to_string(),
                id: Some(*id),
                kind: current.kind,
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
                gone.push(copies.clone());
            }
        }
        if req.dry_run {
            return Ok((plan, None));
        }

        // 1. Everything on disk, not in place yet.
        let dir = configs_dir();
        let manifest = ProjectManifest {
            name: req.project.clone(),
            file: req.infra_file.clone(),
            entities: wanted.iter().map(|w| w.config.proc_name.clone()).collect(),
            instances: wanted
                .iter()
                .filter(|w| w.config.kind == Kind::Cluster)
                .map(|w| (w.config.proc_name.clone(), w.config.instances))
                .collect(),
        };
        let staged = stage_all(&mut wanted, &dir)
            .and_then(|mut s| {
                s.push(stage_manifest(&manifest)?);
                Ok(s)
            })
            .map_err(|e| {
                ErrorReport::new("cannot write the new definitions; nothing was changed")
                    .detail("cause", format!("{e:#}"))
                    .hint("check that ~/.pm3 is writable by this user and the disk is not full")
            })?;
        // 2. In place: from here on a reboot starts the new set.
        for file in staged {
            let path = file.path().display().to_string();
            file.commit().map_err(|e| {
                ErrorReport::new("could not put every new definition in place; nothing was restarted")
                    .detail("file", path)
                    .detail("cause", e)
                    .hint("each file is still either the old or the new one; fix the cause and run pm3 up again")
            })?;
        }
        for copies in &gone {
            remove_config(&copies[0].proc_name, &dir);
        }
        sync_dir(&dir);

        // 3. The process list; the applications follow in the background.
        let awaited: HashSet<String> = wanted
            .iter()
            .flat_map(|w| w.config.dependencies())
            .collect();
        let mut actions = Vec::new();
        for w in wanted {
            let id = w.config.id.unwrap_or_else(idx::alloc_id);
            let want = if w.config.kind == Kind::Cluster {
                w.config.instances.max(1)
            } else {
                1
            };
            let replace = matches!(w.step, Some(Step::Replace(_)));
            let mut kept = Vec::new();
            let mut removed = Vec::new();
            for p in w.existing {
                if replace || p.instance.unwrap_or(0) >= want {
                    removed.push(p);
                } else {
                    if w.step.is_some() {
                        p.set_config(w.config.clone()).await;
                        // New tiers: the store rebuilds its file.
                        if let Err(e) =
                            MetricsService::sync_new_process(p.metrics_entry().await).await
                        {
                            eprintln!("[pm3] metrics registration failed: {e}");
                        }
                    }
                    kept.push(p);
                }
            }
            let mut added = Vec::new();
            let copies = PmProcess::copies(w.config.clone(), id);
            for p in copies {
                if kept.iter().any(|k| k.instance == p.instance) {
                    continue;
                }
                let p = Arc::new(p);
                if !replace {
                    // A removed copy gives its place back first.
                }
                added.push(p);
            }
            self.processes
                .retain(|p| !removed.iter().any(|r| r.idx == p.idx));
            for p in &added {
                if let Err(e) = MetricsService::sync_new_process(p.metrics_entry().await).await {
                    eprintln!("[pm3] metrics registration failed: {e}");
                }
                self.processes.push(Arc::clone(p));
            }
            // A job with `on "up"` runs at every up, changed or not.
            let run_up = w.config.kind == Kind::Job
                && w.config.active
                && w.config.job.as_ref().is_some_and(|j| j.on_up);
            let unchanged = w.step.is_none() && added.is_empty() && removed.is_empty();
            let step = match w.step {
                Some(step) => step,
                None if unchanged && !run_up => continue,
                None => Step::Record,
            };
            actions.push(Action {
                name: w.config.proc_name.clone(),
                id,
                kind: w.config.kind,
                depends_on: w.config.dependencies(),
                step,
                kept,
                added,
                removed,
                awaited: awaited.contains(&w.config.proc_name),
                starts: false,
                jobs_first: Vec::new(),
                run_up,
                unchanged,
            });
        }
        for copies in gone {
            self.processes
                .retain(|p| !copies.iter().any(|g| g.idx == p.idx));
            for p in &copies {
                p.set_desired_active(false).await;
            }
            actions.push(Action {
                name: copies[0].proc_name.to_string(),
                id: copies[0].id,
                kind: copies[0].config().await.kind,
                depends_on: Vec::new(),
                step: Step::Remove,
                kept: copies,
                added: Vec::new(),
                removed: Vec::new(),
                awaited: false,
                starts: false,
                jobs_first: Vec::new(),
                run_up: false,
                unchanged: false,
            });
        }
        // What starts, and the jobs it waits for, from the list as it is now.
        for a in &mut actions {
            let Some(first) = a.kept.first().or(a.added.first()) else {
                continue;
            };
            let active = first.config().await.active;
            a.starts = active
                && a.kind != Kind::Job
                && (matches!(
                    a.step,
                    Step::Create | Step::Restart(_) | Step::Start | Step::Replace(_)
                ) || !a.added.is_empty());
            for dep in &a.depends_on {
                if let Some(job) = self.processes.iter().find(|p| *p.proc_name == **dep)
                    && job.config().await.kind == Kind::Job
                {
                    a.jobs_first.push(Arc::clone(job));
                }
            }
        }
        Ok((plan, Some(actions)))
    }

    async fn compare(
        &self,
        mut config: PmProcessConfig,
        from_file: BTreeMap<String, String>,
        existing: Vec<Arc<PmProcess>>,
        restart: bool,
    ) -> Wanted {
        let mut entry = PlanEntry {
            name: config.proc_name.clone(),
            id: None,
            kind: config.kind,
            change: PlanChange::Create,
            restart: config.active && config.kind != Kind::Job,
            settings: Vec::new(),
            env: EnvChange::default(),
            env_file: config.env_file.clone(),
            env_keys: from_file.keys().cloned().collect(),
            note: config
                .job
                .as_ref()
                .filter(|j| j.on_up && config.active)
                .map(|_| "runs on up".to_string()),
        };
        let env = env_file::with_base(from_file);
        let Some(p) = existing.first().cloned() else {
            return Wanted {
                config,
                env,
                existing,
                entry,
                step: Some(Step::Create),
            };
        };

        let mut current = p.config().await;
        current.instance = None;
        config.id = Some(p.id);
        entry.id = Some(p.id);
        entry.settings = setting_changes(&current, &config);
        entry.env = env_change(&env_file::read_or_empty(&config.proc_name), &env);
        if entry.settings.iter().any(|c| c.setting == "metrics") {
            let size = |own: Option<&[pm3_common::watch::Tier]>| {
                pm3_common::watch::metrics_file_bytes(
                    own.unwrap_or(crate::daemon_config::settings().metrics.tiers()),
                )
            };
            let (from, to) = (
                size(current.metrics.as_deref()),
                size(config.metrics.as_deref()),
            );
            let large = if to > pm3_common::watch::LARGE_METRICS_FILE {
                "; a large file"
            } else {
                ""
            };
            entry.note = Some(format!(
                "metrics file {} -> {} a copy{large}",
                crate::disk::human(from),
                crate::disk::human(to)
            ));
        }
        // Being taken over, or a number of instances, changes nothing for
        // the copies that run.
        let differs = entry.settings.iter().any(|c| {
            !matches!(
                c.setting.as_str(),
                "infra-file" | "project" | "instances" | "metrics"
            )
        }) || !entry.env.is_empty();
        let grace = Duration::from_millis(current.kill_timeout_ms);
        let mut stalled = None;
        for copy in &existing {
            if let Some(s) = copy.stalled().await {
                stalled = Some(s);
            }
        }
        let step = if current.kind != config.kind {
            entry.note = Some(format!("{} -> {}", current.kind, config.kind));
            Some(Step::Replace(grace))
        } else if differs {
            if config.active {
                Some(Step::Restart(grace))
            } else if current.active {
                Some(Step::Stop(grace))
            } else {
                Some(Step::Record)
            }
        } else if let Some(status) = stalled
            && config.kind != Kind::Job
        {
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
        entry.restart = matches!(
            step,
            Some(Step::Restart(_) | Step::Start | Step::Replace(_))
        );
        Wanted {
            config,
            env,
            existing,
            entry,
            step,
        }
    }
}

/// Writes the files that are not on disk as they should be. That includes
/// definitions of unchanged entities that were never saved, or saved in
/// another state: after `up` all of them survive a reboot.
fn stage_all(wanted: &mut [Wanted], dir: &Path) -> anyhow::Result<Vec<Staged>> {
    recover_interrupted_save(dir)?;
    std::fs::create_dir_all(dir)?;
    let mut staged = Vec::new();
    for w in wanted {
        if w.existing.is_empty() {
            w.config.id = Some(idx::alloc_id());
        }
        if w.existing.is_empty() || !w.entry.env.is_empty() {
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
        b.kill_timeout_ms = 1000;
        let changes = setting_changes(&a, &b);
        assert_eq!(
            changes
                .iter()
                .map(|c| c.setting.as_str())
                .collect::<Vec<_>>(),
            ["run", "kill-timeout"]
        );
        assert_eq!(changes[1].to, "\"1s\"");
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
            project: "x".into(),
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
