use super::proc_tree::{Sampler, TreeStats, uid_of};
use crate::logging::logging_service::LoggingService;
use crate::metrics::metrics_service::MetricsLog;
use crate::metrics::metrics_service::MetricsService;
use crate::models::pm3_config::PmProcessConfig;
use crate::utils::get_process_users::username_by_user_id;
use crate::utils::pm3_safe_cfg_handler;
use pm3_common::config::format_size;
use pm3_common::cron::Cron;
use pm3_common::protocol::ErrorReport;
use pm3_common::time::Civil;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;
use tokio::time::Instant;

use tokio::process::{Child, Command};

const BACKOFF_BASE: Duration = Duration::from_millis(100);
const BACKOFF_MAX: Duration = Duration::from_secs(15);
/// Samples in a row over `max-memory` before a restart.
pub const MEMORY_SAMPLES: u32 = 3;

/// Why the application was (or is about to be) started again.
#[derive(Debug, Clone, PartialEq)]
pub enum RestartReason {
    /// Exited on its own: its code, or the signal that killed it.
    Exited {
        code: i32,
        signal: Option<i32>,
    },
    /// The tree stayed above `max-memory`.
    Memory {
        used: u64,
        limit: u64,
    },
    Cron(String),
    Apply,
    ByHand,
}

impl std::fmt::Display for RestartReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exited {
                signal: Some(sig), ..
            } => write!(f, "killed by signal {}", signal_name(*sig)),
            Self::Exited { code, .. } => write!(f, "exited with code {code}"),
            Self::Memory { used, limit } => write!(
                f,
                "memory {} over max-memory {} for {MEMORY_SAMPLES} samples in a row",
                mib(*used),
                format_size(*limit)
            ),
            Self::Cron(expr) => write!(f, "cron \"{expr}\""),
            Self::Apply => f.write_str("pm3 apply"),
            Self::ByHand => f.write_str("pm3 restart"),
        }
    }
}

fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / 1024.0 / 1024.0)
}

/// `SIGKILL (9)`; just the number for others.
pub fn signal_name(sig: i32) -> String {
    let name = match sig {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        6 => "SIGABRT",
        7 => "SIGBUS",
        8 => "SIGFPE",
        9 => "SIGKILL",
        11 => "SIGSEGV",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        _ => return sig.to_string(),
    };
    format!("{name} ({sig})")
}

#[derive(Debug)]
pub struct PmProcess {
    pub idx: u64,
    pub proc_name: Arc<str>,
    inner: Mutex<PmProcessInner>,
    /// Held while the application is stopped and started again, so two
    /// restarts at once cannot both start a copy.
    cycling: Mutex<()>,
}

#[derive(Debug)]
struct PmProcessInner {
    config: PmProcessConfig,
    handle: Option<Child>,
    process_status: PmProcessStatus,
    #[cfg(unix)]
    process_group: Option<u32>,
    started_at: Option<Instant>,
    /// Wall-clock start time (Unix seconds) of the current run.
    started_unix: Option<u64>,
    /// Exit code of the previous run, kept while the process runs again.
    last_exit: Option<i32>,
    /// The signal that ended the previous run, if one did.
    last_signal: Option<i32>,
    /// The last restart: why, and when (Unix seconds).
    last_restart: Option<(RestartReason, u64)>,
    /// Why the scheduled automatic restart happens.
    pending: Option<RestartReason>,
    /// The last sample of the tree, and its owner, for the current run.
    stats: Option<TreeStats>,
    user: Option<String>,
    /// Samples in a row above `max-memory`.
    over_memory: u32,
    cron: Option<Cron>,
    /// When the schedule restarts the process next (Unix seconds).
    next_cron: Option<i64>,
    /// The local minute of the last scheduled restart.
    last_cron: Option<Civil>,
    /// Automatic restarts since the process was added or last started by hand.
    restarts: u32,
    /// Consecutive exits that happened before `min_uptime`.
    fast_exits: u32,
    restart_at: Option<Instant>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub enum PmProcessStatus {
    Disabled,
    #[default]
    NotStarted,
    Initializing,
    InitializingFailed,
    Running,
    Stopping,
    Stopped,
    /// Exited on its own; an automatic restart is scheduled.
    Restarting,
    /// Exited with a non-zero code and is not restarted.
    Exited(i32),
    /// Exited with code 0 and is not restarted.
    Finished(i32),
    /// Kept crashing; gave up after `max_restarts`.
    Errored(i32),
    /// Exited with one of its `stop-exit-codes`: done, not restarted.
    StoppedWithCode(i32),
}

#[derive(Debug, Default)]
pub struct PmProcessStatusInfo {
    id: u64,
    name: String,
    status: PmProcessStatus,
    pid: Option<u32>,
    uptime: Option<u64>,
    cpu_usage: Option<f32>,
    memory_usage: Option<u64>,
    user: Option<String>,
    restarts: u32,
    started_at: Option<u64>,
    last_exit: Option<i32>,
    last_signal: Option<i32>,
    procs: Option<u32>,
    root_cpu: Option<f32>,
    root_mem: Option<u64>,
    last_restart: Option<(RestartReason, u64)>,
    next_cron: Option<i64>,
}

impl PmProcessStatusInfo {
    pub fn to_qs_line(&self) -> String {
        fn enc(s: &str) -> String {
            let mut out = String::with_capacity(s.len() + s.len() / 2);
            for &b in s.as_bytes() {
                let ok = matches!(
                    b,
                    b'A'..=b'Z'
                        | b'a'..=b'z'
                        | b'0'..=b'9'
                        | b'-'
                        | b'.'
                        | b'_'
                        | b'~'
                );
                if ok {
                    out.push(b as char);
                } else {
                    out.push('%');
                    out.push_str(&format!("{:02X}", b));
                }
            }
            out
        }

        fn push_kv(dst: &mut String, k: &str, v: &str) {
            if !dst.is_empty() {
                dst.push('&');
            }
            dst.push_str(&enc(k));
            dst.push('=');
            dst.push_str(&enc(v));
        }

        fn push_opt<T: ToString>(dst: &mut String, k: &str, v: Option<T>) {
            if let Some(v) = v {
                push_kv(dst, k, &v.to_string());
            }
        }

        let mut s = String::new();

        push_kv(&mut s, "id", &self.id.to_string());
        push_kv(&mut s, "name", &self.name);

        let (status, exit_code) = self.status.label();
        push_kv(&mut s, "status", status);
        push_opt(&mut s, "exit_code", exit_code);
        push_kv(&mut s, "restarts", &self.restarts.to_string());
        push_opt(&mut s, "last_exit", self.last_exit);
        push_opt(&mut s, "started_at", self.started_at);

        push_opt(&mut s, "pid", self.pid);
        push_opt(&mut s, "uptime", self.uptime);

        if let Some(cpu) = self.cpu_usage {
            push_kv(&mut s, "cpu", &format!("{:.5}", cpu));
        }

        push_opt(&mut s, "mem", self.memory_usage);
        push_opt(&mut s, "procs", self.procs);

        if let Some(user) = &self.user {
            push_kv(&mut s, "user", user);
        }

        s
    }
}

impl PmProcessStatusInfo {
    /// The fields of `to_qs_line` as JSON (for `describe`).
    pub fn to_json(&self) -> serde_json::Value {
        let (status, exit_code) = self.status.label();
        serde_json::json!({
            "id": self.id,
            "name": self.name,
            "status": status,
            "exit_code": exit_code,
            "restarts": self.restarts,
            "last_exit": self.last_exit,
            "started_at": self.started_at,
            "pid": self.pid,
            "uptime": self.uptime,
            "cpu": self.cpu_usage,
            "mem": self.memory_usage,
            "user": self.user,
            "procs": self.procs,
            "root_cpu": self.root_cpu,
            "root_mem": self.root_mem,
            "last_signal": self.last_signal,
            "last_restart": self.last_restart.as_ref().map(|(reason, at)| serde_json::json!({
                "reason": reason.to_string(),
                "at": at,
            })),
            "next_cron": self.next_cron,
        })
    }
}

impl PmProcessStatus {
    /// Status as the CLI shows it, with the exit code of a process that is not restarted.
    pub fn label(&self) -> (&'static str, Option<i32>) {
        match *self {
            PmProcessStatus::Running | PmProcessStatus::Initializing => ("running", None),
            PmProcessStatus::Restarting => ("restarting", None),
            PmProcessStatus::Exited(code) | PmProcessStatus::Finished(code) => {
                ("exited", Some(code))
            }
            PmProcessStatus::Errored(code) => ("errored", Some(code)),
            PmProcessStatus::StoppedWithCode(code) => ("stopped", Some(code)),
            _ => ("stopped", None),
        }
    }

    /// Whether the process is (or should shortly be) running.
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            PmProcessStatus::NotStarted
                | PmProcessStatus::Initializing
                | PmProcessStatus::Running
                | PmProcessStatus::Restarting
        )
    }
}

/// Delay before automatic restart number `fast_exits` (0 after a healthy run).
pub fn restart_backoff(fast_exits: u32) -> Duration {
    BACKOFF_BASE
        .saturating_mul(1u32 << fast_exits.min(16))
        .min(BACKOFF_MAX)
}

impl PmProcessInner {
    fn new(config: PmProcessConfig, status: PmProcessStatus) -> Self {
        let mut inner = PmProcessInner {
            config,
            handle: None,
            process_status: status,
            #[cfg(unix)]
            process_group: None,
            started_at: None,
            started_unix: None,
            last_exit: None,
            last_signal: None,
            last_restart: None,
            pending: None,
            stats: None,
            user: None,
            over_memory: 0,
            cron: None,
            next_cron: None,
            last_cron: None,
            restarts: 0,
            fast_exits: 0,
            restart_at: None,
        };
        inner.schedule();
        inner
    }

    /// Reads the schedule of the definition and when it is due next.
    fn schedule(&mut self) {
        self.cron = self
            .config
            .cron
            .as_deref()
            .and_then(|c| Cron::parse(c).ok());
        self.next_cron = self
            .cron
            .as_ref()
            .and_then(|c| c.next_run(unix_now() as i64, self.last_cron.as_ref()));
    }

    /// Records an exit (or a failed automatic start) and decides what happens next.
    fn on_exit(&mut self, code: i32, signal: Option<i32>, uptime: Option<Duration>, name: &str) {
        self.handle = None;
        self.started_at = None;
        self.started_unix = None;
        self.stats = None;
        self.over_memory = 0;
        self.last_exit = Some(code);
        self.last_signal = signal;
        let policy = &self.config.restart;
        if signal.is_none() && self.config.stop_exit_codes.contains(&code) {
            self.process_status = PmProcessStatus::StoppedWithCode(code);
            self.restart_at = None;
            println!(
                "Process {name} exited with code {code}, one of its stop-exit-codes; not restarting"
            );
            return;
        }
        if !(self.config.active && policy.autorestart) {
            self.process_status = if code == 0 {
                PmProcessStatus::Finished(code)
            } else {
                PmProcessStatus::Exited(code)
            };
            println!("Process {name} exited with code {code}");
            return;
        }
        let healthy = uptime.is_some_and(|u| u >= Duration::from_millis(policy.min_uptime_ms));
        self.fast_exits = if healthy { 0 } else { self.fast_exits + 1 };
        if self.fast_exits > policy.max_restarts {
            self.process_status = PmProcessStatus::Errored(code);
            self.restart_at = None;
            eprintln!(
                "[pm3] {name} exited with code {code} {} times in a row within {} ms; not restarting",
                self.fast_exits, policy.min_uptime_ms
            );
            return;
        }
        let delay = restart_backoff(self.fast_exits).max(Duration::from_millis(policy.delay_ms));
        self.process_status = PmProcessStatus::Restarting;
        self.restart_at = Some(Instant::now() + delay);
        self.pending = Some(RestartReason::Exited { code, signal });
        println!("Process {name} exited with code {code}; restarting in {delay:?}");
    }
}

impl PmProcess {
    pub fn new(mut cfg: PmProcessConfig, idx: u64) -> Self {
        cfg.id = Some(idx);
        let starting_status = match cfg.active {
            true => PmProcessStatus::NotStarted,
            false => PmProcessStatus::Disabled,
        };

        let proc_name: Arc<str> = cfg.proc_name.clone().into();

        PmProcess {
            idx,
            proc_name,
            cycling: Mutex::new(()),
            inner: Mutex::new(PmProcessInner::new(cfg, starting_status)),
        }
    }

    pub async fn awake(&self) -> anyhow::Result<()> {
        let cfg = {
            let mut guard = self.inner.lock().await;
            guard.process_status = PmProcessStatus::Initializing;
            guard.config.clone()
        };

        let result = self.spawn(&cfg).await;
        if result.is_err() {
            self.set_status(PmProcessStatus::InitializingFailed).await;
        }
        result
    }

    async fn spawn(&self, cfg: &PmProcessConfig) -> anyhow::Result<()> {
        let filename_abs = PathBuf::from(&cfg.exec_name);
        let env_path = super::env_file::path(&cfg.proc_name);
        let failure = |cause: &dyn std::fmt::Display| spawn_report(cfg, &env_path, cause);

        if !filename_abs.exists() {
            let report = failure(&"the executable does not exist");
            if let Some(file) = &cfg.infra_file {
                return Err(report.hint(infra_hint("exec", file)).into());
            }
            return Err(report
                .hint("the path was fixed when the process was created; if the program moved or was reinstalled, create it again: pm3 delete NAME, then pm3 start ...")
                .hint(format!("or edit `exec` in ~/.pm3/configs/{}.kdl and run pm3 revive", cfg.proc_name))
                .into());
        }
        if !cfg.exec_dir.is_dir() {
            let report = failure(&"the working directory (cwd) does not exist");
            if let Some(file) = &cfg.infra_file {
                return Err(report.hint(infra_hint("cwd", file)).into());
            }
            return Err(report
                .hint(format!(
                    "create it, or change `cwd` in ~/.pm3/configs/{}.kdl and run pm3 revive",
                    cfg.proc_name
                ))
                .into());
        }

        let (stdout, stderr) = LoggingService::get_logging_pair(self.idx, cfg).map_err(|e| {
            let dir = LoggingService::log_dir(cfg);
            failure(&format_args!("cannot open its log files: {e:#}"))
                .detail("logs", dir.display())
                .hint(format!(
                    "check that {} can be created and written by this user and the disk is not full",
                    dir.display()
                ))
        })?;

        // The process's whole environment is its `.env` file.
        let env = super::env_file::load(&cfg.proc_name).map_err(|e| {
            failure(&format_args!("{e:#}")).hint(format!(
                "fix that line in {}, then: pm3 restart {}",
                env_path.display(),
                cfg.proc_name
            ))
        })?;

        let mut command = Command::new(&filename_abs);
        command
            .env_clear()
            .envs(&env)
            .current_dir(&cfg.exec_dir)
            .args(&cfg.exec_args)
            .stdout(stdout)
            .stderr(stderr);
        #[cfg(unix)]
        command.process_group(0);
        let child = command
            .spawn()
            .map_err(|e| explain_spawn_error(failure(&e), &e, &filename_abs, &cfg.proc_name))?;
        // Command owns its configured pipe writers even after spawn. Drop them now
        // so EOF depends only on the application and its descendants.
        drop(command);

        let mut guard = self.inner.lock().await;
        #[cfg(unix)]
        {
            guard.process_group = child.id();
        }
        guard.handle = Some(child);
        guard.started_at = Some(Instant::now());
        guard.started_unix = Some(unix_now());
        guard.restart_at = None;
        guard.stats = None;
        guard.user = None;
        guard.over_memory = 0;
        guard.process_status = PmProcessStatus::Running;
        Ok(())
    }

    /// Notes a restart: `[pm3] restarted: REASON` in the process's log, the
    /// reason for `describe`.
    async fn record_restart(&self, reason: RestartReason) {
        LoggingService::note(self.idx, &format!("[pm3] restarted: {reason}")).await;
        self.inner.lock().await.last_restart = Some((reason, unix_now()));
    }

    /// Starts restart counting over (`pm3 reset`); the application is not
    /// touched.
    pub async fn reset_counters(&self) {
        let mut guard = self.inner.lock().await;
        guard.fast_exits = 0;
        guard.restarts = 0;
        guard.over_memory = 0;
    }

    /// Marks the process as wanted (or not) by the user. Starting by hand also
    /// clears the crash-loop counters.
    pub async fn set_desired_active(&self, active: bool) {
        let mut guard = self.inner.lock().await;
        guard.config.active = active;
        if active {
            guard.fast_exits = 0;
            guard.restarts = 0;
        } else {
            guard.restart_at = None;
        }
    }

    /// Stops the application: SIGTERM to its process group, up to
    /// `kill_timeout_ms` for it to exit, then SIGKILL for whatever remains.
    /// The process lock is not held while waiting. Returns whether anything was running.
    pub async fn terminate(&self, grace: Option<Duration>) -> anyhow::Result<bool> {
        let (child, group, grace) = {
            let mut guard = self.inner.lock().await;
            guard.restart_at = None;
            let child = guard.handle.take();
            #[cfg(unix)]
            let group = guard.process_group.take();
            #[cfg(not(unix))]
            let group: Option<u32> = None;
            let grace =
                grace.unwrap_or_else(|| Duration::from_millis(guard.config.kill_timeout_ms));
            guard.process_status = if child.is_some() {
                PmProcessStatus::Stopping
            } else {
                PmProcessStatus::Stopped
            };
            (child, group, grace)
        };
        let Some(mut child) = child else {
            return Ok(false);
        };

        let result = terminate_child(&mut child, group, grace, &self.proc_name).await;
        let mut guard = self.inner.lock().await;
        match result {
            Ok(()) => {
                guard.started_at = None;
                guard.started_unix = None;
                guard.stats = None;
                guard.process_status = PmProcessStatus::Stopped;
                Ok(true)
            }
            Err(error) => {
                // Keep tracking whatever we failed to stop.
                #[cfg(unix)]
                {
                    guard.process_group = group;
                }
                guard.handle = Some(child);
                guard.process_status = PmProcessStatus::Running;
                Err(error.into())
            }
        }
    }

    /// Daemon shutdown: same as `terminate`, with the process's own
    /// `kill-timeout-ms`.
    pub async fn shutdown(&self) -> anyhow::Result<()> {
        self.terminate(None).await.map(|_| ())
    }

    /// The longest stop grace period of `processes`, in milliseconds.
    pub async fn max_kill_timeout(processes: &[Arc<PmProcess>]) -> u64 {
        let mut max = 0;
        for p in processes {
            max = max.max(p.inner.lock().await.config.kill_timeout_ms);
        }
        max
    }

    pub async fn get_current_status(
        &self,
        sampler: &mut Sampler,
    ) -> anyhow::Result<PmProcessStatusInfo> {
        let mut guard = self.inner.lock().await;
        let base = PmProcessStatusInfo {
            id: self.idx,
            name: self.proc_name.to_string(),
            status: guard.process_status.clone(),
            restarts: guard.restarts,
            started_at: guard.started_unix,
            last_exit: guard.last_exit,
            last_signal: guard.last_signal,
            last_restart: guard.last_restart.clone(),
            next_cron: guard.next_cron,
            ..Default::default()
        };

        let Some(pid) = guard.handle.as_ref().and_then(|c| c.id()) else {
            return Ok(base);
        };
        // The runner samples every tree each second; a process started since
        // the last tick has only its first PID read, without CPU.
        let stats = match guard.stats {
            Some(stats) => Some(stats),
            None => sampler.root_only(pid),
        };
        if guard.user.is_none() {
            guard.user = user_of(pid);
        }
        let uptime = guard.started_at.map(|t| t.elapsed().as_secs());
        Ok(PmProcessStatusInfo {
            pid: Some(pid),
            uptime,
            cpu_usage: stats.map(|s| s.cpu),
            memory_usage: stats.map(|s| s.mem),
            procs: stats.map(|s| s.procs),
            root_cpu: stats.map(|s| s.root_cpu),
            root_mem: stats.map(|s| s.root_mem),
            user: guard.user.clone(),
            ..base
        })
    }

    /// Stops (if needed) and starts the application again, by hand.
    pub async fn restart(&self) -> anyhow::Result<()> {
        self.set_desired_active(true).await;
        self.cycle(None, RestartReason::ByHand).await
    }

    /// Stops the application (if it runs), waiting `grace` or its
    /// `kill-timeout-ms`, and starts it again unless it was stopped or
    /// deleted meanwhile.
    pub async fn cycle(
        &self,
        grace: Option<Duration>,
        reason: RestartReason,
    ) -> anyhow::Result<()> {
        let _cycling = self.cycling.lock().await;
        self.terminate(grace).await?;
        if !self.config().await.active {
            return Ok(());
        }
        self.record_restart(reason).await;
        self.awake().await
    }

    /// A restart the daemon decided on (memory limit, schedule): counted
    /// like one after a crash.
    fn restart_in_background(self: &Arc<Self>, reason: RestartReason) {
        println!("[pm3] restarting {}: {reason}", self.proc_name);
        let p = Arc::clone(self);
        tokio::spawn(async move {
            match p.cycle(None, reason).await {
                Ok(()) => p.inner.lock().await.restarts += 1,
                Err(e) => eprintln!("[pm3] {} restart failed: {e:#}", p.proc_name),
            }
        });
    }

    /// Replaces the definition; the running application keeps the old one
    /// until it is restarted. The id stays.
    pub async fn set_config(&self, mut config: PmProcessConfig) {
        config.id = Some(self.idx);
        let mut guard = self.inner.lock().await;
        guard.config = config;
        guard.fast_exits = 0;
        guard.restarts = 0;
        guard.over_memory = 0;
        guard.schedule();
        if !guard.config.active {
            guard.restart_at = None;
        }
    }

    /// The status of a process that should be running but is not, and will not
    /// start again by itself. One that ran to its end (`autorestart=#false`)
    /// has done what it should.
    pub async fn stalled(&self) -> Option<&'static str> {
        let guard = self.inner.lock().await;
        if !guard.config.active {
            return None;
        }
        match guard.process_status {
            PmProcessStatus::Errored(_) => Some("gave up after repeated crashes"),
            PmProcessStatus::InitializingFailed
            | PmProcessStatus::Stopped
            | PmProcessStatus::Disabled => Some("not running"),
            _ => None,
        }
    }

    /// One runner tick: performs a due automatic restart, or checks whether the
    /// application has exited, reports its metrics and applies its memory
    /// limit and schedule.
    pub async fn tick(self: &Arc<Self>, sampler: &mut Sampler) {
        let due = {
            let guard = self.inner.lock().await;
            guard.process_status == PmProcessStatus::Restarting
                && guard.restart_at.is_some_and(|at| at <= Instant::now())
        };
        if due {
            // Never while a restart by hand is under way; nor wait for it here.
            let Ok(_cycling) = self.cycling.try_lock() else {
                return;
            };
            let reason = {
                let mut guard = self.inner.lock().await;
                if guard.process_status != PmProcessStatus::Restarting {
                    return;
                }
                guard.pending.take().unwrap_or(RestartReason::Exited {
                    code: guard.last_exit.unwrap_or(-1),
                    signal: guard.last_signal,
                })
            };
            self.record_restart(reason).await;
            match self.awake().await {
                Ok(()) => self.inner.lock().await.restarts += 1,
                Err(e) => {
                    eprintln!("[pm3] {} automatic restart failed: {e}", self.proc_name);
                    self.inner
                        .lock()
                        .await
                        .on_exit(-1, None, None, &self.proc_name);
                }
            }
            return;
        }
        self.monitor(sampler).await;
    }

    async fn monitor(self: &Arc<Self>, sampler: &mut Sampler) {
        let name = self.proc_name.clone();

        let mut guard = self.inner.lock().await;

        // The schedule runs whether or not the process does; only a running
        // one is restarted, and missed times are not made up for.
        let now = unix_now() as i64;
        let mut cron_due = None;
        if let Some(at) = guard.next_cron
            && at <= now
        {
            let fired = pm3_common::time::local(at);
            guard.last_cron = Some(fired);
            guard.next_cron = guard
                .cron
                .as_ref()
                .and_then(|c| c.next_run(now.max(at), Some(&fired)));
            if guard.handle.is_some() && guard.process_status == PmProcessStatus::Running {
                cron_due = guard.config.cron.clone();
            }
        }

        let Some(child) = guard.handle.as_mut() else {
            return;
        };

        let pid_u32 = child.id().unwrap_or(0);

        match child.try_wait() {
            Ok(Some(status)) => {
                let code = status.code().unwrap_or(-1);
                #[cfg(unix)]
                let signal = std::os::unix::process::ExitStatusExt::signal(&status);
                #[cfg(not(unix))]
                let signal = None;

                #[cfg(unix)]
                if let Some(group) = guard.process_group.take()
                    && let Err(error) = signal_group(group, libc::SIGKILL)
                {
                    eprintln!("[pm3] descendant cleanup failed: {error}");
                }

                let uptime = guard.started_at.map(|t| t.elapsed());
                guard.on_exit(code, signal, uptime, &name);
                return;
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("[pm3] {name} [process] try_wait error: {e}");
                return;
            }
        }

        if let Some(expr) = cron_due {
            drop(guard);
            self.restart_in_background(RestartReason::Cron(expr));
            return;
        }

        let Some(stats) = sampler.tree(pid_u32) else {
            return;
        };
        guard.stats = Some(stats);
        let over_limit = match guard.config.max_memory {
            Some(limit) if stats.mem > limit => {
                guard.over_memory += 1;
                (guard.over_memory >= MEMORY_SAMPLES).then_some(limit)
            }
            _ => {
                guard.over_memory = 0;
                None
            }
        };
        if over_limit.is_some() {
            guard.over_memory = 0;
        }
        drop(guard);

        let metrics_log = MetricsLog {
            external_id: self.idx,
            cpu_usage: stats.cpu,
            memory_usage: stats.mem,
        };
        if let Err(e) = MetricsService::get_metrics_handle().send(metrics_log).await {
            eprintln!("Failed to send metrics log: {e}");
        }
        if let Some(limit) = over_limit {
            self.restart_in_background(RestartReason::Memory {
                used: stats.mem,
                limit,
            });
        }
    }

    /// Writes the definition (with the desired state) into `dir`.
    pub async fn dump_config(&self, dir: &Path) -> anyhow::Result<PathBuf> {
        let config = self.inner.lock().await.config.clone();
        pm3_safe_cfg_handler::save_config(&config, dir)
    }

    pub async fn config(&self) -> PmProcessConfig {
        self.inner.lock().await.config.clone()
    }

    pub async fn is_active(&self) -> bool {
        self.inner.lock().await.process_status.is_active()
    }

    pub async fn set_status(&self, status: PmProcessStatus) {
        self.inner.lock().await.process_status = status;
    }

    pub async fn not_initialized(&self) {
        self.set_status(PmProcessStatus::InitializingFailed).await;
    }
}

/// The name of the account that runs `pid`.
fn user_of(pid: u32) -> Option<String> {
    let uid = uid_of(pid)?;
    #[cfg(unix)]
    {
        sysinfo::Uid::try_from(uid as usize)
            .ok()
            .and_then(|uid| username_by_user_id(&uid))
    }
    #[cfg(not(unix))]
    {
        let _ = (uid, username_by_user_id);
        None
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

async fn terminate_child(
    child: &mut Child,
    group: Option<u32>,
    grace: Duration,
    name: &str,
) -> std::io::Result<()> {
    #[cfg(unix)]
    if let Some(group) = group {
        signal_group(group, libc::SIGTERM)?;
        let deadline = Instant::now() + grace;
        if let Ok(result) = tokio::time::timeout_at(deadline, child.wait()).await {
            result?;
        }
        while group_exists(group)? && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if group_exists(group)? {
            eprintln!(
                "[pm3] {name} did not stop within {} ms; killing its process group",
                grace.as_millis()
            );
        }
        signal_group(group, libc::SIGKILL)?;
        child.wait().await?;
        return Ok(());
    }
    // No process group (Windows): there is no SIGTERM equivalent.
    let _ = (group, grace, name);
    child.kill().await
}

fn infra_hint(setting: &str, infra_file: &Path) -> String {
    format!(
        "restore it, or change `{setting}` in {} and run pm3 apply there",
        infra_file.display()
    )
}

/// "cannot start NAME" with what was being started.
fn spawn_report(
    cfg: &PmProcessConfig,
    env_path: &Path,
    cause: &dyn std::fmt::Display,
) -> ErrorReport {
    let args = if cfg.exec_args.is_empty() {
        "none".to_string()
    } else {
        cfg.exec_args
            .iter()
            .map(|a| {
                if a.is_empty() || a.contains(char::is_whitespace) {
                    format!("{a:?}")
                } else {
                    a.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    ErrorReport::new(format!("cannot start {}", cfg.proc_name))
        .detail("cause", cause)
        .detail("executable", cfg.exec_name.display())
        .detail("arguments", args)
        .detail("cwd", cfg.exec_dir.display())
        .detail("env file", env_path.display())
}

/// The `#!` line of a script, if it has one.
fn shebang(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut head = [0u8; 256];
    let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
    let text = String::from_utf8_lossy(&head[..n]);
    let line = text.lines().next()?;
    line.strip_prefix("#!").map(|s| s.trim().to_string())
}

/// Turns the OS error of a failed spawn into advice.
fn explain_spawn_error(
    report: ErrorReport,
    e: &std::io::Error,
    exec: &Path,
    name: &str,
) -> ErrorReport {
    let interp = format!(
        "pm3 delete {name}, then pm3 start {} --interpreter /path/to/interpreter",
        exec.display()
    );
    match (e.kind(), e.raw_os_error()) {
        (std::io::ErrorKind::PermissionDenied, _) => report
            .hint(format!("the file is not executable: chmod +x {}", exec.display()))
            .hint(format!("or run it through its interpreter: {interp}")),
        // ENOEXEC: no #! line and not a binary for this system.
        (_, Some(8)) => report
            .detail("file", "not a program this system can run (no #! line, or built for another CPU)")
            .hint(format!("start it through its interpreter: {interp}")),
        (std::io::ErrorKind::NotFound, _) => match shebang(exec) {
            Some(line) => report
                .detail("#! line", &line)
                .hint(format!(
                    "the interpreter named on the script's first line ({}) is not installed at that path",
                    line.split_whitespace().next().unwrap_or(&line)
                ))
                .hint("note: `#!/usr/bin/env NAME` looks NAME up in PATH from the process's .env"),
            None => report.hint("the file vanished between the check and the start; try again"),
        },
        _ => report,
    }
}

#[cfg(unix)]
fn signal_group(pid: u32, signal: libc::c_int) -> std::io::Result<()> {
    // Each managed child is spawned in its own process group, never the daemon's.
    let result = unsafe { libc::kill(-(pid as libc::pid_t), signal) };
    if result == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(())
    } else {
        Err(error)
    }
}

#[cfg(unix)]
fn group_exists(pid: u32) -> std::io::Result<bool> {
    let result = unsafe { libc::kill(-(pid as libc::pid_t), 0) };
    if result == 0 {
        return Ok(true);
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(false)
    } else {
        Err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inner(min_uptime_ms: u64, max_restarts: u32) -> PmProcessInner {
        let root = if cfg!(windows) { "C:\\x" } else { "/x" };
        let mut config = PmProcessConfig::new("t".into(), root.into(), root.into(), vec![]);
        config.restart.min_uptime_ms = min_uptime_ms;
        config.restart.max_restarts = max_restarts;
        PmProcessInner::new(config, PmProcessStatus::Running)
    }

    #[test]
    fn backoff_doubles_and_is_capped() {
        assert_eq!(restart_backoff(0), Duration::from_millis(100));
        assert_eq!(restart_backoff(1), Duration::from_millis(200));
        assert_eq!(restart_backoff(3), Duration::from_millis(800));
        assert_eq!(restart_backoff(10), BACKOFF_MAX);
        assert_eq!(restart_backoff(u32::MAX), BACKOFF_MAX);
    }

    #[tokio::test]
    async fn crash_loop_gives_up_after_max_restarts() {
        let mut p = inner(1_000, 2);
        for _ in 0..2 {
            p.on_exit(1, None, Some(Duration::from_millis(10)), "t");
            assert_eq!(p.process_status, PmProcessStatus::Restarting);
        }
        p.on_exit(1, None, Some(Duration::from_millis(10)), "t");
        assert_eq!(p.process_status, PmProcessStatus::Errored(1));
        assert_eq!(p.last_exit, Some(1));
        assert!(
            p.config.active,
            "a crash must not change the saved desired state"
        );
    }

    #[tokio::test]
    async fn healthy_runs_reset_the_crash_counter() {
        let mut p = inner(1_000, 1);
        p.on_exit(1, None, Some(Duration::from_millis(10)), "t");
        p.on_exit(1, None, Some(Duration::from_secs(5)), "t");
        assert_eq!(p.fast_exits, 0);
        assert_eq!(p.process_status, PmProcessStatus::Restarting);
    }

    #[tokio::test]
    async fn stopped_or_non_autorestart_processes_just_exit() {
        let mut p = inner(1_000, 5);
        p.config.restart.autorestart = false;
        p.on_exit(0, None, None, "t");
        assert_eq!(p.process_status, PmProcessStatus::Finished(0));
        let mut p = inner(1_000, 5);
        p.config.active = false;
        p.on_exit(3, None, None, "t");
        assert_eq!(p.process_status, PmProcessStatus::Exited(3));
    }

    #[tokio::test]
    async fn stop_exit_codes_end_the_process_without_a_restart() {
        let mut p = inner(1_000, 5);
        p.config.stop_exit_codes = vec![0, 2];
        p.on_exit(2, None, Some(Duration::from_secs(5)), "t");
        assert_eq!(p.process_status, PmProcessStatus::StoppedWithCode(2));
        assert_eq!(p.process_status.label(), ("stopped", Some(2)));
        assert!(!p.process_status.is_active());
        // Other codes and signals still restart it.
        p.on_exit(3, None, Some(Duration::from_secs(5)), "t");
        assert_eq!(p.process_status, PmProcessStatus::Restarting);
        p.on_exit(0, Some(9), Some(Duration::from_secs(5)), "t");
        assert_eq!(p.process_status, PmProcessStatus::Restarting);
        assert_eq!(
            p.pending.as_ref().map(ToString::to_string).as_deref(),
            Some("killed by signal SIGKILL (9)")
        );
    }

    #[tokio::test]
    async fn restart_delay_is_a_floor_under_the_backoff() {
        let mut p = inner(1_000, 5);
        p.config.restart.delay_ms = 3_000;
        let before = Instant::now();
        p.on_exit(1, None, Some(Duration::from_secs(5)), "t");
        let wait = p.restart_at.unwrap() - before;
        assert!(wait >= Duration::from_millis(3_000), "{wait:?}");
        assert_eq!(
            p.pending.as_ref().map(ToString::to_string).as_deref(),
            Some("exited with code 1")
        );
    }

    #[test]
    fn reasons_read_well() {
        let memory = RestartReason::Memory {
            used: 600 << 20,
            limit: 500 << 20,
        };
        assert_eq!(
            memory.to_string(),
            "memory 600.0 MiB over max-memory 500M for 3 samples in a row"
        );
        assert_eq!(
            RestartReason::Cron("0 3 * * *".into()).to_string(),
            "cron \"0 3 * * *\""
        );
    }
}
