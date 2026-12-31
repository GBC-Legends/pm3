//! The definition of one entity (a process, a job or a cluster), shared by
//! the CLI and the daemon. Saved as KDL in `~/.pm3/configs/NAME.kdl`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const DEFAULT_KILL_TIMEOUT_MS: u64 = 5_000;
pub const DEFAULT_MAX_RESTARTS: u32 = 15;
pub const DEFAULT_MIN_UPTIME_MS: u64 = 1_000;
pub const MAX_PROC_NAME_LEN: usize = 128;
/// Log files rotate at this size unless `max_log_size` says otherwise.
pub const DEFAULT_MAX_LOG_SIZE_MB: u64 = 10;
/// Compressed archives kept per log file (`stdout.1.log.gz` ... `stdout.5.log.gz`).
/// Largest log rotation size accepted, MiB.
pub const MAX_LOG_SIZE_MB: u64 = 65_535;
/// Longest stop grace period accepted.
pub const MAX_KILL_TIMEOUT_MS: u64 = 3_600_000;
/// Largest `max-restarts` accepted.
pub const MAX_RESTARTS_LIMIT: u32 = 10_000;
/// Longest `min-uptime-ms` accepted.
pub const MAX_MIN_UPTIME_MS: u64 = 86_400_000;
pub const LOG_ARCHIVES: u32 = 5;
/// Longest `delay-ms` before a restart.
pub const MAX_RESTART_DELAY_MS: u64 = 3_600_000;
/// Smallest and largest `max-memory`.
pub const MIN_MAX_MEMORY: u64 = 1024 * 1024;
pub const MAX_MAX_MEMORY: u64 = 1 << 50;
/// Most `stop-exit-codes`.
pub const MAX_STOP_EXIT_CODES: usize = 32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessConfig {
    /// Id assigned by the daemon and kept across `save`/`revive` and daemon
    /// restarts. Ignored in `start` requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    pub proc_name: String,
    /// Working directory the application is started in.
    pub exec_dir: PathBuf,
    /// Absolute path of the executable (or interpreter).
    pub exec_name: PathBuf,
    /// Arguments, passed verbatim: spaces and empty strings are preserved.
    #[serde(default)]
    pub exec_args: Vec<String>,
    /// Variables for the process's `.env` file (`pm3 start --env`). The
    /// daemon moves them into that file; they are not part of the saved
    /// definition.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Desired state. Only `start`/`stop` change it; a crash does not.
    #[serde(default = "default_true")]
    pub active: bool,
    /// Rotate each log file at this many MiB (at least 1).
    /// `None`: [`DEFAULT_MAX_LOG_SIZE_MB`].
    #[serde(default)]
    pub max_log_size: Option<u64>,
    #[serde(default)]
    pub restart: RestartPolicy,
    /// Grace period between SIGTERM and SIGKILL on stop/restart.
    #[serde(default = "default_kill_timeout")]
    pub kill_timeout_ms: u64,
    /// The project's env file `pm3 up` took the variables from. Only says
    /// where they came from: the process reads its own `.env`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_file: Option<PathBuf>,
    /// The `infra.pm3.kdl` (canonical path) this process belongs to.
    /// `None`: started by hand, `pm3 up` leaves it alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub infra_file: Option<PathBuf>,
    /// Exit codes that mean "done": the process is not restarted and shows
    /// as stopped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop_exit_codes: Vec<i32>,
    /// Restart when the memory of the whole process tree stays above this
    /// many bytes for three samples in a row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_memory: Option<u64>,
    /// Restart a running process on this schedule (see [`crate::cron`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    /// Start every line in the log files with the local time (ISO 8601).
    #[serde(default, skip_serializing_if = "is_false")]
    pub log_timestamps: bool,
    /// Directory for `stdout.log`, `stderr.log` and their archives instead
    /// of `~/.pm3/processes/NAME`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_dir: Option<PathBuf>,
    /// What it is: a process, a job run on a schedule, or a cluster of
    /// instances.
    #[serde(default, skip_serializing_if = "Kind::is_process")]
    pub kind: Kind,
    /// The project it belongs to (`pm3 up`); `None`: started by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Instances of a cluster (1 for a process or a job).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub instances: u32,
    /// The port of the application (`PORT`); instance k of a cluster gets
    /// `port + k`. pm3 does not listen on it: the application does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// How the daemon tells that the application works.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<Health>,
    /// Entities of the same project that must be up first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    /// The schedule and run settings of a job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<JobSettings>,
    /// A database: its engine and everything pm3 does for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<crate::database::DbSettings>,
    /// Databases of the project whose connection variables it gets; it
    /// starts after they are healthy.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<crate::database::Uses>,
    /// Alert rules of its own (`alerts { … }`), over the project's and pm3.kdl's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alerts: Option<crate::watch::AlertRules>,
    /// Tiers of its metrics history (`metrics { tier … }`), over pm3.kdl's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Vec<crate::watch::Tier>>,
    /// Which instance of a cluster this copy runs (k = 0..N-1). Set by the
    /// daemon at run time; never saved or sent.
    #[serde(skip)]
    pub instance: Option<u32>,
}

/// The kinds of entities.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    #[default]
    Process,
    Job,
    Cluster,
    Database,
}

impl Kind {
    pub fn is_process(&self) -> bool {
        *self == Kind::Process
    }

    /// The node name in KDL: `process`, `job`, `cluster`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::Process => "process",
            Kind::Job => "job",
            Kind::Cluster => "cluster",
            Kind::Database => "database",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "process" => Kind::Process,
            "job" => Kind::Job,
            "cluster" => Kind::Cluster,
            "database" => Kind::Database,
            _ => return None,
        })
    }
}

impl std::fmt::Display for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a health check does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum HealthCheck {
    /// `http://127.0.0.1:{port}/health`: an answer with an expected status.
    Http { url: String },
    /// `tcp:{port}` or `tcp:HOST:PORT`: a connection is accepted.
    Tcp { target: String },
    /// `cmd: ./check.sh`: the command exits with 0.
    Cmd { argv: Vec<String> },
    /// `notify`: the application sends `READY=1` (sd_notify).
    Notify,
}

/// `health "..." { ... }`: every field has a default (see [`Health::new`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Health {
    pub check: HealthCheck,
    pub interval_ms: u64,
    pub timeout_ms: u64,
    /// Failures in a row that make it unhealthy.
    pub retries: u32,
    /// Successes in a row that make it healthy.
    pub passes: u32,
    /// Failures in this time after a start do not count.
    pub start_period_ms: u64,
    /// Checks are this often during the start period.
    pub start_interval_ms: u64,
    /// HTTP only.
    pub method: String,
    pub expect_status: (u16, u16),
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_regex: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<(String, String)>,
    /// An answer slower than this counts as a failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_response_ms: Option<u64>,
    /// Restart the application when it becomes unhealthy.
    pub restart_unhealthy: bool,
}

pub const DEFAULT_HEALTH_INTERVAL_MS: u64 = 10_000;
pub const DEFAULT_HEALTH_TIMEOUT_MS: u64 = 3_000;
pub const DEFAULT_HEALTH_RETRIES: u32 = 3;
pub const DEFAULT_HEALTH_PASSES: u32 = 1;
pub const DEFAULT_HEALTH_START_PERIOD_MS: u64 = 30_000;
pub const DEFAULT_HEALTH_START_INTERVAL_MS: u64 = 1_000;

impl Health {
    pub fn new(check: HealthCheck) -> Self {
        Self {
            check,
            interval_ms: DEFAULT_HEALTH_INTERVAL_MS,
            timeout_ms: DEFAULT_HEALTH_TIMEOUT_MS,
            retries: DEFAULT_HEALTH_RETRIES,
            passes: DEFAULT_HEALTH_PASSES,
            start_period_ms: DEFAULT_HEALTH_START_PERIOD_MS,
            start_interval_ms: DEFAULT_HEALTH_START_INTERVAL_MS,
            method: "GET".into(),
            expect_status: (200, 299),
            body_regex: None,
            headers: Vec::new(),
            max_response_ms: None,
            restart_unhealthy: true,
        }
    }

    /// The check as written in KDL: `http://...`, `tcp:3000`, `cmd: ...`, `notify`.
    pub fn spec(&self) -> String {
        match &self.check {
            HealthCheck::Http { url } => url.clone(),
            HealthCheck::Tcp { target } => format!("tcp:{target}"),
            HealthCheck::Cmd { argv } => format!("cmd: {}", crate::words::join(argv)),
            HealthCheck::Notify => "notify".into(),
        }
    }

    /// Reads the one-line form.
    pub fn parse_spec(text: &str) -> Result<HealthCheck, String> {
        let t = text.trim();
        if t == "notify" {
            return Ok(HealthCheck::Notify);
        }
        if let Some(rest) = t.strip_prefix("cmd:") {
            let argv = crate::words::split(rest)?;
            if argv.is_empty() {
                return Err("'cmd:' needs a command: health \"cmd: ./check.sh\"".into());
            }
            return Ok(HealthCheck::Cmd { argv });
        }
        if let Some(rest) = t.strip_prefix("tcp:") {
            let rest = rest.trim();
            let port = rest.rsplit(':').next().unwrap_or(rest);
            if port != "{port}" && port.parse::<u16>().map_or(true, |p| p == 0) {
                return Err(format!(
                    "'tcp:{rest}' needs a port: tcp:3000, tcp:127.0.0.1:3000 or tcp:{{port}}"
                ));
            }
            return Ok(HealthCheck::Tcp {
                target: rest.to_string(),
            });
        }
        if t.starts_with("https://") {
            return Err("https health checks are not supported; check the application over http on 127.0.0.1".into());
        }
        if let Some(rest) = t.strip_prefix("http://") {
            if rest.is_empty() || rest.starts_with('/') {
                return Err(format!(
                    "'{t}' has no host: http://127.0.0.1:{{port}}/health"
                ));
            }
            return Ok(HealthCheck::Http { url: t.to_string() });
        }
        Err(format!(
            "unknown health check '{t}'; write one of: \"http://127.0.0.1:{{port}}/health\", \"tcp:{{port}}\", \"cmd: ./check.sh\", \"notify\""
        ))
    }

    /// Whether the check needs a `port` to fill in `{port}`.
    pub fn needs_port(&self) -> bool {
        self.spec().contains("{port}")
    }
}

/// What happens when a job is due while its previous run still goes on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Concurrency {
    /// Skip the new run.
    #[default]
    Forbid,
    /// Stop the running one, start the new one.
    Replace,
    /// Run both.
    Allow,
}

impl Concurrency {
    pub fn as_str(&self) -> &'static str {
        match self {
            Concurrency::Forbid => "forbid",
            Concurrency::Replace => "replace",
            Concurrency::Allow => "allow",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "forbid" => Concurrency::Forbid,
            "replace" => Concurrency::Replace,
            "allow" => Concurrency::Allow,
            _ => return None,
        })
    }
}

pub const DEFAULT_KEEP_RUNS: u32 = 50;
pub const MAX_KEEP_RUNS: u32 = 10_000;
pub const MAX_JOB_RETRIES: u32 = 100;
pub const MAX_INSTANCES: u32 = 1024;

/// `job "NAME" { schedule ... }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobSettings {
    /// Cron (5 or 6 fields), `@daily` and the like, or `@every 15m`.
    pub schedule: String,
    /// IANA zone (`Europe/Moscow`); `None`: the server's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    /// A run longer than this is stopped and counts as failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// Failed runs are tried again this many times.
    #[serde(default)]
    pub retries: u32,
    #[serde(default)]
    pub retry_delay_ms: u64,
    #[serde(default)]
    pub concurrency: Concurrency,
    /// After the daemon was down over a due time, run once when it is back.
    #[serde(default)]
    pub catch_up: bool,
    /// Runs kept in the history.
    pub keep_runs: u32,
    /// `on "up"`: runs at every `pm3 up`/`apply`, once what it uses and
    /// depends on is up. The schedule may then be empty.
    #[serde(default, skip_serializing_if = "is_false")]
    pub on_up: bool,
}

impl JobSettings {
    pub fn new(schedule: String) -> Self {
        Self {
            schedule,
            timezone: None,
            timeout_ms: None,
            retries: 0,
            retry_delay_ms: 0,
            concurrency: Concurrency::Forbid,
            catch_up: false,
            keep_runs: DEFAULT_KEEP_RUNS,
            on_up: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestartPolicy {
    /// Restart the application when it exits on its own.
    #[serde(default = "default_true")]
    pub autorestart: bool,
    /// Give up after this many consecutive exits within `min_uptime_ms`.
    #[serde(default = "default_max_restarts")]
    pub max_restarts: u32,
    /// A run shorter than this counts as a failed start.
    #[serde(default = "default_min_uptime")]
    pub min_uptime_ms: u64,
    /// Wait at least this long before each automatic restart (the crash
    /// backoff wins when it is longer).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub delay_ms: u64,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            autorestart: true,
            max_restarts: DEFAULT_MAX_RESTARTS,
            min_uptime_ms: DEFAULT_MIN_UPTIME_MS,
            delay_ms: 0,
        }
    }
}

fn default_true() -> bool {
    true
}
fn one() -> u32 {
    1
}
fn is_one(n: &u32) -> bool {
    *n == 1
}
fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero(n: &u64) -> bool {
    *n == 0
}
fn default_kill_timeout() -> u64 {
    DEFAULT_KILL_TIMEOUT_MS
}
fn default_max_restarts() -> u32 {
    DEFAULT_MAX_RESTARTS
}
fn default_min_uptime() -> u64 {
    DEFAULT_MIN_UPTIME_MS
}

impl ProcessConfig {
    /// What it waits for: `depends-on` and the databases it `uses`.
    pub fn dependencies(&self) -> Vec<String> {
        let mut all = self.depends_on.clone();
        for u in &self.uses {
            if !all.contains(&u.name) {
                all.push(u.name.clone());
            }
        }
        all
    }

    /// The port it listens on: its own, or its database's.
    pub fn listen_port(&self) -> Option<u16> {
        match &self.database {
            Some(db) => db.port.or(db.engine.default_port()),
            None => self.port,
        }
    }

    pub fn new(
        proc_name: String,
        exec_dir: PathBuf,
        exec_name: PathBuf,
        exec_args: Vec<String>,
    ) -> Self {
        Self {
            id: None,
            proc_name,
            exec_dir,
            exec_name,
            exec_args,
            env: BTreeMap::new(),
            active: true,
            max_log_size: None,
            restart: RestartPolicy::default(),
            kill_timeout_ms: DEFAULT_KILL_TIMEOUT_MS,
            env_file: None,
            infra_file: None,
            stop_exit_codes: Vec::new(),
            max_memory: None,
            cron: None,
            log_timestamps: false,
            log_dir: None,
            kind: Kind::Process,
            project: None,
            instances: 1,
            port: None,
            health: None,
            depends_on: Vec::new(),
            job: None,
            database: None,
            uses: Vec::new(),
            alerts: None,
            metrics: None,
            instance: None,
        }
    }

    /// The part of `~/.pm3/processes` that holds this copy's files: `NAME`,
    /// or `NAME/instances/k` for instance k > 0 of a cluster (instance 0 keeps
    /// the history of a process that became a cluster).
    pub fn state_name(&self) -> String {
        match self.instance {
            Some(k) if k > 0 => format!("{}/instances/{k}", self.proc_name),
            _ => self.proc_name.clone(),
        }
    }

    /// `web` or `web:2`.
    pub fn display_name(&self) -> String {
        match self.instance {
            Some(k) => format!("{}:{k}", self.proc_name),
            None => self.proc_name.clone(),
        }
    }

    /// The port of instance `k`.
    pub fn instance_port(&self, k: u32) -> Option<u16> {
        self.port.and_then(|p| u16::try_from(u32::from(p) + k).ok())
    }

    /// Checks everything the daemon relies on before starting or saving.
    pub fn validate(&self) -> Result<(), String> {
        match self.problems().into_iter().next() {
            Some(first) => Err(first),
            None => Ok(()),
        }
    }

    /// Everything [`validate`](Self::validate) rejects, not just the first.
    pub fn problems(&self) -> Vec<String> {
        let mut found = Vec::new();
        found.extend(validate_proc_name(&self.proc_name).err());
        // A database's program and directory are its engine's and its
        // data's, set by the daemon.
        if self.kind != Kind::Database {
            found.extend(absolute("exec_dir", &self.exec_dir).err());
            found.extend(absolute("exec_name", &self.exec_name).err());
        }
        if let Some(mb) = self.max_log_size
            && !(1..=MAX_LOG_SIZE_MB).contains(&mb)
        {
            found.push(format!(
                "max-log-size must be 1M to {MAX_LOG_SIZE_MB}M, not {mb}M"
            ));
        }
        if self.kill_timeout_ms > MAX_KILL_TIMEOUT_MS {
            found.push(format!(
                "kill-timeout must be at most 1h, not {}",
                format_duration_ms(self.kill_timeout_ms)
            ));
        }
        if self.restart.max_restarts > MAX_RESTARTS_LIMIT {
            found.push(format!(
                "max-restarts must be at most {MAX_RESTARTS_LIMIT}, not {}",
                self.restart.max_restarts
            ));
        }
        if self.restart.min_uptime_ms > MAX_MIN_UPTIME_MS {
            found.push(format!(
                "min-uptime must be at most 1d, not {}",
                format_duration_ms(self.restart.min_uptime_ms)
            ));
        }
        if self.restart.delay_ms > MAX_RESTART_DELAY_MS {
            found.push(format!(
                "restart-delay must be at most 1h, not {}",
                format_duration_ms(self.restart.delay_ms)
            ));
        }
        found.extend(validate_stop_exit_codes(&self.stop_exit_codes).err());
        if let Some(bytes) = self.max_memory {
            found.extend(validate_max_memory(bytes).err());
        }
        if let Some(cron) = &self.cron {
            found.extend(
                crate::cron::Cron::parse(cron)
                    .err()
                    .map(|e| format!("cron: {e}")),
            );
        }
        if let Some(p) = &self.log_dir {
            found.extend(absolute("log-dir", p).err());
        }
        if let Some(p) = &self.env_file {
            found.extend(absolute("env-file", p).err());
        }
        if let Some(p) = &self.infra_file {
            found.extend(absolute("infra-file", p).err());
        }
        found.extend(
            self.env
                .iter()
                .filter_map(|(k, v)| validate_env(k, v).err()),
        );
        found.extend(self.kind_problems());
        found
    }

    /// What does not fit the kind: `instances` outside a cluster, a job
    /// without a schedule, ports out of range.
    fn kind_problems(&self) -> Vec<String> {
        let mut found = Vec::new();
        if let Some(project) = &self.project {
            found.extend(
                validate_proc_name(project)
                    .err()
                    .map(|e| format!("project: {e}")),
            );
        }
        for d in &self.depends_on {
            found.extend(
                validate_proc_name(d)
                    .err()
                    .map(|e| format!("depends-on: {e}")),
            );
        }
        if self.depends_on.contains(&self.proc_name) {
            found.push(format!(
                "depends-on: {} cannot depend on itself",
                self.proc_name
            ));
        }
        match self.kind {
            Kind::Cluster => {
                if !(1..=MAX_INSTANCES).contains(&self.instances) {
                    found.push(format!(
                        "instances must be 1 to {MAX_INSTANCES}, not {}",
                        self.instances
                    ));
                }
            }
            _ if self.instances != 1 => found.push(format!(
                "instances: only a cluster has instances ({} has {})",
                self.kind, self.instances
            )),
            _ => {}
        }
        if let Some(port) = self.port {
            if port == 0 {
                found.push("port must be 1 to 65535".into());
            } else if self
                .instance_port(self.instances.saturating_sub(1))
                .is_none()
            {
                found.push(format!(
                    "port: {port} + {} instances goes past 65535",
                    self.instances
                ));
            }
        }
        if let Some(h) = &self.health {
            if h.needs_port() && self.port.is_none() {
                found.push(format!(
                    "health: \"{}\" uses {{port}}, but there is no port setting",
                    h.spec()
                ));
            }
            if h.retries == 0 || h.passes == 0 {
                found.push("health: retries and passes must be at least 1".into());
            }
            if h.interval_ms == 0 || h.timeout_ms == 0 || h.start_interval_ms == 0 {
                found.push(
                    "health: interval, timeout and start-interval must be longer than 0".into(),
                );
            }
            if h.expect_status.0 > h.expect_status.1
                || h.expect_status.0 < 100
                || h.expect_status.1 > 599
            {
                found.push(
                    "health: expect-status must be a range of HTTP codes like \"200-299\"".into(),
                );
            }
        }
        for u in &self.uses {
            found.extend(
                validate_proc_name(&u.name)
                    .err()
                    .map(|e| format!("uses: {e}")),
            );
            if let Some(env) = &u.env
                && !crate::database::valid_env_name(env)
            {
                found.push(format!("uses: env=\"{env}\" is not a variable name"));
            }
        }
        match (self.kind, &self.database) {
            (Kind::Database, None) => found.push("a database needs an engine".into()),
            (Kind::Database, Some(db)) => {
                found.extend(db.problems(&self.proc_name));
                if !self.uses.is_empty() {
                    found.push("uses: a database does not use another database".into());
                }
                if self.health.is_some() {
                    found.push("health: pm3 checks a database itself".into());
                }
                if self.port.is_some() {
                    found.push("port: write it inside the database block".into());
                }
            }
            (_, Some(_)) => found.push(format!("engine: a {} has no engine", self.kind)),
            _ => {}
        }
        match (self.kind, &self.job) {
            (Kind::Job, None) => found.push("a job needs a schedule".into()),
            (Kind::Job, Some(job)) => {
                if job.schedule.is_empty() && !job.on_up {
                    found.push("a job needs a schedule, or on \"up\"".into());
                } else if !job.schedule.is_empty()
                    && let Err(e) = crate::cron::Cron::parse(&job.schedule)
                {
                    found.push(format!("schedule: {e}"));
                }
                if let Some(tz) = &job.timezone {
                    found.extend(validate_zone_name(tz).err());
                }
                if job.retries > MAX_JOB_RETRIES {
                    found.push(format!("retries must be at most {MAX_JOB_RETRIES}"));
                }
                if !(1..=MAX_KEEP_RUNS).contains(&job.keep_runs) {
                    found.push(format!("keep-runs must be 1 to {MAX_KEEP_RUNS}"));
                }
                if job.timeout_ms == Some(0) {
                    found.push("timeout must be longer than 0".into());
                }
                if self.cron.is_some() {
                    found.push("cron: a job runs on its schedule; cron restarts a process".into());
                }
                if self.health.is_some() {
                    found.push("health: a job has no health check".into());
                }
            }
            (_, Some(_)) => found.push(format!(
                "schedule: a {} has no schedule (that is a job)",
                self.kind
            )),
            _ => {}
        }
        found
    }

    /// Size in bytes at which each log file is rotated.
    pub fn max_log_bytes(&self) -> u64 {
        max_log_bytes(self.max_log_size)
    }
}

/// Rotation size in bytes for a `max_log_size` setting (MiB, `None`: default).
pub fn max_log_bytes(max_log_size: Option<u64>) -> u64 {
    max_log_size
        .filter(|mb| *mb > 0)
        .unwrap_or(DEFAULT_MAX_LOG_SIZE_MB)
        .saturating_mul(1024 * 1024)
}

/// `stop-exit-codes`: 0 to 255, each once, at most [`MAX_STOP_EXIT_CODES`].
pub fn validate_stop_exit_codes(codes: &[i32]) -> Result<(), String> {
    if let Some(bad) = codes.iter().find(|c| !(0..=255).contains(*c)) {
        return Err(format!(
            "stop-exit-codes: {bad} is not an exit code (0 to 255)"
        ));
    }
    if codes.len() > MAX_STOP_EXIT_CODES {
        return Err(format!(
            "stop-exit-codes: at most {MAX_STOP_EXIT_CODES} codes"
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    if let Some(dup) = codes.iter().find(|c| !seen.insert(**c)) {
        return Err(format!("stop-exit-codes: {dup} is given twice"));
    }
    Ok(())
}

pub fn validate_max_memory(bytes: u64) -> Result<(), String> {
    if !(MIN_MAX_MEMORY..=MAX_MAX_MEMORY).contains(&bytes) {
        return Err(format!(
            "max-memory must be between 1M and 1P, not {}",
            format_size(bytes)
        ));
    }
    Ok(())
}

/// `500M`, `1G`, `512K`, `1.5G` or bytes: a size in bytes (K, M, G, T, P are
/// powers of 1024, as in PM2; `MB`, `MiB` mean the same as `M`).
pub fn parse_size(text: &str) -> Result<u64, String> {
    let t = text.trim();
    let bad = || format!("'{text}' is not a size; write it like 500M or 1G");
    let split = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    let unit = unit.trim().to_ascii_uppercase();
    let power = match unit.trim_end_matches("IB").trim_end_matches('B') {
        "" => 0,
        "K" => 1,
        "M" => 2,
        "G" => 3,
        "T" => 4,
        "P" => 5,
        _ => return Err(bad()),
    };
    if num.is_empty() {
        return Err(bad());
    }
    let scale = 1024f64.powi(power);
    let n: f64 = num.parse().map_err(|_| bad())?;
    let bytes = (n * scale).round();
    if !bytes.is_finite() || bytes < 0.0 || bytes > u64::MAX as f64 {
        return Err(bad());
    }
    Ok(bytes as u64)
}

/// The shortest exact form [`parse_size`] reads back: `500M`, `1536K`, `100`.
pub fn format_size(bytes: u64) -> String {
    for (unit, power) in [("P", 5), ("T", 4), ("G", 3), ("M", 2), ("K", 1)] {
        let scale = 1u64 << (10 * power);
        if bytes >= scale && bytes.is_multiple_of(scale) {
            return format!("{}{unit}", bytes / scale);
        }
    }
    bytes.to_string()
}

/// Variable names must be non-empty and free of `=` and NUL; values free of NUL.
pub fn validate_env(key: &str, value: &str) -> Result<(), String> {
    if key.is_empty() || key.contains('=') || key.contains('\0') {
        return Err(format!("invalid environment variable name '{key}'"));
    }
    if value.contains('\0') {
        return Err(format!("environment variable {key} contains a NUL byte"));
    }
    Ok(())
}

/// Parses `KEY=VALUE` (as given to `--env`).
pub fn parse_env_pair(pair: &str) -> Result<(String, String), String> {
    let (key, value) = pair
        .split_once('=')
        .ok_or_else(|| format!("'{pair}' is not KEY=VALUE"))?;
    validate_env(key, value)?;
    Ok((key.to_string(), value.to_string()))
}

/// Names become file and directory names: `[A-Za-z0-9._-]`, not `.`/`..`.
pub fn validate_proc_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("process name is empty".into());
    }
    if name.len() > MAX_PROC_NAME_LEN {
        return Err(format!(
            "process name is longer than {MAX_PROC_NAME_LEN} characters"
        ));
    }
    if name == "." || name == ".." {
        return Err(format!("'{name}' is not a valid process name"));
    }
    if let Some(c) = name
        .chars()
        .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
    {
        return Err(format!(
            "process name '{name}' contains '{c}'; use letters, digits, '.', '_' or '-'"
        ));
    }
    Ok(())
}

/// `Europe/Moscow`, `UTC`: a name under `/usr/share/zoneinfo`.
pub fn validate_zone_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && !name.starts_with('/')
        && name.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+'))
        });
    if ok {
        Ok(())
    } else {
        Err(format!(
            "timezone: '{name}' is not a time zone name like \"Europe/Moscow\""
        ))
    }
}

/// `500ms`, `5s`, `2m`, `1h`, `7d`, or several (`1h30m`): milliseconds.
/// A bare number is refused: with no unit it is unclear what it means.
pub fn parse_duration_ms(text: &str) -> Result<u64, String> {
    let t = text.trim();
    let bad = || format!("'{text}' is not a duration; write it like 500ms, 5s, 2m, 1h or 1h30m");
    if t.is_empty() {
        return Err(bad());
    }
    let mut rest = t;
    let mut total = 0f64;
    while !rest.is_empty() {
        let num_len = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .ok_or_else(|| format!("'{text}' has no unit; write it like 5s or 500ms"))?;
        let (num, tail) = rest.split_at(num_len);
        let unit_len = tail
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(tail.len());
        let (unit, tail) = tail.split_at(unit_len);
        let n: f64 = num.parse().map_err(|_| bad())?;
        let scale = match unit.trim() {
            "ms" => 1.0,
            "s" => 1_000.0,
            "m" => 60_000.0,
            "h" => 3_600_000.0,
            "d" => 86_400_000.0,
            _ => return Err(bad()),
        };
        total += n * scale;
        rest = tail;
    }
    if !total.is_finite() || total < 0.0 || total > u64::MAX as f64 {
        return Err(bad());
    }
    Ok(total.round() as u64)
}

/// The shortest exact form [`parse_duration_ms`] reads back: `5s`, `1h30m`, `250ms`.
pub fn format_duration_ms(ms: u64) -> String {
    if ms == 0 {
        return "0s".into();
    }
    let mut out = String::new();
    let mut rest = ms;
    for (unit, size) in [
        ("d", 86_400_000),
        ("h", 3_600_000),
        ("m", 60_000),
        ("s", 1_000),
    ] {
        if rest >= size && (rest.is_multiple_of(size) || out.len() < 8) {
            let n = rest / size;
            if n > 0 {
                out.push_str(&format!("{n}{unit}"));
                rest -= n * size;
            }
        }
    }
    if rest > 0 {
        out.push_str(&format!("{rest}ms"));
    }
    out
}

fn absolute(field: &str, p: &Path) -> Result<(), String> {
    if p.is_absolute() {
        Ok(())
    } else {
        Err(format!(
            "{field} must be an absolute path: '{}'",
            p.display()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abs(p: &str) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(format!("C:\\{p}"))
        } else {
            PathBuf::from(format!("/{p}"))
        }
    }

    #[test]
    fn args_with_spaces_and_empty_strings_survive_json() {
        let cfg = ProcessConfig::new(
            "api".into(),
            abs("srv"),
            abs("bin/node"),
            vec!["--msg".into(), "hello world".into(), "".into()],
        );
        let json = serde_json::to_string(&cfg).unwrap();
        let back: ProcessConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, cfg);
        assert_eq!(back.exec_args[1], "hello world");
        assert_eq!(back.exec_args[2], "");
    }

    #[test]
    fn missing_optional_fields_take_defaults() {
        let json = serde_json::json!({"proc_name":"a","exec_dir":abs("x"),"exec_name":abs("y")});
        let cfg: ProcessConfig = serde_json::from_value(json).unwrap();
        assert!(cfg.active && cfg.restart.autorestart);
        assert_eq!(cfg.kill_timeout_ms, DEFAULT_KILL_TIMEOUT_MS);
    }

    #[test]
    fn validation_rejects_bad_names_relative_paths_and_zero_log_size() {
        for bad in ["", ".", "..", "a b", "a/b", "a\\b", "a\nb", "ä"] {
            assert!(validate_proc_name(bad).is_err(), "{bad:?}");
        }
        assert!(validate_proc_name("api-1.v2_x").is_ok());
        let mut cfg = ProcessConfig::new("a".into(), abs("x"), abs("y"), vec![]);
        assert!(cfg.validate().is_ok());
        cfg.max_log_size = Some(0);
        assert!(cfg.validate().is_err());
        cfg.max_log_size = Some(1);
        cfg.exec_name = PathBuf::from("node");
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn env_and_id_roundtrip_and_are_omitted_when_unset() {
        let mut cfg = ProcessConfig::new("a".into(), abs("x"), abs("y"), vec![]);
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(
            !json.contains("\"env\"") && !json.contains("\"id\""),
            "{json}"
        );
        cfg.id = Some(7);
        cfg.env.insert("PORT".into(), "3000".into());
        let back: ProcessConfig =
            serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(back, cfg);
        cfg.env.insert("A=B".into(), "x".into());
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn sizes() {
        for (text, bytes) in [
            ("500M", 500 << 20),
            ("1G", 1 << 30),
            ("1.5G", 3 << 29),
            ("512k", 512 << 10),
            ("200MB", 200 << 20),
            ("2GiB", 2 << 30),
            ("1048576", 1 << 20),
        ] {
            assert_eq!(parse_size(text), Ok(bytes), "{text}");
        }
        for bad in ["", "M", "500 megs", "-1M", "1X", "1.2.3G"] {
            let err = parse_size(bad).unwrap_err();
            assert!(err.contains("write it like 500M"), "{bad}: {err}");
        }
        assert_eq!(format_size(500 << 20), "500M");
        assert_eq!(format_size(1536 << 10), "1536K");
        assert_eq!(format_size(1 << 30), "1G");
        assert_eq!(format_size(100), "100");
        assert!(validate_max_memory(1 << 19).is_err());
    }

    #[test]
    fn new_settings_are_checked() {
        let mut cfg = ProcessConfig::new("a".into(), abs("x"), abs("y"), vec![]);
        cfg.stop_exit_codes = vec![0, 2];
        cfg.cron = Some("0 3 * * *".into());
        cfg.max_memory = Some(500 << 20);
        cfg.log_dir = Some(abs("var/log/a"));
        cfg.restart.delay_ms = 1000;
        assert_eq!(cfg.problems(), Vec::<String>::new());
        cfg.stop_exit_codes = vec![0, 0, 300];
        cfg.cron = Some("0 3 * *".into());
        cfg.log_dir = Some("rel".into());
        cfg.restart.delay_ms = MAX_RESTART_DELAY_MS + 1;
        let problems = cfg.problems();
        for want in [
            "stop-exit-codes: 300",
            "cron: a schedule has 5 fields",
            "log-dir must be",
            "restart-delay must be",
        ] {
            assert!(
                problems.iter().any(|p| p.starts_with(want)),
                "{want}: {problems:?}"
            );
        }
        // A 0.5 daemon reads what a 0.6 CLI sends when nothing new is set.
        let plain = ProcessConfig::new("a".into(), abs("x"), abs("y"), vec![]);
        let json = serde_json::to_string(&plain).unwrap();
        for key in [
            "stop_exit_codes",
            "max_memory",
            "cron",
            "log_timestamps",
            "log_dir",
            "delay_ms",
        ] {
            assert!(!json.contains(key), "{key} in {json}");
        }
    }

    #[test]
    fn env_pairs_and_log_sizes() {
        assert_eq!(parse_env_pair("A=b=c").unwrap(), ("A".into(), "b=c".into()));
        assert_eq!(parse_env_pair("A=").unwrap(), ("A".into(), "".into()));
        assert!(parse_env_pair("A").is_err());
        assert!(parse_env_pair("=x").is_err());
        assert_eq!(max_log_bytes(None), 10 * 1024 * 1024);
        assert_eq!(max_log_bytes(Some(0)), 10 * 1024 * 1024);
        assert_eq!(max_log_bytes(Some(2)), 2 * 1024 * 1024);
    }
}
