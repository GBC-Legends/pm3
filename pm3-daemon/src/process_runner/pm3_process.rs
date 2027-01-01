use super::jobs::{self, CurrentRun, JobState, OtherRun, Outcome, RunRecord, Trigger};
use super::proc_tree::{Sampler, TreeStats, uid_of};
use crate::logging::logging_service::LoggingService;
use crate::metrics::metrics_service::MetricsLog;
use crate::metrics::metrics_service::MetricsService;
use crate::models::pm3_config::PmProcessConfig;
use crate::scheduler::{self, Fired, Key, Purpose};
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

/// The health check of an entity: its own, or for a database the one pm3
/// does through the engine's protocol.
pub fn health_of(cfg: &PmProcessConfig) -> Option<pm3_common::config::Health> {
    if cfg.kind == pm3_common::config::Kind::Database {
        let port = cfg
            .database
            .as_ref()
            .and_then(|d| d.port.or(d.engine.default_port()));
        let mut h = pm3_common::config::Health::new(pm3_common::config::HealthCheck::Tcp {
            target: format!("tcp:{}", port.unwrap_or(0)),
        });
        h.interval_ms = 10_000;
        h.timeout_ms = 5_000;
        h.retries = 3;
        h.passes = 1;
        h.start_period_ms = 600_000;
        h.start_interval_ms = 250;
        // A slow answer is no reason to kill a database.
        h.restart_unhealthy = false;
        return Some(h);
    }
    cfg.health.clone()
}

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
    /// `pm3 reload`, one instance after another.
    Reload,
    /// The health check failed `retries` times in a row.
    Unhealthy(String),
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
            Self::Apply => f.write_str("pm3 up"),
            Self::ByHand => f.write_str("pm3 restart"),
            Self::Reload => f.write_str("pm3 reload"),
            Self::Unhealthy(why) => write!(f, "unhealthy: {why}"),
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
    /// Unique per copy: logs and metrics are kept under it. The same as
    /// `id` except for instances k > 0 of a cluster.
    pub idx: u64,
    /// The entity's id, shared by every instance of a cluster.
    pub id: u64,
    /// `Some(k)` for instance k of a cluster.
    pub instance: Option<u32>,
    pub proc_name: Arc<str>,
    inner: Mutex<PmProcessInner>,
    /// Held while the application is stopped and started again, so two
    /// restarts at once cannot both start a copy.
    cycling: Mutex<()>,
}

#[derive(Debug)]
struct PmProcessInner {
    /// The runner's key of this copy, for its timers.
    idx: u64,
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
    /// What the health check says of the current run.
    health_state: HealthState,
    /// A job's schedule, history and runs.
    job: Option<JobState>,
    /// Why the last check failed, for `pm3 describe`.
    health_note: Option<String>,
    /// Results in a row of the current run's checks.
    health_tally: super::health::Tally,
    /// Counts the runs, so a check's result goes to the run it checked.
    health_run: u64,
    health_started: Option<Instant>,
    /// The sd_notify socket of the current run (`health "notify"`).
    #[cfg(target_os = "linux")]
    notify: Option<tokio::net::UnixDatagram>,
    /// A database's run: its engine, user and how it stops.
    db: Option<Arc<crate::databases::Runtime>>,
}

/// The health of a run: `None` when the process has no check.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum HealthState {
    #[default]
    None,
    Starting,
    Healthy,
    Unhealthy,
}

impl HealthState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Starting => "starting",
            Self::Healthy => "healthy",
            Self::Unhealthy => "unhealthy",
        }
    }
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
    /// A database without a process (sqlite): its file is there.
    Ready,
}

#[derive(Debug, Default)]
pub struct PmProcessStatusInfo {
    /// Facts of the entity for `pm3 ls`: kind, project, instance, port...
    extra: Vec<(&'static str, String)>,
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
    /// What the metrics export says about this copy.
    pub fn sample(&self) -> crate::export::Sample {
        let get = |k: &str| {
            self.extra
                .iter()
                .find(|(key, _)| *key == k)
                .map(|(_, v)| v.clone())
        };
        let (status, _) = self.status.label();
        crate::export::Sample {
            name: self.name.clone(),
            project: get("project"),
            kind: get("kind").unwrap_or_else(|| "process".into()),
            instance: get("inst"),
            status,
            up: matches!(status, "running" | "ready"),
            cpu: self.cpu_usage.unwrap_or(0.0) as f64,
            mem: self.memory_usage.unwrap_or(0),
            restarts: self.restarts,
            uptime_s: self.uptime.unwrap_or(0),
        }
    }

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
        for (k, v) in &self.extra {
            push_kv(&mut s, k, v);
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
            "facts": self.extra.iter().map(|(k, v)| (k.to_string(), serde_json::json!(v))).collect::<serde_json::Map<_, _>>(),
        })
    }
}

impl PmProcessStatus {
    /// Status as the CLI shows it, with the exit code of a process that is not restarted.
    pub fn label(&self) -> (&'static str, Option<i32>) {
        match *self {
            PmProcessStatus::Running | PmProcessStatus::Initializing => ("running", None),
            PmProcessStatus::Restarting => ("restarting", None),
            PmProcessStatus::Ready => ("ready", None),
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
                | PmProcessStatus::Ready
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
    fn new(config: PmProcessConfig, status: PmProcessStatus, idx: u64) -> Self {
        let mut inner = PmProcessInner {
            idx,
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
            health_state: HealthState::None,
            health_note: None,
            health_tally: Default::default(),
            health_run: 0,
            health_started: None,
            #[cfg(target_os = "linux")]
            notify: None,
            job: None,
            db: None,
        };
        inner.rebuild_job();
        inner.schedule();
        inner
    }

    /// Reads the schedule of the definition and when it is due next, and
    /// sets the timer for it.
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
        if self.job.is_some() {
            self.arm_job();
        } else {
            self.arm_cron();
        }
    }

    /// Makes the job state for the definition, keeping the history and
    /// the runs going on.
    fn rebuild_job(&mut self) {
        let old = self.job.take();
        if self.config.kind != pm3_common::config::Kind::Job {
            return;
        }
        let Some(settings) = &self.config.job else {
            return;
        };
        let mut job = JobState::new(&self.config.proc_name, settings);
        if let Some(old) = old {
            job.history = old.history;
            job.current = old.current;
            job.others = old.others;
            job.retry = old.retry;
            job.last_civil = old.last_civil;
        }
        self.job = Some(job);
    }

    /// Sets the timer for the job's next scheduled run (none while stopped).
    fn arm_job(&mut self) {
        let key = Key::new(self.idx, Purpose::Cron);
        let active = self.config.active;
        let Some(job) = self.job.as_mut() else {
            return;
        };
        job.next_ms = if active {
            job.next_after(scheduler::wall_now_ms())
        } else {
            None
        };
        match job.next_ms {
            Some(at) => scheduler::at_wall(key, at),
            None => scheduler::cancel(key),
        }
        if !active {
            job.retry = None;
            scheduler::cancel(Key::new(self.idx, Purpose::Retry));
        }
    }

    /// Ends the job's current run: its record goes to the history, and a
    /// failed run is tried again when `retries` allow. Returns the footer
    /// for the log.
    fn end_job_run(&mut self, code: Option<i32>, signal: Option<i32>) -> Option<String> {
        let idx = self.idx;
        let settings = self.config.job.clone()?;
        let name = self.config.proc_name.clone();
        let job = self.job.as_mut()?;
        let run = job.current.take()?;
        let mut rec = run.record;
        rec.end_ms = Some(scheduler::wall_now_ms());
        rec.code = code;
        rec.signal = signal;
        rec.outcome = run.ended_by.unwrap_or(if code == Some(0) {
            Outcome::Succeeded
        } else {
            Outcome::Failed
        });
        let footer = jobs::footer(&rec);
        let attempt = rec.trigger.attempt();
        let retry = rec.outcome.retried() && attempt < settings.retries;
        if !retry && matches!(rec.outcome, Outcome::Failed | Outcome::Timeout) {
            crate::notices::event(
                &name,
                crate::notices::Level::Warn,
                &format!(
                    "job run {}{}",
                    rec.outcome.as_str(),
                    code.map(|c| format!(" (exit code {c})"))
                        .unwrap_or_default()
                ),
                Some(format!("pm3 logs {name} --run last")),
            );
        }
        job.record(&name, rec, settings.keep_runs);
        scheduler::cancel(Key::new(idx, Purpose::Timeout));
        if retry {
            job.retry = Some(Trigger::Retry(attempt + 1));
            scheduler::after(
                Key::new(idx, Purpose::Retry),
                Duration::from_millis(settings.retry_delay_ms),
            );
        }
        self.handle = None;
        self.started_at = None;
        self.started_unix = None;
        self.stats = None;
        self.last_exit = code;
        self.last_signal = signal;
        self.process_status = if self.config.active {
            PmProcessStatus::Stopped
        } else {
            PmProcessStatus::Disabled
        };
        Some(footer)
    }

    fn arm_cron(&self) {
        let key = Key::new(self.idx, Purpose::Cron);
        match self.next_cron {
            Some(at) => scheduler::at_wall(key, at.saturating_mul(1000)),
            None => scheduler::cancel(key),
        }
    }

    /// When the automatic restart happens, with its timer; None cancels it.
    fn set_restart_at(&mut self, at: Option<Instant>) {
        self.restart_at = at;
        let key = Key::new(self.idx, Purpose::Restart);
        match at {
            Some(at) => scheduler::at(key, at),
            None => scheduler::cancel(key),
        }
    }

    /// A run started: its health is `starting` until the checks say more.
    fn health_begin(&mut self) {
        self.health_run += 1;
        self.health_tally = Default::default();
        self.health_note = None;
        let key = Key::new(self.idx, Purpose::Health);
        match &health_of(&self.config) {
            None => {
                self.health_state = HealthState::None;
                scheduler::cancel(key);
            }
            Some(h) => {
                self.health_state = HealthState::Starting;
                self.health_started = Some(Instant::now());
                scheduler::after(key, Duration::from_millis(h.start_interval_ms.max(1)));
            }
        }
    }

    /// The run ended: no health to tell.
    fn health_end(&mut self) {
        self.health_run += 1;
        self.health_state = HealthState::None;
        self.health_started = None;
        #[cfg(target_os = "linux")]
        {
            self.notify = None;
        }
        scheduler::cancel(Key::new(self.idx, Purpose::Health));
    }

    /// The schedule is due (`at`, Unix seconds): notes it and sets the next
    /// time. Missed times are not made up for. Returns whether the
    /// application should be restarted now.
    fn cron_due(&mut self, at: i64) -> bool {
        let now = unix_now() as i64;
        let fired = pm3_common::time::local(at);
        self.last_cron = Some(fired);
        self.next_cron = self
            .cron
            .as_ref()
            .and_then(|c| c.next_run(now.max(at), Some(&fired)));
        self.arm_cron();
        self.handle.is_some() && self.process_status == PmProcessStatus::Running
    }

    /// Records an exit (or a failed automatic start) and decides what happens next.
    fn on_exit(&mut self, code: i32, signal: Option<i32>, uptime: Option<Duration>, name: &str) {
        self.health_end();
        self.handle = None;
        self.started_at = None;
        self.started_unix = None;
        self.stats = None;
        self.over_memory = 0;
        self.last_exit = Some(code);
        self.last_signal = signal;
        let policy = self.config.restart.clone();
        if signal.is_none() && self.config.stop_exit_codes.contains(&code) {
            self.process_status = PmProcessStatus::StoppedWithCode(code);
            self.set_restart_at(None);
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
            self.set_restart_at(None);
            crate::rules::gave_up(name, code, self.fast_exits);
            eprintln!(
                "[pm3] {name} exited with code {code} {} times in a row within {} ms; not restarting",
                self.fast_exits, policy.min_uptime_ms
            );
            return;
        }
        let delay = restart_backoff(self.fast_exits).max(Duration::from_millis(policy.delay_ms));
        self.process_status = PmProcessStatus::Restarting;
        self.set_restart_at(Some(Instant::now() + delay));
        self.pending = Some(RestartReason::Exited { code, signal });
        crate::rules::restarted(
            name,
            code,
            &crate::rules::effective(self.config.alerts.as_ref()),
        );
        println!("Process {name} exited with code {code}; restarting in {delay:?}");
    }
}

impl PmProcess {
    /// A process or a job: one copy, `idx` = `id`.
    pub fn new(mut cfg: PmProcessConfig, id: u64) -> Self {
        cfg.instance = None;
        Self::make(cfg, id, None)
    }

    /// Instance `k` of a cluster.
    pub fn new_instance(cfg: PmProcessConfig, id: u64, k: u32) -> Self {
        Self::make(cfg, id, Some(k))
    }

    /// Every copy of an entity: one, or one per instance of a cluster.
    pub fn copies(cfg: PmProcessConfig, id: u64) -> Vec<Self> {
        if cfg.kind == pm3_common::config::Kind::Cluster {
            (0..cfg.instances.max(1))
                .map(|k| Self::new_instance(cfg.clone(), id, k))
                .collect()
        } else {
            vec![Self::new(cfg, id)]
        }
    }

    fn make(mut cfg: PmProcessConfig, id: u64, instance: Option<u32>) -> Self {
        cfg.id = Some(id);
        cfg.instance = instance;
        let starting_status = match (cfg.active, cfg.kind) {
            (false, _) => PmProcessStatus::Disabled,
            // A job waits for its schedule; nothing to start.
            (true, pm3_common::config::Kind::Job) => PmProcessStatus::Stopped,
            (true, _) => PmProcessStatus::NotStarted,
        };

        let proc_name: Arc<str> = cfg.proc_name.clone().into();

        PmProcess {
            idx: super::instance_key(id, instance.unwrap_or(0)),
            id,
            instance,
            proc_name,
            cycling: Mutex::new(()),
            inner: Mutex::new(PmProcessInner::new(
                cfg,
                starting_status,
                super::instance_key(id, instance.unwrap_or(0)),
            )),
        }
    }

    /// `web` or `web:2`.
    pub fn display_name(&self) -> String {
        match self.instance {
            Some(k) => format!("{}:{k}", self.proc_name),
            None => self.proc_name.to_string(),
        }
    }

    /// The name of its files under `~/.pm3/processes` (see
    /// [`PmProcessConfig::state_name`]), for the metrics store.
    /// What the metrics store keeps of this copy: its file and tiers.
    pub async fn metrics_entry(&self) -> crate::metrics::metrics_service::Tracked {
        let own = self.inner.lock().await.config.metrics.clone();
        crate::metrics::metrics_service::Tracked {
            id: self.idx,
            name: self.state_name(),
            tiers: crate::metrics::metrics_service::ring_tiers(own.as_deref()),
        }
    }

    pub fn state_name(&self) -> String {
        match self.instance {
            Some(k) if k > 0 => format!("{}/instances/{k}", self.proc_name),
            _ => self.proc_name.to_string(),
        }
    }

    pub async fn awake(&self) -> anyhow::Result<()> {
        let cfg = {
            let mut guard = self.inner.lock().await;
            // Starting a job turns its schedule on; runs start on time.
            if guard.job.is_some() {
                if guard.handle.is_none() {
                    guard.process_status = PmProcessStatus::Stopped;
                }
                guard.arm_job();
                return Ok(());
            }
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
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut extra = Vec::new();
        #[cfg(target_os = "linux")]
        let mut notify = None;
        if cfg
            .health
            .as_ref()
            .is_some_and(|h| h.check == pm3_common::config::HealthCheck::Notify)
        {
            #[cfg(target_os = "linux")]
            {
                let run = self.inner.lock().await.health_run + 1;
                let (name, socket) = super::health::notify_socket(self.idx, run)
                    .map_err(|e| anyhow::anyhow!("cannot open the sd_notify socket: {e}"))?;
                extra.push(("NOTIFY_SOCKET", name));
                notify = Some(socket);
            }
        }
        let db = if cfg.kind == pm3_common::config::Kind::Database {
            LoggingService::note(self.idx, "[pm3] preparing the database").await;
            let rt = crate::databases::prepare(cfg).await.map_err(|e| {
                anyhow::Error::from(
                    ErrorReport::new(format!("{} could not be prepared", cfg.proc_name))
                        .detail("because", format!("{e:#}")),
                )
            })?;
            if rt.exec.is_none() {
                // Nothing runs: the database is its file.
                #[cfg(feature = "backups")]
                crate::databases::backup::schedule(Arc::clone(&rt));
                crate::databases::update::schedule(Arc::clone(&rt));
                let mut guard = self.inner.lock().await;
                guard.db = Some(rt);
                guard.process_status = PmProcessStatus::Ready;
                return Ok(());
            }
            Some(rt)
        } else {
            None
        };
        let child = self.launch(cfg, &extra, db.as_deref())?;
        #[cfg(target_os = "linux")]
        if db.is_some()
            && crate::databases::running_as_root()
            && let Some(pid) = child.id()
        {
            // The kernel kills a database last when memory runs out.
            let _ = std::fs::write(format!("/proc/{pid}/oom_score_adj"), "-500");
        }
        #[cfg(feature = "backups")]
        if let Some(rt) = &db {
            crate::databases::backup::schedule(Arc::clone(rt));
        }
        if let Some(rt) = &db {
            crate::databases::update::schedule(Arc::clone(rt));
        }
        let mut guard = self.inner.lock().await;
        guard.db = db;
        #[cfg(target_os = "linux")]
        {
            guard.notify = notify;
        }
        guard.health_begin();
        #[cfg(unix)]
        {
            guard.process_group = child.id();
        }
        guard.handle = Some(child);
        guard.started_at = Some(Instant::now());
        guard.started_unix = Some(unix_now());
        guard.set_restart_at(None);
        guard.stats = None;
        guard.user = None;
        guard.over_memory = 0;
        guard.process_status = PmProcessStatus::Running;
        Ok(())
    }

    /// Starts the application of `cfg` with its log pipes and `.env`, plus
    /// `extra` variables.
    fn launch(
        &self,
        cfg: &PmProcessConfig,
        extra: &[(&str, String)],
        db: Option<&crate::databases::Runtime>,
    ) -> anyhow::Result<Child> {
        if let Some(rt) = db {
            return self.launch_database(cfg, rt);
        }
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

        let mut env = env;
        for (k, v) in extra {
            env.insert((*k).to_string(), v.clone());
        }
        // The databases it uses; what its env files say comes first.
        if !cfg.uses.is_empty() {
            let vars = crate::databases::uses_env(cfg).map_err(|e| {
                failure(&format_args!("{e:#}"))
                    .hint("the databases it uses start first; see them: pm3 ls")
            })?;
            for (k, v) in vars {
                env.entry(k).or_insert(v);
            }
        }
        let port = match cfg.instance {
            Some(k) => {
                env.insert("PM3_INSTANCE".into(), k.to_string());
                env.insert("PM3_INSTANCES".into(), cfg.instances.to_string());
                let port = cfg.instance_port(k);
                if let Some(port) = port {
                    env.insert("PM3_INSTANCE_PORT".into(), port.to_string());
                    env.insert("PORT".into(), port.to_string());
                }
                port
            }
            None => {
                if let Some(port) = cfg.port {
                    env.entry("PORT".into()).or_insert_with(|| port.to_string());
                }
                cfg.port
            }
        };
        if let Some(port) = port
            && let Err(owner) = super::ports::check_free(port)
        {
            return Err(
                failure(&format_args!("port {port} is already in use{owner}"))
                    .hint(format!(
                        "pm3 gives {} port {port}; stop what listens there, or change `port`",
                        cfg.display_name()
                    ))
                    .into(),
            );
        }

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
        Ok(child)
    }

    /// Starts a database's engine as its own user, with its log pipes.
    fn launch_database(
        &self,
        cfg: &PmProcessConfig,
        rt: &crate::databases::Runtime,
    ) -> anyhow::Result<Child> {
        let exec = rt.exec.clone().unwrap_or_default();
        let env_path = super::env_file::path(&cfg.proc_name);
        let failure = |cause: &dyn std::fmt::Display| spawn_report(cfg, &env_path, cause);
        let (stdout, stderr) = LoggingService::get_logging_pair(self.idx, cfg)
            .map_err(|e| failure(&format_args!("cannot open its log files: {e:#}")))?;
        if let Some(port) = rt.port
            && let Err(owner) = super::ports::check_free(port)
        {
            return Err(
                failure(&format_args!("port {port} is already in use{owner}"))
                    .hint(format!(
                        "stop what listens there, or give {} another port",
                        cfg.proc_name
                    ))
                    .into(),
            );
        }
        let mut command = Command::new(&exec);
        command
            .env_clear()
            .envs(&rt.env)
            .current_dir(&rt.cwd)
            .args(&rt.args)
            .stdout(stdout)
            .stderr(stderr);
        #[cfg(unix)]
        {
            command.process_group(0);
            if rt.owner.switch {
                command.uid(rt.owner.uid).gid(rt.owner.gid);
            }
            // No new privileges, many open files, no core dumps (they hold data).
            unsafe {
                command.pre_exec(|| {
                    #[cfg(target_os = "linux")]
                    libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
                    let files = libc::rlimit {
                        rlim_cur: 65536,
                        rlim_max: 65536,
                    };
                    let mut cur = libc::rlimit {
                        rlim_cur: 0,
                        rlim_max: 0,
                    };
                    if libc::getrlimit(libc::RLIMIT_NOFILE, &mut cur) == 0
                        && cur.rlim_max >= files.rlim_max
                    {
                        libc::setrlimit(libc::RLIMIT_NOFILE, &files);
                    }
                    let core = libc::rlimit {
                        rlim_cur: 0,
                        rlim_max: 0,
                    };
                    libc::setrlimit(libc::RLIMIT_CORE, &core);
                    Ok(())
                });
            }
        }
        let child = command
            .spawn()
            .map_err(|e| explain_spawn_error(failure(&e), &e, &exec, &cfg.proc_name))?;
        drop(command);
        Ok(child)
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
            guard.set_restart_at(None);
        }
        if guard.job.is_some() {
            guard.arm_job();
        }
    }

    /// Stops the application: SIGTERM to its process group, up to
    /// `kill_timeout_ms` for it to exit, then SIGKILL for whatever remains.
    /// The process lock is not held while waiting. Returns whether anything was running.
    pub async fn terminate(&self, grace: Option<Duration>) -> anyhow::Result<bool> {
        let (child, group, grace, stop) = {
            let mut guard = self.inner.lock().await;
            let stop = guard.db.as_ref().map(|d| d.stop_signal);
            if let Some(db) = &guard.db {
                db.alive.store(false, std::sync::atomic::Ordering::Relaxed);
            }
            if guard.process_status == PmProcessStatus::Ready {
                guard.process_status = PmProcessStatus::Stopped;
                return Ok(true);
            }
            guard.set_restart_at(None);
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
            (child, group, grace, stop)
        };
        let Some(mut child) = child else {
            return Ok(false);
        };

        let result = terminate_child(&mut child, group, grace, &self.proc_name, stop).await;
        let mut guard = self.inner.lock().await;
        match result {
            Ok(()) => {
                guard.started_at = None;
                guard.started_unix = None;
                guard.stats = None;
                guard.process_status = PmProcessStatus::Stopped;
                guard.health_end();
                if let Some(run) = guard.job.as_mut().and_then(|j| j.current.as_mut()) {
                    run.ended_by.get_or_insert(Outcome::Cancelled);
                }
                let footer = guard.end_job_run(None, None);
                drop(guard);
                if let Some(footer) = footer {
                    LoggingService::note(self.idx, &footer).await;
                }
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
        let cfg = &guard.config;
        let mut extra = vec![("kind", cfg.kind.as_str().to_string())];
        if let Some(project) = &cfg.project {
            extra.push(("project", project.clone()));
        }
        if let Some(file) = &cfg.infra_file {
            extra.push(("file", file.to_string_lossy().into_owned()));
        }
        if let Some(k) = self.instance {
            extra.push(("inst", k.to_string()));
        }
        if cfg.kind == pm3_common::config::Kind::Cluster {
            extra.push(("insts", cfg.instances.to_string()));
        }
        if cfg.kind == pm3_common::config::Kind::Cluster
            && let Some(port) = cfg.port
        {
            extra.push(("base_port", port.to_string()));
        }
        if let Some(port) = cfg.instance_port(self.instance.unwrap_or(0)) {
            extra.push(("port", port.to_string()));
        } else if let Some(port) = guard.db.as_ref().and_then(|d| d.port) {
            extra.push(("port", port.to_string()));
        }
        if let Some(db) = &guard.db
            && let Some(b) = &db.build
        {
            extra.push(("engine", format!("{} {}", b.engine, b.version)));
        }
        #[cfg(feature = "backups")]
        if let Some(db) = &guard.db {
            for bk in crate::databases::backup::summary(db) {
                extra.push(("bk", bk));
            }
        }
        if !cfg.active {
            extra.push(("active", "0".into()));
        }
        if guard.health_state != HealthState::None {
            extra.push(("health", guard.health_state.as_str().into()));
        }
        if let Some(job) = &guard.job {
            let going = job.current.as_ref().or(None).map(|c| &c.record);
            match going.or(job.others.first().map(|o| &o.record)) {
                Some(run) => {
                    extra.push(("job_last", "running".into()));
                    extra.push(("job_at", (run.start_ms / 1000).to_string()));
                }
                None => {
                    if let Some(last) = job.history.last() {
                        extra.push(("job_last", last.outcome.short().into()));
                        extra.push(("job_at", (last.start_ms / 1000).to_string()));
                    }
                }
            }
            if let Some(next) = job.next_ms {
                extra.push(("job_next", (next / 1000).to_string()));
            }
        }
        let base = PmProcessStatusInfo {
            extra,
            id: self.id,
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
        config.id = Some(self.id);
        config.instance = self.instance;
        let mut guard = self.inner.lock().await;
        guard.config = config;
        guard.fast_exits = 0;
        guard.restarts = 0;
        guard.over_memory = 0;
        guard.rebuild_job();
        guard.schedule();
        if !guard.config.active {
            guard.set_restart_at(None);
        }
    }

    /// Notes how many instances its cluster has now (`pm3 scale`).
    pub async fn set_instances(&self, n: u32) {
        self.inner.lock().await.config.instances = n;
    }

    /// Waits until the application is ready: healthy when it has a health
    /// check, otherwise up for `min-uptime`. An error says why not.
    pub async fn wait_ready(&self) -> anyhow::Result<()> {
        let (started, min_uptime, health) = {
            let g = self.inner.lock().await;
            (
                g.started_unix,
                g.config.restart.min_uptime_ms,
                health_of(&g.config),
            )
        };
        if started.is_none() {
            return Ok(());
        }
        let limit = match &health {
            Some(h) => Duration::from_millis(
                h.start_period_ms
                    + u64::from(h.retries + h.passes) * h.interval_ms.max(h.start_interval_ms)
                    + h.timeout_ms,
            )
            .max(Duration::from_secs(5)),
            None => Duration::from_millis(min_uptime),
        };
        let deadline = Instant::now() + limit;
        loop {
            {
                let g = self.inner.lock().await;
                if g.started_unix != started || g.handle.is_none() {
                    let code = g.last_exit.map_or("?".into(), |c| c.to_string());
                    anyhow::bail!(
                        "{} exited (code {code}) before it was ready",
                        self.display_name()
                    );
                }
                match g.health_state {
                    HealthState::Healthy => return Ok(()),
                    HealthState::Unhealthy if health.is_some() => {
                        anyhow::bail!(
                            "{} is unhealthy: {}",
                            self.display_name(),
                            g.health_note.clone().unwrap_or_default()
                        )
                    }
                    _ => {}
                }
            }
            if Instant::now() >= deadline {
                if health.is_some() {
                    anyhow::bail!(
                        "{} did not become healthy within {}",
                        self.display_name(),
                        pm3_common::config::format_duration_ms(limit.as_millis() as u64)
                    );
                }
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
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
            // NotStarted: an earlier `up` left it out, because something it
            // depends on failed.
            PmProcessStatus::NotStarted
            | PmProcessStatus::InitializingFailed
            | PmProcessStatus::Stopped
            | PmProcessStatus::Disabled => Some("not running"),
            _ => None,
        }
    }

    /// One runner tick: performs a due automatic restart, or checks whether the
    /// application has exited, reports its metrics and applies its memory
    /// limit and schedule.
    pub async fn tick(self: &Arc<Self>, sampler: &mut Sampler) {
        // The timer does this on time; this only catches one that was lost.
        if self.restart_due().await {
            return;
        }
        self.monitor(sampler).await;
    }

    /// A timer of this copy went off.
    pub async fn on_timer(self: &Arc<Self>, fired: Fired) {
        match fired.key.purpose {
            Purpose::Restart => {
                self.restart_due().await;
            }
            Purpose::Cron if self.inner.lock().await.job.is_some() => {
                let due = {
                    let mut guard = self.inner.lock().await;
                    let active = guard.config.active;
                    let key = Key::new(self.idx, Purpose::Cron);
                    let Some(job) = guard.job.as_mut() else {
                        return;
                    };
                    let Some(at) = job.next_ms else {
                        return;
                    };
                    if fired.wall_ms != Some(at) {
                        return;
                    }
                    job.last_civil = Some(job.zone.civil(at.div_euclid(1000)));
                    job.next_ms = job.next_after(scheduler::wall_now_ms().max(at));
                    if let Some(next) = job.next_ms {
                        scheduler::at_wall(key, next);
                    }
                    if fired.late_ms > 1000 {
                        eprintln!(
                            "[pm3] {} runs {} ms late (the daemon or the machine was busy or asleep)",
                            self.proc_name, fired.late_ms
                        );
                    }
                    active.then_some(at)
                };
                if let Some(at) = due {
                    let p = Arc::clone(self);
                    tokio::spawn(async move {
                        if let Err(e) = p.run_job(Trigger::Schedule, Some(at)).await {
                            eprintln!("[pm3] {}: {e:#}", p.proc_name);
                        }
                    });
                }
            }
            Purpose::Retry => {
                let trigger = {
                    let guard = self.inner.lock().await;
                    // Left in place until run_job takes it under `cycling`:
                    // run_for_dependents must not see a gap with neither a
                    // run going on nor one queued.
                    guard.job.as_ref().and_then(|j| j.retry.clone())
                };
                if let Some(trigger) = trigger {
                    let p = Arc::clone(self);
                    tokio::spawn(async move {
                        if let Err(e) = p.run_job(trigger, None).await {
                            eprintln!("[pm3] {}: {e:#}", p.proc_name);
                        }
                    });
                }
            }
            Purpose::Timeout => {
                let over = {
                    let mut guard = self.inner.lock().await;
                    let now = Instant::now();
                    match guard.job.as_mut().and_then(|j| j.current.as_mut()) {
                        Some(run) if run.deadline.is_some_and(|d| d <= now) => {
                            run.ended_by = Some(Outcome::Timeout);
                            true
                        }
                        _ => false,
                    }
                };
                if over {
                    let p = Arc::clone(self);
                    tokio::spawn(async move {
                        let _cycling = p.cycling.lock().await;
                        if let Err(e) = p.terminate(None).await {
                            eprintln!(
                                "[pm3] {}: cannot stop a run past its timeout: {e:#}",
                                p.proc_name
                            );
                        }
                    });
                }
            }
            Purpose::Cron => {
                let restart = {
                    let mut guard = self.inner.lock().await;
                    let Some(at) = guard.next_cron else {
                        return;
                    };
                    // A timer for a time that has been moved since.
                    if fired.wall_ms != Some(at.saturating_mul(1000)) {
                        return;
                    }
                    guard
                        .cron_due(at)
                        .then(|| guard.config.cron.clone())
                        .flatten()
                };
                if let Some(expr) = restart {
                    self.restart_in_background(RestartReason::Cron(expr));
                }
            }
            Purpose::Health => self.health_due().await,
        }
    }

    /// Why the last health check failed, or how it became unhealthy.
    pub async fn health_note(&self) -> Option<String> {
        self.inner.lock().await.health_note.clone()
    }

    /// The health check is due: run it apart from the runner, then count
    /// the result.
    async fn health_due(self: &Arc<Self>) {
        let mut guard = self.inner.lock().await;
        let Some(h) = health_of(&guard.config) else {
            return;
        };
        if guard.handle.is_none() {
            return;
        }
        let run = guard.health_run;
        if h.check == pm3_common::config::HealthCheck::Notify {
            let ready = take_ready(&mut guard);
            drop(guard);
            let result = match ready {
                Some(true) => Ok(()),
                Some(false) => Err("no READY=1 yet".to_string()),
                None => Err("notify needs Linux".to_string()),
            };
            self.health_result(run, result).await;
            return;
        }
        let port = guard.config.instance_port(self.instance.unwrap_or(0));
        let cwd = guard.config.exec_dir.clone();
        let name = guard.config.proc_name.clone();
        let is_db = guard.config.kind == pm3_common::config::Kind::Database;
        drop(guard);
        if is_db {
            let p = Arc::clone(self);
            tokio::spawn(async move {
                let result = crate::databases::ready(&name).await;
                p.health_result(run, result).await;
            });
            return;
        }
        let p = Arc::clone(self);
        tokio::spawn(async move {
            let env = super::env_file::load(&name).unwrap_or_default();
            let result = super::health::check(&h, port, &cwd, &env).await;
            p.health_result(run, result).await;
        });
    }

    /// Counts a check's result for run `run`; restarts an application that
    /// became unhealthy when `on-unhealthy "restart"`.
    async fn health_result(self: &Arc<Self>, run: u64, result: Result<(), String>) {
        let restart = {
            let mut g = self.inner.lock().await;
            if g.health_run != run || g.handle.is_none() {
                return;
            }
            let Some(h) = health_of(&g.config) else {
                return;
            };
            let in_start = g
                .health_started
                .is_some_and(|t| t.elapsed() < Duration::from_millis(h.start_period_ms));
            let now = match g.health_state {
                HealthState::Healthy => Some(true),
                HealthState::Unhealthy => Some(false),
                _ => None,
            };
            let change = g.health_tally.add(&h, result.is_ok(), in_start, now);
            if let Err(e) = &result {
                g.health_note = Some(e.clone());
            }
            let mut restart = None;
            match change {
                super::health::Change::Healthy => {
                    g.health_state = HealthState::Healthy;
                    g.health_note = None;
                    println!("[pm3] {} is healthy", self.display_name());
                }
                super::health::Change::Unhealthy => {
                    g.health_state = HealthState::Unhealthy;
                    let why = format!(
                        "{} ×{}",
                        result.as_ref().err().cloned().unwrap_or_default(),
                        g.health_tally.fails
                    );
                    g.health_note = Some(why.clone());
                    eprintln!("[pm3] {} is unhealthy: {why}", self.display_name());
                    if h.restart_unhealthy {
                        restart = Some(why);
                    }
                }
                super::health::Change::None => {}
            }
            // A notify check has nothing more to ask once ready.
            let done = h.check == pm3_common::config::HealthCheck::Notify
                && g.health_state == HealthState::Healthy;
            if !done {
                let every = if g.health_state == HealthState::Starting {
                    h.start_interval_ms
                } else {
                    h.interval_ms
                };
                scheduler::after(
                    Key::new(self.idx, Purpose::Health),
                    Duration::from_millis(every.max(1)),
                );
            }
            restart
        };
        if let Some(why) = restart {
            self.restart_in_background(RestartReason::Unhealthy(why));
        }
    }

    /// Starts a run of this job. With a run going on, `concurrency` decides:
    /// `forbid` skips this one (an error for `pm3 job run`), `replace` stops
    /// the old one first, `allow` runs both. Returns the run's number.
    pub async fn run_job(
        self: &Arc<Self>,
        trigger: Trigger,
        due_ms: Option<i64>,
    ) -> anyhow::Result<u64> {
        let _cycling = self.cycling.lock().await;
        let (settings, busy) = {
            let mut guard = self.inner.lock().await;
            let Some(job) = guard.job.as_mut() else {
                anyhow::bail!("{} is not a job", self.proc_name);
            };
            if matches!(trigger, Trigger::Retry(_)) {
                // This is the queued try; a failure queues the next one.
                job.retry = None;
            }
            let busy = job.current.as_ref().map(|c| c.record.number);
            let settings = guard.config.job.clone().expect("a job has job settings");
            (settings, busy)
        };
        let mut beside = false;
        if let Some(going) = busy {
            match settings.concurrency {
                pm3_common::config::Concurrency::Forbid => {
                    let number = {
                        let mut guard = self.inner.lock().await;
                        let name = guard.config.proc_name.clone();
                        let job = guard.job.as_mut().expect("checked above");
                        let now = scheduler::wall_now_ms();
                        let number = job.next_number();
                        job.record(
                            &name,
                            RunRecord {
                                number,
                                trigger: trigger.clone(),
                                due_ms,
                                start_ms: now,
                                end_ms: Some(now),
                                outcome: Outcome::Skipped,
                                code: None,
                                signal: None,
                                peak_mem: 0,
                            },
                            settings.keep_runs,
                        );
                        number
                    };
                    LoggingService::note(
                        self.idx,
                        &format!("[pm3] ── run #{number} skipped: run #{going} is still going ──"),
                    )
                    .await;
                    if trigger == Trigger::Manual {
                        return Err(ErrorReport::new(format!(
                            "{}: run #{going} is still going; concurrency forbid skips this one",
                            self.proc_name
                        ))
                        .hint(format!("stop it first: pm3 job cancel {}", self.proc_name))
                        .into());
                    }
                    return Ok(number);
                }
                pm3_common::config::Concurrency::Replace => {
                    if let Some(run) = self
                        .inner
                        .lock()
                        .await
                        .job
                        .as_mut()
                        .and_then(|j| j.current.as_mut())
                    {
                        run.ended_by = Some(Outcome::Cancelled);
                    }
                    self.terminate(None).await?;
                }
                pm3_common::config::Concurrency::Allow => beside = true,
            }
        }

        let (cfg, record, header) = {
            let mut guard = self.inner.lock().await;
            let cfg = guard.config.clone();
            let job = guard.job.as_mut().expect("checked above");
            let record = RunRecord {
                number: job.next_number(),
                trigger: trigger.clone(),
                due_ms,
                start_ms: scheduler::wall_now_ms(),
                end_ms: None,
                outcome: Outcome::Running,
                code: None,
                signal: None,
                peak_mem: 0,
            };
            let header = job.header(&record);
            (cfg, record, header)
        };
        let number = record.number;
        let env = [
            ("PM3_JOB_RUN", number.to_string()),
            ("PM3_JOB_TRIGGER", trigger.to_string()),
        ];
        let child = match self.launch(&cfg, &env, None) {
            Ok(child) => child,
            Err(e) => {
                let footer = {
                    let mut guard = self.inner.lock().await;
                    let job = guard.job.as_mut().expect("checked above");
                    let mut failed = record;
                    failed.end_ms = Some(scheduler::wall_now_ms());
                    failed.outcome = Outcome::Failed;
                    let footer = jobs::footer(&failed);
                    let attempt = failed.trigger.attempt();
                    job.record(&cfg.proc_name, failed, settings.keep_runs);
                    if attempt < settings.retries {
                        job.retry = Some(Trigger::Retry(attempt + 1));
                        scheduler::after(
                            Key::new(self.idx, Purpose::Retry),
                            Duration::from_millis(settings.retry_delay_ms),
                        );
                    }
                    footer
                };
                LoggingService::note(self.idx, &format!("{}{header}", jobs::SEPARATOR)).await;
                LoggingService::note(self.idx, &format!("[pm3] cannot start: {e:#}")).await;
                LoggingService::note(self.idx, &footer).await;
                return Err(e);
            }
        };
        // The header goes in before the run's first line can.
        LoggingService::note(self.idx, &format!("{}{header}", jobs::SEPARATOR)).await;
        let deadline = settings
            .timeout_ms
            .map(|ms| Instant::now() + Duration::from_millis(ms));
        let mut guard = self.inner.lock().await;
        let pid = child.id().unwrap_or(0);
        if beside {
            guard
                .job
                .as_mut()
                .expect("checked above")
                .others
                .push(OtherRun {
                    record,
                    pid,
                    ended_by: None,
                });
            drop(guard);
            let p = Arc::clone(self);
            tokio::spawn(async move { p.wait_other_run(number, child, deadline).await });
            return Ok(number);
        }
        #[cfg(unix)]
        {
            guard.process_group = child.id();
        }
        guard.handle = Some(child);
        guard.started_at = Some(Instant::now());
        guard.started_unix = Some(unix_now());
        guard.stats = None;
        guard.user = None;
        guard.process_status = PmProcessStatus::Running;
        guard.job.as_mut().expect("checked above").current = Some(CurrentRun {
            record,
            deadline,
            ended_by: None,
        });
        if let Some(at) = deadline {
            scheduler::at(Key::new(self.idx, Purpose::Timeout), at);
        }
        drop(guard);
        let p = Arc::clone(self);
        tokio::spawn(async move { p.watch_job_exit(number).await });
        Ok(number)
    }

    /// Notices the end of run `number` soon after it exits, not at the next
    /// one-second tick, so its duration in the history is right: looks
    /// after 5 ms, then twice as long each time, up to every 250 ms.
    async fn watch_job_exit(self: Arc<Self>, number: u64) {
        let mut every = Duration::from_millis(5);
        loop {
            tokio::time::sleep(every).await;
            every = (every * 2).min(Duration::from_millis(250));
            let mut guard = self.inner.lock().await;
            let current = guard
                .job
                .as_ref()
                .and_then(|j| j.current.as_ref())
                .map(|r| r.record.number);
            if current != Some(number) {
                return;
            }
            let Some(child) = guard.handle.as_mut() else {
                return;
            };
            match child.try_wait() {
                Ok(Some(status)) => {
                    let (code, signal) = reap(&mut guard, status);
                    let footer = guard.end_job_run(Some(code), signal);
                    drop(guard);
                    if let Some(footer) = footer {
                        LoggingService::note(self.idx, &footer).await;
                    }
                    return;
                }
                Ok(None) => {}
                Err(_) => return,
            }
        }
    }

    /// Waits for a run beside the current one, stopping it at its timeout.
    async fn wait_other_run(
        self: Arc<Self>,
        number: u64,
        mut child: Child,
        deadline: Option<Instant>,
    ) {
        let grace = Duration::from_millis(self.inner.lock().await.config.kill_timeout_ms);
        let timed_out = match deadline {
            Some(at) => tokio::time::timeout_at(at, child.wait()).await.is_err(),
            None => false,
        };
        let status = if timed_out {
            let group = child.id();
            #[cfg(not(unix))]
            let group: Option<u32> = {
                let _ = group;
                None
            };
            let _ = terminate_child(&mut child, group, grace, &self.proc_name, None).await;
            None
        } else {
            child.wait().await.ok()
        };
        let code = status.and_then(|s| s.code());
        #[cfg(unix)]
        let signal = status.and_then(|s| std::os::unix::process::ExitStatusExt::signal(&s));
        #[cfg(not(unix))]
        let signal = None;
        let footer = {
            let mut guard = self.inner.lock().await;
            let settings = guard.config.job.clone();
            let name = guard.config.proc_name.clone();
            let Some(job) = guard.job.as_mut() else {
                return;
            };
            let Some(at) = job.others.iter().position(|o| o.record.number == number) else {
                return;
            };
            let other = job.others.remove(at);
            let mut rec = other.record;
            rec.end_ms = Some(scheduler::wall_now_ms());
            rec.code = code;
            rec.signal = signal;
            rec.outcome = if timed_out {
                Outcome::Timeout
            } else {
                other.ended_by.unwrap_or(if code == Some(0) {
                    Outcome::Succeeded
                } else {
                    Outcome::Failed
                })
            };
            let footer = jobs::footer(&rec);
            job.record(&name, rec, settings.map_or(1, |s| s.keep_runs));
            footer
        };
        LoggingService::note(self.idx, &footer).await;
    }

    /// Stops every run of this job that is going on; returns how many.
    pub async fn cancel_job_runs(self: &Arc<Self>) -> usize {
        let _cycling = self.cycling.lock().await;
        let (main, others) = {
            let mut guard = self.inner.lock().await;
            let Some(job) = guard.job.as_mut() else {
                return 0;
            };
            job.retry = None;
            scheduler::cancel(Key::new(self.idx, Purpose::Retry));
            let main = match job.current.as_mut() {
                Some(run) => {
                    run.ended_by = Some(Outcome::Cancelled);
                    1
                }
                None => 0,
            };
            let mut pids = Vec::new();
            for o in &mut job.others {
                o.ended_by = Some(Outcome::Cancelled);
                pids.push(o.pid);
            }
            (main, pids)
        };
        for pid in &others {
            #[cfg(unix)]
            if let Err(e) = signal_group(*pid, libc::SIGTERM) {
                eprintln!("[pm3] {}: cannot stop run (pid {pid}): {e}", self.proc_name);
            }
            #[cfg(not(unix))]
            let _ = pid;
        }
        if main > 0
            && let Err(e) = self.terminate(None).await
        {
            eprintln!("[pm3] {}: cannot stop its run: {e:#}", self.proc_name);
        }
        main + others.len()
    }

    /// For an entity that depends on this job and is about to start: runs
    /// the job once and waits for the end, retries included. A run already
    /// going on is the one waited for. `Ok` with a note when the last try
    /// succeeded; a job with `active #false` does not run and does not hold
    /// anything back.
    pub async fn run_for_dependents(self: &Arc<Self>) -> anyhow::Result<String> {
        let (active, going, next) = {
            let guard = self.inner.lock().await;
            let Some(job) = &guard.job else {
                anyhow::bail!("{} is not a job", self.proc_name);
            };
            (
                guard.config.active,
                job.current.as_ref().map(|c| c.record.number),
                job.next_number(),
            )
        };
        if !active {
            return Ok("not run (active #false)".into());
        }
        let from = match going {
            Some(n) => n,
            None => {
                // A failure to start is in the history like any failed run.
                let _ = self.run_job(Trigger::DependsOn, None).await;
                next
            }
        };
        loop {
            {
                let _cycling = self.cycling.lock().await;
                let guard = self.inner.lock().await;
                let job = guard.job.as_ref().expect("checked above");
                if job.current.is_none() && job.retry.is_none() {
                    let last = job
                        .history
                        .iter()
                        .rev()
                        .find(|r| r.number >= from && r.outcome != Outcome::Skipped);
                    return match last {
                        Some(r) if r.outcome == Outcome::Succeeded => {
                            Ok(format!("run #{} succeeded", r.number))
                        }
                        Some(r) => Err(anyhow::anyhow!(
                            "run #{} {}{}",
                            r.number,
                            r.outcome.as_str(),
                            r.code.map(|c| format!(" (exit {c})")).unwrap_or_default()
                        )),
                        None => Err(anyhow::anyhow!("it did not run")),
                    };
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// `pm3 job history`: every run kept, the ones going on included.
    pub async fn job_history_json(&self) -> serde_json::Value {
        let guard = self.inner.lock().await;
        let Some(job) = &guard.job else {
            return serde_json::json!({ "job": self.proc_name.to_string(), "runs": [] });
        };
        serde_json::json!({
            "job": self.proc_name.to_string(),
            "schedule": guard.config.job.as_ref().map(|s| s.schedule.clone()),
            "timezone": job.zone.name(),
            "next": job.next_ms,
            "runs": job.runs().iter().map(|r| r.to_json()).collect::<Vec<_>>(),
        })
    }

    /// At daemon start: a job with `catch-up` whose schedule passed a time
    /// while the daemon was down runs once now.
    pub async fn catch_up(self: &Arc<Self>) {
        let due = {
            let guard = self.inner.lock().await;
            let wanted =
                guard.config.active && guard.config.job.as_ref().is_some_and(|s| s.catch_up);
            wanted
                && guard
                    .job
                    .as_ref()
                    .is_some_and(|j| j.missed(scheduler::wall_now_ms()))
        };
        if due {
            let p = Arc::clone(self);
            tokio::spawn(async move {
                if let Err(e) = p.run_job(Trigger::CatchUp, None).await {
                    eprintln!("[pm3] {}: {e:#}", p.proc_name);
                }
            });
        }
    }

    /// Performs the automatic restart when its delay is over. Returns
    /// whether it was due.
    async fn restart_due(self: &Arc<Self>) -> bool {
        let due = {
            let guard = self.inner.lock().await;
            guard.process_status == PmProcessStatus::Restarting
                && guard.restart_at.is_some_and(|at| at <= Instant::now())
        };
        if due {
            // Never while a restart by hand is under way; nor wait for it here.
            let Ok(_cycling) = self.cycling.try_lock() else {
                return true;
            };
            let reason = {
                let mut guard = self.inner.lock().await;
                if guard.process_status != PmProcessStatus::Restarting {
                    return true;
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
        }
        due
    }

    async fn monitor(self: &Arc<Self>, sampler: &mut Sampler) {
        let name = self.proc_name.clone();

        let mut guard = self.inner.lock().await;

        // The schedule has its own timer; without the timer task (tests)
        // the tick looks at it.
        let mut cron_due = None;
        if !scheduler::running()
            && let Some(at) = guard.next_cron
            && at <= unix_now() as i64
            && guard.cron_due(at)
        {
            cron_due = guard.config.cron.clone();
        }

        let Some(child) = guard.handle.as_mut() else {
            return;
        };

        let pid_u32 = child.id().unwrap_or(0);

        match child.try_wait() {
            Ok(Some(status)) => {
                let (code, signal) = reap(&mut guard, status);
                if guard.job.is_some() {
                    let footer = guard.end_job_run(Some(code), signal);
                    drop(guard);
                    if let Some(footer) = footer {
                        LoggingService::note(self.idx, &footer).await;
                    }
                    return;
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
        if let Some(run) = guard.job.as_mut().and_then(|j| j.current.as_mut()) {
            run.record.peak_mem = run.record.peak_mem.max(stats.mem);
        }
        let rules = crate::rules::effective(guard.config.alerts.as_ref());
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
        crate::rules::observe(&name, &rules, stats.cpu, stats.mem);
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
        // A job held back does not run on its schedule either.
        let mut guard = self.inner.lock().await;
        if let Some(job) = guard.job.as_mut() {
            job.next_ms = None;
            scheduler::cancel(Key::new(self.idx, Purpose::Cron));
        }
    }

    /// The time zone problem of a job's schedule, or of the server's zone.
    pub async fn zone_warning(&self) -> Option<String> {
        let guard = self.inner.lock().await;
        match &guard.job {
            Some(job) => job.zone_warning.clone(),
            None => pm3_common::time::local_zone_warning().map(str::to_string),
        }
    }

    pub async fn is_job(&self) -> bool {
        self.inner.lock().await.job.is_some()
    }
}

/// An exited child's code and signal; its process group is killed, so
/// nothing it started stays behind.
fn reap(g: &mut PmProcessInner, status: std::process::ExitStatus) -> (i32, Option<i32>) {
    let code = status.code().unwrap_or(-1);
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&status);
    #[cfg(not(unix))]
    let signal = None;
    #[cfg(unix)]
    if let Some(group) = g.process_group.take()
        && let Err(error) = signal_group(group, libc::SIGKILL)
    {
        eprintln!("[pm3] descendant cleanup failed: {error}");
    }
    #[cfg(not(unix))]
    let _ = g;
    (code, signal)
}

/// Whether the application said `READY=1` on its sd_notify socket (None:
/// no socket here).
fn take_ready(g: &mut PmProcessInner) -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        let socket = g.notify.as_ref()?;
        let mut buf = [0u8; 4096];
        let mut ready = false;
        while let Ok(n) = socket.try_recv(&mut buf) {
            ready |= super::health::says_ready(&buf[..n]);
        }
        Some(ready || g.health_state == HealthState::Healthy)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = g;
        None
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
    stop: Option<i32>,
) -> std::io::Result<()> {
    #[cfg(unix)]
    if let Some(group) = group {
        match (stop, child.id()) {
            // A database: its own way to stop, to the main process only
            // (postgres SIGINT is a fast shutdown; its backends get it from there).
            (Some(sig), Some(pid)) => {
                if unsafe { libc::kill(pid as libc::pid_t, sig) } != 0 {
                    let e = std::io::Error::last_os_error();
                    if e.raw_os_error() != Some(libc::ESRCH) {
                        return Err(e);
                    }
                }
            }
            _ => signal_group(group, libc::SIGTERM)?,
        }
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
    let _ = (group, grace, name, stop);
    child.kill().await
}

fn infra_hint(setting: &str, infra_file: &Path) -> String {
    format!(
        "restore it, or change `{setting}` in {} and run pm3 up there",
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
        PmProcessInner::new(config, PmProcessStatus::Running, 1)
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
