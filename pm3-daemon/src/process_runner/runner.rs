use crate::command_handler::commands::RunnerCommand;
use crate::logging::LogChunk;
use crate::logging::logging_service::LoggingService;
use crate::logging::logging_subscription::{LoggingSubscriptionAction, SUB_QUEUE_LEN};
use crate::metrics::metrics_service::MetricsService;
use crate::models::pm3_config::PmProcessConfig;
use crate::process_runner::env_file;
use crate::process_runner::idx;
use crate::process_runner::pm3_process::PmProcess;
use crate::process_runner::proc_tree::Sampler;
use crate::utils::pm3_safe_dir;
use anyhow::Result;
use pm3_common::config::LOG_ARCHIVES;
use pm3_common::protocol::{BatchReply, ErrorReport, MAX_LOG_LINES, TargetOutcome};
use rand::{Rng, distributions::Alphanumeric};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use tokio::time::{Duration, interval};

/// The runner's queue, for work of the daemon itself (scheduled updates).
static QUEUE: std::sync::OnceLock<mpsc::Sender<RunnerCommand>> = std::sync::OnceLock::new();

pub fn set_queue(tx: mpsc::Sender<RunnerCommand>) {
    let _ = QUEUE.set(tx);
}

/// Sends a command to the runner and waits for its reply.
pub async fn ask(
    make: impl FnOnce(oneshot::Sender<anyhow::Result<String>>) -> RunnerCommand,
) -> anyhow::Result<String> {
    let tx = QUEUE
        .get()
        .ok_or_else(|| anyhow::anyhow!("the runner is not started"))?;
    let (reply, rx) = oneshot::channel();
    tx.send(make(reply))
        .await
        .map_err(|_| anyhow::anyhow!("the runner stopped"))?;
    rx.await
        .map_err(|_| anyhow::anyhow!("the runner did not answer"))?
}

/// Time the daemon needs after the processes stop: log pipes are drained
/// and files flushed (each step is bounded by 5 s).
pub const SHUTDOWN_MARGIN_MS: u64 = 15_000;

pub struct ProcessRunner {
    pub subs_sender: mpsc::Sender<LoggingSubscriptionAction>,
    pub processes: Vec<Arc<PmProcess>>,
}

/// Formats a per-target result list the way the CLI prints it.
fn batch_json(action: &str, results: Vec<TargetOutcome>) -> String {
    serde_json::to_string(&BatchReply {
        action: action.to_string(),
        results,
    })
    .unwrap_or_default()
}

pub(super) fn outcome(target: &str, p: Option<&PmProcess>) -> TargetOutcome {
    TargetOutcome {
        target: target.to_string(),
        id: p.map(|p| p.id),
        name: p.map(|p| p.display_name()),
        ms: 0,
        note: None,
        error: None,
    }
}

/// Starts `op` on every process at once; the future yields one outcome per
/// process, in the order given. `op` returns `Ok(Some(note))` to add
/// something to a success ("was not running").
pub(super) fn batch<F, Fut>(
    procs: Vec<Arc<PmProcess>>,
    op: F,
) -> impl std::future::Future<Output = Vec<TargetOutcome>> + Send + 'static
where
    F: Fn(Arc<PmProcess>) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<Option<String>>> + Send + 'static,
{
    let mut set = JoinSet::new();
    for (order, p) in procs.into_iter().enumerate() {
        let base = outcome(&p.display_name(), Some(&p));
        let fut = op(p);
        set.spawn(async move {
            let started = std::time::Instant::now();
            let result = fut.await;
            (order, base, started.elapsed(), result)
        });
    }
    async move {
        let mut results = Vec::new();
        while let Some(res) = set.join_next().await {
            match res {
                Ok((order, mut o, took, result)) => {
                    o.ms = took.as_millis() as u64;
                    match result {
                        Ok(note) => o.note = note,
                        Err(e) => {
                            o.error = Some(crate::command_handler::tcp_listener::report_of(&e))
                        }
                    }
                    results.push((order, o));
                }
                Err(e) => {
                    let mut o = outcome("?", None);
                    o.error = Some(ErrorReport::new(format!("internal task failed: {e}")));
                    results.push((usize::MAX, o));
                }
            }
        }
        results.sort_by_key(|(order, _)| *order);
        results.into_iter().map(|(_, o)| o).collect()
    }
}

/// Ids for processes created from saved configs: each keeps its saved id
/// unless another config already took it or, on `revive`, a previous process
/// with a different name had it (its late log output must not land in the new
/// process's files). The rest get fresh ids above every saved one.
fn assign_ids(configs: &[PmProcessConfig], previous: &HashMap<u64, Arc<str>>) -> Vec<u64> {
    for id in configs.iter().filter_map(|c| c.id) {
        idx::reserve(id);
    }
    let mut used = HashSet::new();
    configs
        .iter()
        .map(|cfg| match cfg.id {
            Some(id)
                if id > 0
                    && previous.get(&id).is_none_or(|n| **n == *cfg.proc_name)
                    && used.insert(id) =>
            {
                id
            }
            _ => {
                let id = idx::alloc_id();
                used.insert(id);
                id
            }
        })
        .collect()
}

/// Drops what the daemon keeps about a removed process: log bookkeeping (its
/// `pm3 logs` readers get EOF) and its metrics history. Log files stay.
pub(super) fn batch_reply(action: &str, results: Vec<TargetOutcome>) -> String {
    batch_json(action, results)
}

pub(super) async fn forget(subs: &mpsc::Sender<LoggingSubscriptionAction>, idx: u64) {
    crate::scheduler::forget(idx);
    let _ = subs.send(LoggingSubscriptionAction::Forget { idx }).await;
    if let Err(e) = MetricsService::forget(idx).await {
        eprintln!("[pm3] could not drop metrics of process {idx}: {e}");
    }
}

fn sub_id() -> String {
    rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(8)
        .map(char::from)
        .collect()
}

impl ProcessRunner {
    pub fn init(
        subs_sender: mpsc::Sender<LoggingSubscriptionAction>,
    ) -> (Self, Vec<crate::metrics::metrics_service::Tracked>) {
        let slf = ProcessRunner {
            subs_sender,
            processes: Vec::new(),
        };

        (slf, Vec::new())
    }

    /// The copies `targets` name, and an outcome with an explained error
    /// for each target that matches nothing. A target is `all` (also: none
    /// at all), an id or a name (every instance of a cluster), `@project`,
    /// `project/name`, or `ID:k` / `name:k` for one instance.
    pub(super) async fn resolve(
        &self,
        targets: &[String],
    ) -> (Vec<Arc<PmProcess>>, Vec<TargetOutcome>) {
        if targets.is_empty() || targets.iter().any(|t| t == "all") {
            return (self.processes.clone(), Vec::new());
        }
        let mut found: Vec<Arc<PmProcess>> = Vec::new();
        let mut missing = Vec::new();
        for target in targets {
            let hits = self.find(target).await;
            if hits.is_empty() {
                let mut o = outcome(target, None);
                o.error = Some(self.not_found(target).await);
                missing.push(o);
            }
            for p in hits {
                if !found.iter().any(|f| f.idx == p.idx) {
                    found.push(p);
                }
            }
        }
        (found, missing)
    }

    /// The copies one target names, in list order.
    pub(super) async fn find(&self, target: &str) -> Vec<Arc<PmProcess>> {
        let mut out = Vec::new();
        if let Some(project) = target.strip_prefix('@') {
            for p in &self.processes {
                if p.config().await.project.as_deref() == Some(project) {
                    out.push(Arc::clone(p));
                }
            }
            return out;
        }
        let (entity, instance) = match target.rsplit_once(':') {
            Some((e, k)) if k.parse::<u32>().is_ok() => (e, k.parse::<u32>().ok()),
            _ => (target, None),
        };
        let (project, name) = match entity.split_once('/') {
            Some((p, n)) => (Some(p), n),
            None => (None, entity),
        };
        let id = name.parse::<u64>().ok().filter(|_| project.is_none());
        let by_id = id.is_some_and(|id| self.processes.iter().any(|p| p.id == id));
        for p in &self.processes {
            let hit = if by_id {
                Some(p.id) == id
            } else {
                *p.proc_name == *name
            };
            if !hit || (instance.is_some() && p.instance != instance) {
                continue;
            }
            if let Some(project) = project
                && p.config().await.project.as_deref() != Some(project)
            {
                continue;
            }
            out.push(Arc::clone(p));
        }
        out
    }

    /// The copies of each entity, in list order: (id, copies by instance).
    pub(super) fn entities(procs: &[Arc<PmProcess>]) -> Vec<(u64, Vec<Arc<PmProcess>>)> {
        let mut out: Vec<(u64, Vec<Arc<PmProcess>>)> = Vec::new();
        for p in procs {
            match out.iter_mut().find(|(id, _)| *id == p.id) {
                Some((_, copies)) => copies.push(Arc::clone(p)),
                None => out.push((p.id, vec![Arc::clone(p)])),
            }
        }
        for (_, copies) in &mut out {
            copies.sort_by_key(|p| p.instance);
        }
        out
    }

    /// Why `target` matched nothing, with what there is and the closest name.
    pub(super) async fn not_found(&self, target: &str) -> ErrorReport {
        if let Some(project) = target.strip_prefix('@') {
            let mut projects: Vec<String> = Vec::new();
            for p in &self.processes {
                if let Some(name) = p.config().await.project
                    && !projects.contains(&name)
                {
                    projects.push(name);
                }
            }
            let mut report = ErrorReport::new(format!("no project named '{project}'"));
            report = if projects.is_empty() {
                report
                    .detail("projects", "none yet")
                    .hint("start one where its infra.pm3.kdl is: pm3 up")
            } else {
                report.detail("projects", projects.join(", "))
            };
            if let Some(name) =
                pm3_common::suggest::closest(project, projects.iter().map(String::as_str))
            {
                report = report.hint(format!("did you mean '@{name}'?"));
            }
            return report;
        }
        if let Some((entity, k)) = target.rsplit_once(':')
            && let Ok(k) = k.parse::<u32>()
        {
            let copies = self.find(entity).await;
            if let Some(first) = copies.first() {
                let n = copies.len();
                return match first.instance {
                    None => ErrorReport::new(format!(
                        "{} is a {}, not a cluster: it has no instance {k}",
                        first.proc_name,
                        first.config().await.kind
                    ))
                    .hint(format!("name it without :{k}: {}", first.proc_name)),
                    Some(_) => ErrorReport::new(format!("{} has no instance {k}", first.proc_name))
                        .detail(
                            "instances",
                            format!("{}:0 to {}:{}", first.proc_name, first.proc_name, n - 1),
                        )
                        .hint(format!(
                            "more instances: pm3 scale {} {}",
                            first.proc_name,
                            k + 1
                        )),
                };
            }
        }
        let mut report = if target.parse::<u64>().is_ok() {
            ErrorReport::new(format!("no process with id {target}"))
        } else {
            ErrorReport::new(format!("no process named '{target}'"))
        };
        if self.processes.is_empty() {
            return report
                .detail("processes", "none: this daemon manages no processes yet")
                .hint("start one: pm3 start ./server.js --name api, or a project: pm3 up")
                .hint("or bring back the saved list: pm3 revive");
        }
        let known: Vec<String> = Self::entities(&self.processes)
            .iter()
            .map(|(id, copies)| format!("{} ({id})", copies[0].proc_name))
            .collect();
        let shown = known.len().min(12);
        let mut list = known[..shown].join(", ");
        if known.len() > shown {
            list.push_str(&format!(", ... {} more", known.len() - shown));
        }
        report = report.detail("processes", list);
        let name = target.rsplit('/').next().unwrap_or(target);
        if let Some(name) =
            pm3_common::suggest::closest(name, self.processes.iter().map(|p| p.proc_name.as_ref()))
        {
            report = report.hint(format!("did you mean '{name}'?"));
        }
        report.hint("names and ids are listed by: pm3 ls")
    }

    /// Starts every copy whose desired state is running, in layers by
    /// `depends-on`: a layer starts once what it depends on is ready. A job
    /// that something starting depends on runs once first and must succeed.
    pub(super) async fn start_all(processes: Vec<Arc<PmProcess>>) {
        use pm3_common::config::Kind;
        let mut deps = Vec::new();
        let mut jobs: HashMap<String, Arc<PmProcess>> = HashMap::new();
        for (_, copies) in Self::entities(&processes) {
            let cfg = copies[0].config().await;
            if cfg.kind == Kind::Job {
                jobs.insert(cfg.proc_name.to_string(), Arc::clone(&copies[0]));
            }
            deps.push((cfg.proc_name.clone(), cfg.dependencies()));
        }
        let awaited: std::collections::HashSet<String> =
            deps.iter().flat_map(|(_, d)| d.iter().cloned()).collect();
        // Jobs run for their dependents: name -> whether the run succeeded.
        let mut ran: HashMap<String, bool> = HashMap::new();
        for layer in super::projects::layers(&deps) {
            // The jobs this layer's starting entities depend on, once each.
            let mut held: std::collections::HashSet<String> = Default::default();
            for (name, on) in deps.iter().filter(|(n, _)| layer.contains(n)) {
                let Some(first) = processes.iter().find(|p| *p.proc_name == **name) else {
                    continue;
                };
                let cfg = first.config().await;
                if !first.is_active().await || cfg.kind == Kind::Job {
                    continue;
                }
                for dep in on {
                    let Some(job) = jobs.get(dep) else {
                        continue;
                    };
                    let ok = match ran.get(dep) {
                        Some(ok) => *ok,
                        None => {
                            let ok = match job.run_for_dependents().await {
                                Ok(note) => {
                                    eprintln!("[pm3] {dep} ran before {name}: {note}");
                                    true
                                }
                                Err(e) => {
                                    eprintln!("[pm3] {dep} ran before {name}: {e:#}");
                                    false
                                }
                            };
                            ran.insert(dep.clone(), ok);
                            ok
                        }
                    };
                    if !ok {
                        eprintln!(
                            "[pm3] {name} was not started: job {dep}, which it depends on, failed"
                        );
                        held.insert(name.to_string());
                    }
                }
            }
            let mut set = JoinSet::new();
            for process in processes
                .iter()
                .filter(|p| layer.iter().any(|n| **n == *p.proc_name))
            {
                let process = Arc::clone(process);
                let wait = awaited.contains(&*process.proc_name);
                let hold = held.contains(&*process.proc_name);
                set.spawn(async move {
                    if !process.is_active().await || process.config().await.kind == Kind::Job {
                        return;
                    }
                    if hold {
                        process.not_initialized().await;
                        return;
                    }
                    if let Err(e) = process.awake().await {
                        process.not_initialized().await;
                        eprintln!("[pm3] {} failed to start: {e}", process.display_name());
                        return;
                    }
                    if wait && let Err(e) = process.wait_ready().await {
                        eprintln!("[pm3] {e:#}");
                    }
                });
            }
            while let Some(res) = set.join_next().await {
                if let Err(e) = res {
                    eprintln!("[pm3] task join error: {e}");
                }
            }
        }
    }

    pub async fn restore(&mut self) -> Result<()> {
        // At boot, start what is valid; the daemon log names the rest.
        let (configs, problems) = crate::utils::pm3_safe_cfg_handler::parse_configs()?;
        // All or nothing per project: one invalid file keeps its whole project down.
        let broken = crate::process_runner::projects::broken(&problems);
        let ids = assign_ids(&configs, &HashMap::new());
        let mut metrics = Vec::with_capacity(configs.len());
        let mut held = Vec::new();
        for (cfg, id) in configs.into_iter().zip(ids) {
            let hold = cfg.project.as_ref().is_some_and(|p| broken.contains(p));
            for process in PmProcess::copies(cfg, id) {
                metrics.push(process.metrics_entry().await);
                let process = Arc::new(process);
                if hold {
                    held.push(Arc::clone(&process));
                }
                self.processes.push(process);
            }
        }
        MetricsService::sync_processes(metrics).await?;
        for p in &held {
            eprintln!(
                "[pm3] {} not started: another definition of its project is invalid",
                p.display_name()
            );
            p.not_initialized().await;
        }
        let start: Vec<Arc<PmProcess>> = self
            .processes
            .iter()
            .filter(|p| !held.iter().any(|h| h.idx == p.idx))
            .cloned()
            .collect();
        // In its own task: waiting for a dependency's health needs the
        // runner's timers, which run once this returns.
        tokio::spawn(async move {
            Self::start_all(start.clone()).await;
            for p in &start {
                p.catch_up().await;
            }
        });
        Ok(())
    }

    pub async fn dispatch(
        &mut self,
        rx: &mut mpsc::Receiver<RunnerCommand>,
        timers: &mut mpsc::UnboundedReceiver<crate::scheduler::Fired>,
        mut shutdown: oneshot::Receiver<()>,
    ) {
        println!("Dispatching processes...");
        let mut sampler = Sampler::new();
        let mut tick = interval(Duration::from_secs(1));
        let mut ticks: u64 = 0;
        let export = crate::export::wanted();

        loop {
            tokio::select! {
                biased;
                _ = &mut shutdown => {
                    rx.close();
                    break;
                }
                Some(fired) = timers.recv() => {
                    if let Some(p) = self.processes.iter().find(|p| p.idx == fired.key.idx) {
                        p.on_timer(fired).await;
                    }
                }
                _ = tick.tick() => {
                    if !self.processes.is_empty() {
                        sampler.refresh();
                    }
                    for p in &self.processes {
                        p.tick(&mut sampler).await;
                    }
                    ticks += 1;
                    // What the metrics export reads, every 5 s.
                    if export && ticks % 5 == 0 {
                        let mut all = Vec::with_capacity(self.processes.len());
                        for p in &self.processes {
                            if let Ok(info) = p.get_current_status(&mut sampler).await {
                                all.push(info.sample());
                            }
                        }
                        crate::export::set_snapshot(all);
                    }
                }

                cmd = rx.recv() => {
                    let Some(cmd) = cmd else {
                        eprintln!("[pm3] command channel closed");
                        break;
                    };

                    if let Err(e) = self.handle_command(cmd, &mut sampler).await {
                        eprintln!("[pm3] handle_command error: {e:?}");
                    }
                }
            }
        }
    }

    /// Stops every application at once, each allowed its own
    /// `kill-timeout-ms`; systemd is told to wait that long.
    pub async fn shutdown(&self) -> Result<()> {
        let longest = PmProcess::max_kill_timeout(&self.processes).await;
        crate::utils::systemd::extend_stop_timeout(longest + SHUTDOWN_MARGIN_MS);
        let mut tasks = JoinSet::new();
        for process in &self.processes {
            let process = Arc::clone(process);
            tasks.spawn(async move { process.shutdown().await });
        }
        let mut failure = None;
        while let Some(result) = tasks.join_next().await {
            if let Err(error) = result.map_err(anyhow::Error::from).and_then(|r| r) {
                eprintln!("[pm3] process shutdown failed: {error:#}");
                failure = Some(error);
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Runs [`batch`] off the dispatch loop and replies with its outcomes,
    /// then `missing`. Waiting for applications to exit never blocks other
    /// commands or monitoring.
    fn spawn_batch<F, Fut>(
        procs: Vec<Arc<PmProcess>>,
        missing: Vec<TargetOutcome>,
        action: &'static str,
        reply: oneshot::Sender<anyhow::Result<String>>,
        op: F,
    ) where
        F: Fn(Arc<PmProcess>) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<Option<String>>> + Send + 'static,
    {
        let results = batch(procs, op);
        tokio::spawn(async move {
            let mut all = results.await;
            all.extend(missing);
            let _ = reply.send(Ok(batch_json(action, all)));
        });
    }

    async fn handle_command(
        &mut self,
        cmd: RunnerCommand,
        system: &mut Sampler,
    ) -> anyhow::Result<()> {
        match cmd {
            RunnerCommand::Ping { reply } => {
                let _ = reply.send(Ok("pong".to_string()));
                Ok(())
            }
            RunnerCommand::Start { mut config, reply } => {
                if let Err(e) = config.validate() {
                    let _ = reply.send(Err(anyhow::anyhow!(e)));
                    return Ok(());
                }
                // `--env` values go into the process's `.env` file (created
                // here for a new process), not into its definition.
                let overrides = std::mem::take(&mut config.env);
                // Only `apply` makes processes that belong to a file.
                config.env_file = None;
                config.infra_file = None;
                if let Some(dir) = &config.log_dir {
                    for p in &self.processes {
                        if *p.proc_name != *config.proc_name
                            && p.config().await.log_dir.as_ref() == Some(dir)
                        {
                            let report = ErrorReport::new(format!(
                                "cannot start {}: another process writes its logs to that directory",
                                config.proc_name
                            ))
                            .detail("log-dir", dir.display())
                            .detail("used by", format!("{} ({})", p.proc_name, p.idx))
                            .hint("give each process its own --log-dir");
                            let _ = reply.send(Err(report.into()));
                            return Ok(());
                        }
                    }
                }
                let overrides_created_env = !env_file::path(&config.proc_name).exists();
                if let Err(e) = env_file::prepare(&config.proc_name, &overrides) {
                    let _ = reply.send(Err(e));
                    return Ok(());
                }
                if let Some(existing) = self
                    .processes
                    .iter()
                    .find(|p| p.proc_name.as_ref() == config.proc_name)
                    .cloned()
                {
                    if existing.is_active().await {
                        let current = existing.config().await;
                        let report = ErrorReport::new(format!(
                            "process '{}' already exists and is running",
                            config.proc_name
                        ))
                        .detail("id", existing.id)
                        .detail("command", current.exec_name.display())
                        .detail("cwd", current.exec_dir.display())
                        .hint(format!("restart it: pm3 restart {}", config.proc_name))
                        .hint(format!(
                            "or run a second copy under another name: pm3 start ... --name {}-2",
                            config.proc_name
                        ));
                        let _ = reply.send(Err(report.into()));
                        return Ok(());
                    }
                    // Stopped/exited: start the saved definition again.
                    existing.set_desired_active(true).await;
                    let started = std::time::Instant::now();
                    let result = existing.awake().await.map(|_| {
                        let mut o = outcome(&config.proc_name, Some(&existing));
                        o.ms = started.elapsed().as_millis() as u64;
                        o.note = Some("was stopped; started its saved definition".into());
                        batch_json("started", vec![o])
                    });
                    let _ = reply.send(result);
                    return Ok(());
                }

                // Ids are the daemon's to give; one in the request is ignored.
                let started = std::time::Instant::now();
                let copies = PmProcess::copies(config, idx::alloc_id());
                let mut results = Vec::new();
                for process in &copies {
                    if let Err(e) = process.awake().await {
                        // Nothing of it stays: no definition, no `.env` it got just now.
                        for p in &copies {
                            let _ = p.terminate(None).await;
                        }
                        if overrides_created_env {
                            env_file::remove(&process.proc_name);
                        }
                        let _ = reply.send(Err(e));
                        return Ok(());
                    }
                    let mut o = outcome(&process.proc_name, Some(process));
                    o.ms = started.elapsed().as_millis() as u64;
                    results.push(o);
                }
                for process in copies {
                    if let Err(e) =
                        MetricsService::sync_new_process(process.metrics_entry().await).await
                    {
                        eprintln!("[pm3] metrics registration failed: {e}");
                    }
                    self.processes.push(Arc::new(process));
                }
                let _ = reply.send(Ok(batch_json("started", results)));

                Ok(())
            }
            RunnerCommand::Stop {
                stop_programs,
                reply,
            } => {
                let (procs, missing) = self.resolve(&stop_programs).await;
                for p in &procs {
                    p.set_desired_active(false).await;
                }
                Self::spawn_batch(procs, missing, "stopped", reply, |p| async move {
                    // A pending automatic restart counts as running: stopping cancels it.
                    let was_active = p.is_active().await;
                    let ran = p.terminate(None).await?;
                    Ok((!(ran || was_active)).then(|| "was not running".to_string()))
                });
                Ok(())
            }
            RunnerCommand::List { reply } => {
                let mut lines: Vec<String> = Vec::with_capacity(self.processes.len());
                let declared = super::projects::declared();

                for process in &self.processes {
                    match process.get_current_status(system).await {
                        Ok(info) => {
                            let mut line = info.to_qs_line();
                            if process.instance.is_some() {
                                let cfg = process.config().await;
                                if let Some(project) = cfg.project
                                    && let Some(n) = declared.get(&(project, cfg.proc_name.clone()))
                                    && *n != cfg.instances
                                {
                                    line.push_str(&format!("&decl={n}"));
                                }
                            }
                            lines.push(line)
                        }
                        Err(e) => {
                            lines.push(format!("status=error&msg={}", e));
                        }
                    }
                }

                let mut out = String::new();
                out.push_str(&lines.len().to_string());
                out.push('\n');

                if !lines.is_empty() {
                    out.push_str(&lines.join("\n"));
                    out.push('\n');
                }
                // What needs attention, after the processes: CLIs before
                // 0.8 skip lines without a name.
                for n in crate::notices::list_lines() {
                    out.push_str(&n);
                    out.push('\n');
                }

                let _ = reply.send(Ok(out));
                Ok(())
            }
            RunnerCommand::ListPrograms { reply } => {
                let out: Vec<String> = self
                    .processes
                    .iter()
                    .map(|p| format!("{} {}", p.idx, p.display_name()))
                    .collect();
                let _ = reply.send(Ok(out.join(" ")));
                Ok(())
            }
            RunnerCommand::Logs {
                stream,
                lines,
                programs,
                follow,
            } => {
                // Names and ids both work; no targets means every process.
                let (procs, missing) = self.resolve(&programs).await;
                if let Some(report) = missing.into_iter().find_map(|m| m.error) {
                    let _ = stream.try_send(Err(report.into()));
                    return Ok(());
                }
                let ids: Vec<u64> = procs.iter().map(|p| p.idx).collect();
                let shared_sender = self.subs_sender.clone();
                let lines = lines.min(MAX_LOG_LINES) as usize;

                tokio::spawn(async move {
                    // Output still buffered in memory goes to the files first,
                    // so the past lines include everything up to now.
                    let (done_tx, done_rx) = oneshot::channel();
                    let flush = LoggingSubscriptionAction::FlushNow {
                        programs: ids.clone(),
                        done: done_tx,
                    };
                    if shared_sender.send(flush).await.is_ok() {
                        let _ = done_rx.await;
                    }
                    // The tail first, then live output; read here so a large
                    // tail never holds up the log writer.
                    for idx in &ids {
                        if !LoggingService::send_tail(*idx, lines, &stream).await {
                            return;
                        }
                    }
                    if !follow {
                        // Dropping the stream ends the reply with `OK EOF`.
                        return;
                    }

                    let (tx, mut rx) = mpsc::channel(SUB_QUEUE_LEN);
                    let sub_id = sub_id();
                    let subscription = LoggingSubscriptionAction::Subscribe {
                        id: sub_id.clone(),
                        tx,
                        programs: ids.into_iter().collect(),
                    };

                    if shared_sender.send(subscription).await.is_err() {
                        let _ = stream.send(Ok(LogChunk::Eof)).await;
                        return;
                    }

                    let mut ping = interval(Duration::from_secs(15));
                    ping.tick().await;

                    loop {
                        let chunk = tokio::select! {
                            _ = ping.tick() => LogChunk::Ping,
                            maybe_chunk = rx.recv() => match maybe_chunk {
                                Some(LogChunk::Ping) => continue,
                                Some(chunk) => chunk,
                                None => LogChunk::Eof,
                            },
                        };
                        let eof = matches!(chunk, LogChunk::Eof);
                        // Waiting here is fine: while this reader is slow, the
                        // log writer drops its chunks rather than queueing them.
                        if stream.send(Ok(chunk)).await.is_err() || eof {
                            let _ = shared_sender
                                .send(LoggingSubscriptionAction::Unsubscribe { id: sub_id })
                                .await;
                            return;
                        }
                    }
                });

                Ok(())
            }
            RunnerCommand::Restart {
                programs: restart_programs,
                reply,
            } => {
                let (procs, missing) = self.resolve(&restart_programs).await;
                Self::spawn_batch(procs, missing, "restarted", reply, |p| async move {
                    p.restart().await.map(|_| None)
                });
                Ok(())
            }
            RunnerCommand::Delete {
                programs: delete_programs,
                reply,
            } => {
                let (mut procs, mut missing) = self.resolve(&delete_programs).await;
                // An instance alone is not deleted: the cluster would come back with it.
                procs.retain(|p| {
                    let whole = p.instance.is_none()
                        || delete_programs.iter().all(|t| {
                            t.rsplit_once(':')
                                .is_none_or(|(_, k)| k.parse::<u32>().is_err())
                        });
                    if !whole {
                        let mut o = outcome(&p.display_name(), Some(p));
                        o.error = Some(
                            ErrorReport::new(format!(
                                "{} is one instance of a cluster",
                                p.display_name()
                            ))
                            .hint(format!("fewer instances: pm3 scale {} -1", p.proc_name))
                            .hint(format!("the whole cluster: pm3 delete {}", p.proc_name)),
                        );
                        if !missing.iter().any(|m| m.target == o.target) {
                            missing.push(o);
                        }
                    }
                    whole
                });
                // Forget them right away; their applications stop in the background.
                self.processes
                    .retain(|p| !procs.iter().any(|d| d.idx == p.idx));
                for p in &procs {
                    p.set_desired_active(false).await;
                }
                let subs = self.subs_sender.clone();
                Self::spawn_batch(procs, missing, "deleted", reply, move |p| {
                    let subs = subs.clone();
                    async move {
                        p.terminate(None).await?;
                        forget(&subs, p.idx).await;
                        env_file::remove(&p.proc_name);
                        for what in ["backup", "flood", "growth", "alert"] {
                            crate::notices::clear_prefix(&format!("{what}:{}:", p.proc_name));
                        }
                        crate::notices::clear(&format!("flood:{}", p.proc_name));
                        crate::notices::clear(&format!("growth:{}", p.proc_name));
                        Ok(None)
                    }
                });
                Ok(())
            }
            RunnerCommand::Reset { programs, reply } => {
                let (procs, missing) = self.resolve(&programs).await;
                Self::spawn_batch(procs, missing, "reset", reply, |p| async move {
                    p.reset_counters().await;
                    Ok(None)
                });
                Ok(())
            }
            RunnerCommand::Flush { programs, reply } => {
                let (procs, missing) = self.resolve(&programs).await;
                let mut results: Vec<TargetOutcome> = procs
                    .iter()
                    .map(|p| outcome(&p.proc_name, Some(p)))
                    .collect();
                results.extend(missing);
                let programs = procs.iter().map(|p| p.idx.to_string()).collect();
                let (oneshot_tx, oneshot_rx) = oneshot::channel();

                let sub = LoggingSubscriptionAction::Truncate {
                    id: sub_id(),
                    programs,
                    oneshot_tx,
                };

                if self.subs_sender.send(sub).await.is_err() {
                    let _ = reply.send(Err(anyhow::anyhow!("log service is not running")));
                    return Ok(());
                }

                tokio::spawn(async move {
                    let msg = oneshot_rx
                        .await
                        .unwrap_or_else(|_| Err(anyhow::anyhow!("log service stopped")))
                        .map(|_| batch_json("flushed", results));
                    let _ = reply.send(msg);
                });

                Ok(())
            }
            RunnerCommand::Describe { target, reply } => {
                let result = self.describe(&target, system).await;
                let _ = reply.send(result);
                Ok(())
            }
            RunnerCommand::Dump { reply } => {
                let result = self.dump().await;
                let _ = reply.send(result);
                Ok(())
            }
            RunnerCommand::Revive { reply } => {
                if let Err(e) = self.revive(reply).await {
                    eprintln!("[pm3] revive failed: {e:#}");
                }
                Ok(())
            }
            RunnerCommand::Apply { request, reply } => {
                self.apply(request, reply).await;
                Ok(())
            }
            RunnerCommand::Down {
                project,
                delete,
                reply,
            } => {
                self.down(project, delete, reply).await;
                Ok(())
            }
            RunnerCommand::Scale {
                target,
                count,
                reply,
            } => {
                self.scale(target, count, reply).await;
                Ok(())
            }
            RunnerCommand::Reload { programs, reply } => {
                self.reload(programs, reply).await;
                Ok(())
            }
            RunnerCommand::Job {
                action,
                target,
                reply,
            } => {
                self.job(action, target, reply).await;
                Ok(())
            }
            RunnerCommand::Db {
                action,
                target,
                reveal,
                arg,
                from,
                reply,
            } => {
                self.db(action, target, reveal, arg, from, reply).await;
                Ok(())
            }
        }
    }

    /// Status, full definition and log locations of one process, as JSON.
    async fn describe(&self, target: &str, system: &mut Sampler) -> anyhow::Result<String> {
        if target.is_empty() || target == "all" {
            anyhow::bail!("describe takes one process id or name");
        }
        let (procs, _) = self.resolve(&[target.to_string()]).await;
        let Some(p) = procs.first() else {
            return Err(self.not_found(target).await.into());
        };
        let mut out = p.get_current_status(system).await?.to_json();
        let config = p.config().await;
        let (stdout, stderr) = LoggingService::log_paths(&config);
        out["logs"] = serde_json::json!({
            "stdout": stdout,
            "stderr": stderr,
            "rotate_bytes": config.max_log_bytes(),
            "archives": LOG_ARCHIVES,
        });
        out["config"] = serde_json::to_value(&config)?;
        // Names only: values can be secrets.
        let env_path = env_file::path(&config.proc_name);
        let vars = env_file::read_or_empty(&config.proc_name);
        out["env_file"] = serde_json::json!(env_path);
        out["env_keys"] = serde_json::json!(vars.keys().collect::<Vec<_>>());
        // Those `pm3 export` has to keep; the rest every process gets.
        out["env_custom_keys"] = serde_json::json!(env_file::custom_keys(&vars));
        if procs.len() > 1 || p.instance.is_some() {
            let mut instances = Vec::new();
            for copy in &procs {
                instances.push(copy.get_current_status(system).await?.to_json());
            }
            out["instances"] = serde_json::json!(instances);
        }
        if let Some(port) = config.port
            && config.kind == pm3_common::config::Kind::Cluster
            && env_file::read_or_empty(&config.proc_name).contains_key("PORT")
        {
            out["port_note"] = serde_json::json!(format!(
                "PORT in the .env is replaced for each instance (instance k gets {port} + k)"
            ));
        }
        if config.kind == pm3_common::config::Kind::Database
            && let Some(rt) = crate::databases::runtime(&config.proc_name)
        {
            let mut db = crate::databases::describe(&rt);
            // Who connects, and the variables they get (names only).
            let mut users = Vec::new();
            for other in &self.processes {
                if other.instance.unwrap_or(0) != 0 {
                    continue;
                }
                let c = other.config().await;
                if let Some(u) = c.uses.iter().find(|u| u.name == config.proc_name) {
                    let vars: Vec<String> =
                        crate::databases::connection(&crate::databases::project_of(&c), &u.name)
                            .map(|conn| {
                                conn.vars(u.env.as_deref())
                                    .into_iter()
                                    .map(|(k, _)| k)
                                    .collect()
                            })
                            .unwrap_or_default();
                    users.push(serde_json::json!({ "name": c.proc_name, "vars": vars }));
                }
            }
            db["used_by"] = serde_json::json!(users);
            out["database"] = db;
        }
        out["timezone_warning"] = serde_json::json!(p.zone_warning().await);
        out["health_spec"] = serde_json::json!(config.health.as_ref().map(|h| h.spec()));
        out["health_note"] = serde_json::json!(p.health_note().await);
        Ok(out.to_string())
    }

    /// Writes every definition into `configs.new`, then swaps it in place:
    /// the previous `configs` becomes `configs.old`. A failure part-way leaves
    /// `configs` untouched.
    async fn dump(&self) -> anyhow::Result<String> {
        let home = pm3_safe_dir::pm3_home_dir_safe();
        let configs_dir = home.join("configs");
        let new_dir = home.join("configs.new");
        let old_dir = home.join("configs.old");

        if tokio::fs::try_exists(&new_dir).await? {
            tokio::fs::remove_dir_all(&new_dir).await?;
        }
        tokio::fs::create_dir_all(&new_dir).await?;
        for proc in self
            .processes
            .iter()
            .filter(|p| p.instance.unwrap_or(0) == 0)
        {
            proc.dump_config(&new_dir).await?;
        }
        // Marks the set as complete, for recovery if the swap is interrupted.
        tokio::fs::write(new_dir.join(".complete"), b"").await?;
        crate::utils::pm3_safe_cfg_handler::sync_dir(&new_dir);

        if tokio::fs::try_exists(&old_dir).await? {
            tokio::fs::remove_dir_all(&old_dir).await?;
        }
        if tokio::fs::try_exists(&configs_dir).await? {
            tokio::fs::rename(&configs_dir, &old_dir).await?;
        }
        tokio::fs::rename(&new_dir, &configs_dir).await?;
        crate::utils::pm3_safe_cfg_handler::sync_dir(&home);

        Ok(format!(
            "{} definitions saved to ~/.pm3/configs (backup created in ~/.pm3/configs.old)",
            self.processes
                .iter()
                .filter(|p| p.instance.unwrap_or(0) == 0)
                .count()
        ))
    }

    /// Replaces the running set with the saved definitions, which keep their
    /// saved ids. The new set is in place at once; stopping the previous
    /// processes and starting the new ones (which may wait for kill timeouts)
    /// runs in a task, so other commands are served meanwhile.
    async fn revive(
        &mut self,
        reply: oneshot::Sender<anyhow::Result<String>>,
    ) -> anyhow::Result<()> {
        let configs = match crate::utils::pm3_safe_cfg_handler::parse_configs() {
            Ok((configs, problems)) if problems.is_empty() => configs,
            Ok((_, problems)) => {
                // All or nothing: a typo must not stop the running set and
                // bring back only part of it.
                let mut report = ErrorReport::new(format!(
                    "{} saved definition{} invalid; nothing was changed",
                    problems.len(),
                    if problems.len() == 1 { " is" } else { "s are" }
                ));
                for (path, e) in &problems {
                    report = report.detail(path.display().to_string(), e);
                }
                let report = report
                    .hint("fix the files (check them with: pm3 check), then run pm3 revive again");
                let _ = reply.send(Err(report.into()));
                return Ok(());
            }
            Err(e) => {
                let _ = reply.send(Err(e.into()));
                return Ok(());
            }
        };

        let previous: HashMap<u64, Arc<str>> = self
            .processes
            .iter()
            .map(|p| (p.id, p.proc_name.clone()))
            .collect();
        let previous_keys: Vec<u64> = self.processes.iter().map(|p| p.idx).collect();
        let old: Vec<Arc<PmProcess>> = std::mem::take(&mut self.processes);
        for p in &old {
            p.set_desired_active(false).await;
        }

        let ids = assign_ids(&configs, &previous);
        let mut metrics_processes = Vec::new();
        for (cfg, id) in configs.into_iter().zip(ids) {
            for process in PmProcess::copies(cfg, id) {
                metrics_processes.push(process.metrics_entry().await);
                self.processes.push(Arc::new(process));
            }
        }
        let cnt = self.processes.len();
        for gone in previous_keys
            .iter()
            .filter(|k| !self.processes.iter().any(|p| p.idx == **k))
        {
            forget(&self.subs_sender, *gone).await;
        }
        MetricsService::sync_processes(metrics_processes).await?;

        let new = self.processes.clone();
        let started_at = std::time::Instant::now();
        tokio::spawn(async move {
            // The old applications must be gone first: the new ones may use
            // the same ports and log files.
            let mut stops = JoinSet::new();
            for proc in old {
                stops.spawn(async move { (proc.display_name(), proc.terminate(None).await) });
            }
            let mut failed = Vec::new();
            while let Some(res) = stops.join_next().await {
                match res {
                    Ok((_, Ok(_))) => {}
                    Ok((name, Err(e))) => failed.push(format!("{name}: {e}")),
                    Err(e) => failed.push(e.to_string()),
                }
            }
            Self::start_all(new.clone()).await;

            let ms = started_at.elapsed().as_millis() as u64;
            let mut results = Vec::with_capacity(cnt + failed.len());
            for p in &new {
                let mut o = outcome(&p.proc_name, Some(p));
                o.ms = ms;
                if !p.config().await.active {
                    o.note = Some("saved as stopped; not started".into());
                }
                results.push(o);
            }
            for f in failed {
                let mut o = outcome("previous process", None);
                o.error = Some(ErrorReport::new("failed to stop").detail("cause", f));
                results.push(o);
            }
            let _ = reply.send(Ok(batch_json("revived", results)));
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(name: &str, id: Option<u64>) -> PmProcessConfig {
        let root = if cfg!(windows) { "C:\\x" } else { "/x" };
        let mut c = PmProcessConfig::new(name.into(), root.into(), root.into(), vec![]);
        c.id = id;
        c
    }

    #[test]
    fn saved_ids_are_kept_and_conflicts_get_fresh_ones() {
        let configs = [
            cfg("a", Some(5000)),
            cfg("b", None),
            cfg("c", Some(5000)),
            cfg("d", Some(4000)),
        ];
        let ids = assign_ids(&configs, &HashMap::new());
        assert_eq!(ids[0], 5000);
        assert_eq!(ids[3], 4000);
        assert!(ids[1] > 5000 && ids[2] > 5000 && ids[1] != ids[2]);
        // Later allocations never collide with a kept id.
        assert!(idx::alloc_id() > 5000);
    }

    #[test]
    fn revive_does_not_hand_a_previous_processes_id_to_another_name() {
        let previous = HashMap::from([(7000, Arc::<str>::from("old"))]);
        let ids = assign_ids(
            &[cfg("new", Some(7000)), cfg("old2", Some(7001))],
            &previous,
        );
        assert_ne!(ids[0], 7000);
        assert_eq!(ids[1], 7001);
        let ids = assign_ids(&[cfg("old", Some(7000))], &previous);
        assert_eq!(ids, [7000]);
    }
}
