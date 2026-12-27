use crate::command_handler::commands::RunnerCommand;
use crate::logging::LogChunk;
use crate::logging::logging_service::LoggingService;
use crate::logging::logging_subscription::{LoggingSubscriptionAction, SUB_QUEUE_LEN};
use crate::metrics::metrics_service::MetricsService;
use crate::models::pm3_config::PmProcessConfig;
use crate::process_runner::env_file;
use crate::process_runner::idx;
use crate::process_runner::pm3_process::PmProcess;
use crate::utils::pm3_safe_dir;
use anyhow::Result;
use pm3_common::config::LOG_ARCHIVES;
use pm3_common::protocol::MAX_LOG_LINES;
use rand::{Rng, distributions::Alphanumeric};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use sysinfo::System;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use tokio::time::{Duration, interval};

/// Entries of exited applications sysinfo may keep before its table is rebuilt.
const STALE_PROCESS_ENTRIES: usize = 64;

pub struct ProcessRunner {
    pub subs_sender: mpsc::Sender<LoggingSubscriptionAction>,
    pub processes: Vec<Arc<PmProcess>>,
}

/// Formats a per-target result list the way the CLI prints it.
fn summary(verb: &str, done: &[String], failed: &[String]) -> String {
    let mut msg = if done.is_empty() {
        format!("No processes were {verb}")
    } else {
        format!("{} {} successfully", capitalize(verb), done.join(", "))
    };
    if !failed.is_empty() {
        msg.push_str(&format!("; failed: {}", failed.join("; ")));
    }
    msg
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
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
async fn forget(subs: &mpsc::Sender<LoggingSubscriptionAction>, idx: u64) {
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
    ) -> (Self, Vec<(u64, String)>) {
        let slf = ProcessRunner {
            subs_sender,
            processes: Vec::new(),
        };

        (slf, Vec::new())
    }

    /// Resolves ids or names; an empty list or `all` means every process.
    fn resolve(&self, targets: &[String]) -> (Vec<Arc<PmProcess>>, Vec<String>) {
        if targets.is_empty() || targets.iter().any(|t| t == "all") {
            return (self.processes.clone(), Vec::new());
        }
        let mut found: Vec<Arc<PmProcess>> = Vec::new();
        let mut missing = Vec::new();
        for target in targets {
            let hit = target
                .parse::<u64>()
                .ok()
                .and_then(|id| self.processes.iter().find(|p| p.idx == id))
                .or_else(|| {
                    self.processes
                        .iter()
                        .find(|p| p.proc_name.as_ref() == target)
                });
            match hit {
                Some(p) if !found.iter().any(|f| f.idx == p.idx) => found.push(Arc::clone(p)),
                Some(_) => {}
                None => missing.push(format!("{target}: not found")),
            }
        }
        (found, missing)
    }

    pub async fn run(&mut self) -> Result<()> {
        Self::start_all(self.processes.clone()).await;
        Ok(())
    }

    /// Starts every process whose desired state is running.
    async fn start_all(processes: Vec<Arc<PmProcess>>) {
        let mut set = JoinSet::new();

        for process in processes {
            set.spawn(async move {
                if !process.is_active().await {
                    return;
                }

                if let Err(e) = process.awake().await {
                    process.not_initialized().await;
                    eprintln!("[pm3] {} failed to start: {e}", process.proc_name);
                }
            });
        }

        while let Some(res) = set.join_next().await {
            if let Err(e) = res {
                eprintln!("[pm3] task join error: {e}");
            }
        }
    }

    pub async fn restore(&mut self) -> Result<()> {
        let configs = crate::utils::pm3_safe_cfg_handler::parse_configs()?;
        let ids = assign_ids(&configs, &HashMap::new());
        let mut metrics = Vec::with_capacity(configs.len());
        for (cfg, id) in configs.into_iter().zip(ids) {
            let process = PmProcess::new(cfg, id);
            metrics.push((process.idx, process.proc_name.to_string()));
            self.processes.push(Arc::new(process));
        }
        MetricsService::sync_processes(metrics).await?;
        self.run().await
    }

    pub async fn dispatch(
        &mut self,
        rx: &mut mpsc::Receiver<RunnerCommand>,
        mut shutdown: oneshot::Receiver<()>,
    ) {
        println!("Dispatching processes...");
        let mut sys = System::new();
        let mut tick = interval(Duration::from_secs(1));

        loop {
            tokio::select! {
                biased;
                _ = &mut shutdown => {
                    rx.close();
                    break;
                }
                _ = tick.tick() => {
                    for p in &self.processes {
                        p.tick(&mut sys).await;
                    }
                    // Exited applications stay in sysinfo's table (it has no way
                    // to drop one entry); start over once enough have piled up.
                    // The next sample shows 0% CPU, as after any start.
                    if sys.processes().len() > self.processes.len() + STALE_PROCESS_ENTRIES {
                        sys = System::new();
                    }
                }

                cmd = rx.recv() => {
                    let Some(cmd) = cmd else {
                        eprintln!("[pm3] command channel closed");
                        break;
                    };

                    if let Err(e) = self.handle_command(cmd, &mut sys).await {
                        eprintln!("[pm3] handle_command error: {e:?}");
                    }
                }
            }
        }
    }

    pub async fn shutdown(&self) -> Result<()> {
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

    /// Runs `op` for every process concurrently, off the dispatch loop, then
    /// replies with a summary. Waiting for applications to exit never blocks
    /// other commands or monitoring.
    fn spawn_batch<F, Fut>(
        procs: Vec<Arc<PmProcess>>,
        mut failed: Vec<String>,
        verb: &'static str,
        reply: oneshot::Sender<anyhow::Result<String>>,
        op: F,
    ) where
        F: Fn(Arc<PmProcess>) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<bool>> + Send + 'static,
    {
        let mut set = JoinSet::new();
        for p in procs {
            let (idx, name) = (p.idx, p.proc_name.clone());
            let fut = op(p);
            set.spawn(async move { (idx, name, fut.await) });
        }
        tokio::spawn(async move {
            let mut done = Vec::new();
            while let Some(res) = set.join_next().await {
                match res {
                    Ok((idx, _, Ok(true))) => done.push((idx, idx.to_string())),
                    Ok((_, _, Ok(false))) => {}
                    Ok((idx, name, Err(e))) => failed.push(format!("{name} ({idx}): {e}")),
                    Err(e) => failed.push(format!("task failed: {e}")),
                }
            }
            done.sort();
            let done: Vec<String> = done.into_iter().map(|(_, s)| s).collect();
            let _ = reply.send(Ok(summary(verb, &done, &failed)));
        });
    }

    async fn handle_command(
        &mut self,
        cmd: RunnerCommand,
        system: &mut System,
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
                        let _ = reply.send(Err(anyhow::anyhow!(
                            "process '{}' already exists ({}); use `pm3 restart {}`",
                            config.proc_name,
                            existing.idx,
                            config.proc_name
                        )));
                        return Ok(());
                    }
                    // Stopped/exited: start the saved definition again.
                    existing.set_desired_active(true).await;
                    let result = existing.awake().await.map(|_| {
                        format!(
                            "Started existing process {} ({})",
                            existing.proc_name, existing.idx
                        )
                    });
                    let _ = reply.send(result);
                    return Ok(());
                }

                // Ids are the daemon's to give; one in the request is ignored.
                let process = PmProcess::new(config, idx::alloc_id());

                if let Err(e) = process.awake().await {
                    let _ = reply.send(Err(e));
                    return Ok(());
                }

                if let Err(e) =
                    MetricsService::sync_new_process((process.idx, process.proc_name.to_string()))
                        .await
                {
                    eprintln!("[pm3] metrics registration failed: {e}");
                }

                self.processes.push(Arc::new(process));

                let _ = reply.send(Ok("Started successfully".to_string()));

                Ok(())
            }
            RunnerCommand::Stop {
                stop_programs,
                reply,
            } => {
                let (procs, missing) = self.resolve(&stop_programs);
                for p in &procs {
                    p.set_desired_active(false).await;
                }
                Self::spawn_batch(procs, missing, "stopped", reply, |p| async move {
                    // A pending automatic restart counts as running: stopping cancels it.
                    let was_active = p.is_active().await;
                    p.terminate(None).await.map(|ran| ran || was_active)
                });
                Ok(())
            }
            RunnerCommand::List { reply } => {
                let mut lines: Vec<String> = Vec::with_capacity(self.processes.len());

                for process in &self.processes {
                    match process.get_current_status(system).await {
                        Ok(info) => lines.push(info.to_qs_line()),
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

                let _ = reply.send(Ok(out));
                Ok(())
            }
            RunnerCommand::ListPrograms { reply } => {
                let out: Vec<String> = self
                    .processes
                    .iter()
                    .map(|p| format!("{} {}", p.idx, p.proc_name))
                    .collect();
                let _ = reply.send(Ok(out.join(" ")));
                Ok(())
            }
            RunnerCommand::Logs {
                stream,
                lines,
                programs,
            } => {
                // Names and ids both work; no targets means every process.
                let (procs, missing) = self.resolve(&programs);
                if procs.is_empty() && !missing.is_empty() {
                    let _ = stream.try_send(Err(anyhow::anyhow!(missing.join("; "))));
                    return Ok(());
                }
                let ids: Vec<u64> = procs.iter().map(|p| p.idx).collect();
                let shared_sender = self.subs_sender.clone();
                let lines = lines.min(MAX_LOG_LINES) as usize;

                tokio::spawn(async move {
                    // The tail first, then live output; read here so a large
                    // tail never holds up the log writer.
                    for idx in &ids {
                        if !LoggingService::send_tail(*idx, lines, &stream).await {
                            return;
                        }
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
                let (procs, missing) = self.resolve(&restart_programs);
                Self::spawn_batch(procs, missing, "restarted", reply, |p| async move {
                    p.restart().await.map(|_| true)
                });
                Ok(())
            }
            RunnerCommand::Delete {
                programs: delete_programs,
                reply,
            } => {
                let (procs, missing) = self.resolve(&delete_programs);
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
                        Ok(true)
                    }
                });
                Ok(())
            }
            RunnerCommand::Flush { programs, reply } => {
                let (procs, _) = self.resolve(&programs);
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
                        .unwrap_or_else(|_| Err(anyhow::anyhow!("log service stopped")));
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
        }
    }

    /// Status, full definition and log locations of one process, as JSON.
    async fn describe(&self, target: &str, system: &mut System) -> anyhow::Result<String> {
        if target.is_empty() || target == "all" {
            anyhow::bail!("describe takes one process id or name");
        }
        let (procs, _) = self.resolve(&[target.to_string()]);
        let Some(p) = procs.first() else {
            anyhow::bail!("{target}: not found");
        };
        let mut out = p.get_current_status(system).await?.to_json();
        let config = p.config().await;
        let (stdout, stderr) = LoggingService::log_paths(&config.proc_name);
        out["logs"] = serde_json::json!({
            "stdout": stdout,
            "stderr": stderr,
            "rotate_bytes": config.max_log_bytes(),
            "archives": LOG_ARCHIVES,
        });
        out["config"] = serde_json::to_value(&config)?;
        // Names only: values can be secrets.
        let env_path = env_file::path(&config.proc_name);
        let keys: Vec<String> = match std::fs::read_to_string(&env_path) {
            Ok(text) => env_file::parse(&text)
                .map(|v| v.into_keys().collect())
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        out["env_file"] = serde_json::json!(env_path);
        out["env_keys"] = serde_json::json!(keys);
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
        for proc in &self.processes {
            proc.dump_config(&new_dir).await?;
        }

        if tokio::fs::try_exists(&old_dir).await? {
            tokio::fs::remove_dir_all(&old_dir).await?;
        }
        if tokio::fs::try_exists(&configs_dir).await? {
            tokio::fs::rename(&configs_dir, &old_dir).await?;
        }
        tokio::fs::rename(&new_dir, &configs_dir).await?;

        Ok(format!(
            "{} configs saved to ~/.pm3/configs (backup created in ~/.pm3/configs.old)",
            self.processes.len()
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
            Ok(configs) => configs,
            Err(e) => {
                let _ = reply.send(Err(e.into()));
                return Ok(());
            }
        };

        let previous: HashMap<u64, Arc<str>> = self
            .processes
            .iter()
            .map(|p| (p.idx, p.proc_name.clone()))
            .collect();
        let old: Vec<Arc<PmProcess>> = std::mem::take(&mut self.processes);
        for p in &old {
            p.set_desired_active(false).await;
        }

        let cnt = configs.len();
        let ids = assign_ids(&configs, &previous);
        for gone in previous.keys().filter(|id| !ids.contains(id)) {
            forget(&self.subs_sender, *gone).await;
        }
        let mut metrics_processes = Vec::with_capacity(cnt);
        for (cfg, id) in configs.into_iter().zip(ids) {
            let process = PmProcess::new(cfg, id);
            metrics_processes.push((process.idx, process.proc_name.to_string()));
            self.processes.push(Arc::new(process));
        }
        MetricsService::sync_processes(metrics_processes).await?;

        let new = self.processes.clone();
        tokio::spawn(async move {
            // The old applications must be gone first: the new ones may use
            // the same ports and log files.
            let mut stops = JoinSet::new();
            for proc in old {
                stops.spawn(async move { (proc.proc_name.clone(), proc.terminate(None).await) });
            }
            let mut failed = Vec::new();
            while let Some(res) = stops.join_next().await {
                match res {
                    Ok((_, Ok(_))) => {}
                    Ok((name, Err(e))) => failed.push(format!("{name}: {e}")),
                    Err(e) => failed.push(e.to_string()),
                }
            }
            Self::start_all(new).await;

            let mut msg = format!("PM3 has started {cnt} processes from ~/.pm3/configs");
            if !failed.is_empty() {
                msg.push_str(&format!("; failed to stop: {}", failed.join("; ")));
            }
            let _ = reply.send(Ok(msg));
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
