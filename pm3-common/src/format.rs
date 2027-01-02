//! The KDL format of pm3, as it is now: project files (`infra.pm3.kdl`)
//! and the saved state (`~/.pm3/configs/NAME.kdl`) use the same blocks.
//!
//! ```kdl
//! project "shop"
//!
//! process "api" {
//!     run "node server.js"
//!     env-file ".env"
//! }
//!
//! job "backup" {
//!     run "./backup.sh"
//!     schedule "0 3 * * *"
//! }
//!
//! cluster "web" {
//!     run "node web.js"
//!     instances 4
//!     port 3000
//!     health "http://127.0.0.1:{port}/health"
//! }
//! ```
//!
//! Only `run` is needed (and `schedule` in a job); everything else has a
//! default from one table, [`defaults`]. The parser is strict about the
//! rest: an unknown or misspelled setting, one given twice, or a value of
//! the wrong type is an error with its line and a hint. A lost line falls
//! back to its default, and `pm3 apply`/`up` show that as a change before
//! anything happens.
//!
//! There is no version number in the files. Files of pm3 0.3 to 0.6.1
//! (`format=2|3|4`) are read by the older reader in [`crate::kdl_config`] and
//! written anew in this form.

use crate::config::{
    Concurrency, Health, JobSettings, Kind, ProcessConfig, format_duration_ms, format_size,
    parse_duration_ms, parse_size,
};
use crate::database::{
    Backup, Build, Compress, CustomExtension, DbSettings, Engine, Image, Keep, Tls, UpdateMode,
    Uses,
};
use crate::kdl_config::{Ctx, Problem, parse_document, path_str, quote};
use kdl::{KdlNode, KdlValue};
use std::collections::HashMap;
use std::path::PathBuf;

/// Where a block is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A project file, written by people: paths relative to it, no ids.
    Project,
    /// `~/.pm3/configs/NAME.kdl`, written by pm3: absolute paths, ids.
    Saved,
}

/// Settings of every kind.
pub(crate) const COMMON: &[&str] = &[
    "run",
    "exec",
    "args",
    "cwd",
    "active",
    "env-file",
    "kill-timeout",
    "kill-timeout-ms",
    "stop-exit-codes",
    "max-memory",
    "max-log-size",
    "max-log-size-mb",
    "log-timestamps",
    "log-dir",
    "depends-on",
    "uses",
    "alerts",
    "metrics",
];
/// Restarts: processes and clusters.
const RESTARTS: &[&str] = &[
    "restart",
    "max-restarts",
    "min-uptime",
    "restart-delay",
    "cron",
    "health",
    "port",
];
const CLUSTER: &[&str] = &["instances"];
const JOB: &[&str] = &[
    "schedule",
    "timezone",
    "timeout",
    "retries",
    "retry-delay",
    "concurrency",
    "catch-up",
    "keep-runs",
    "on",
];
/// Only in the saved state: what the project is not to say about itself.
const SAVED: &[&str] = &["project", "infra-file"];

/// The settings a block of `kind` takes.
pub fn settings_for(kind: Kind, mode: Mode) -> Vec<&'static str> {
    let mut all: Vec<&str> = if kind == Kind::Database {
        DATABASE_COMMON.to_vec()
    } else {
        COMMON.to_vec()
    };
    match kind {
        Kind::Database => all.extend(DATABASE),
        Kind::Process => all.extend(RESTARTS),
        Kind::Cluster => {
            all.extend(RESTARTS);
            all.extend(CLUSTER);
        }
        Kind::Job => all.extend(JOB),
    }
    if mode == Mode::Saved {
        all.extend(SAVED);
    }
    all
}

/// Two spellings of one setting: either may be given, not both.
fn canonical(key: &str) -> &str {
    match key {
        "exec" => "run",
        "kill-timeout-ms" => "kill-timeout",
        "max-log-size-mb" => "max-log-size",
        k => k,
    }
}

/// Why a setting known to another kind is not taken here.
fn misplaced(kind: Kind, key: &str, name: &str) -> Option<String> {
    Some(match (kind, key) {
        (Kind::Database, "run" | "exec" | "args" | "cwd") => {
            "a database runs its engine; write engine \"postgres 18\" (a program of your own is a process)".to_string()
        }
        (Kind::Database, "env-file") => {
            "a database takes its password from password-env (its .env is pm3's)".to_string()
        }
        (Kind::Database, "health") => {
            "pm3 checks a database itself, the way its engine answers".to_string()
        }
        (Kind::Database, "uses") => "a database does not use another database".to_string(),
        (Kind::Database, "instances") => {
            "a database runs as one process; replicas come in a later pm3".to_string()
        }
        (Kind::Database, "restart" | "max-restarts" | "min-uptime" | "restart-delay" | "cron") => {
            format!("pm3 restarts a database itself; '{key}' is for a process")
        }
        (Kind::Database, "max-memory") => {
            "a database has 'memory' (its cache); pm3 does not kill it for its size".to_string()
        }
        (Kind::Database, k) if JOB.contains(&k) => {
            format!("'{k}' is a job setting; a database backs up on 'backup' and updates on 'update'")
        }
        (Kind::Process | Kind::Cluster | Kind::Job, k) if DATABASE.contains(&k) && k != "port" => {
            format!("'{k}' is a database setting: write database \"{name}\" {{ engine \"postgres 18\" ... }}")
        }
        (Kind::Process | Kind::Job, "instances") => {
            format!("'instances' is for a cluster: write cluster \"{name}\" {{ ... instances N }}")
        }
        (Kind::Process | Kind::Cluster, k) if JOB.contains(&k) => {
            if k == "schedule" {
                format!(
                    "'schedule' makes it a job: write job \"{name}\" {{ run ...; schedule ... }}; to restart a process on a schedule, use cron"
                )
            } else {
                format!("'{k}' is a job setting: write job \"{name}\" {{ ... }}")
            }
        }
        (Kind::Job, "cron") => "a job runs on 'schedule'; 'cron' restarts a process".to_string(),
        (Kind::Job, "restart" | "max-restarts" | "min-uptime" | "restart-delay") => {
            "a job is not restarted when it ends; failed runs are tried again with 'retries'"
                .to_string()
        }
        (Kind::Job, "health" | "port") => format!("a job has no '{key}'"),
        (_, "project" | "infra-file") => format!(
            "'{key}' is pm3's own record; a project file says it with its place (and `project \"NAME\"` at the top)"
        ),
        _ => return None,
    })
}

type Res<T> = Result<T, Problem>;

/// An entity block as written: paths are not resolved or checked yet.
pub(crate) struct Block<'n> {
    pub cfg: ProcessConfig,
    /// The settings that were given, by name.
    pub nodes: HashMap<&'n str, &'n KdlNode>,
    /// `cwd` was given.
    pub has_cwd: bool,
}

fn null_or(v: &KdlValue) -> Option<&KdlValue> {
    (!v.is_null()).then_some(v)
}

impl Ctx<'_> {
    fn duration(&self, node: &KdlNode, v: &KdlValue) -> Res<u64> {
        let what = node.name().value();
        match v.as_string() {
            Some(text) => {
                parse_duration_ms(text).map_err(|e| self.err(node, format!("{what}: {e}")))
            }
            None if v.as_integer().is_some() => Err(self.err(
                node,
                format!("{what} needs a unit: write it like \"5s\" or \"500ms\""),
            )),
            None => Err(self.err(node, format!("{what} must be a duration like \"5s\""))),
        }
    }

    fn opt_duration(&self, node: &KdlNode) -> Res<Option<u64>> {
        match null_or(self.one(node)?) {
            None => Ok(None),
            Some(v) => self.duration(node, v).map(Some),
        }
    }

    fn opt_string(&self, node: &KdlNode, example: &str) -> Res<Option<String>> {
        match null_or(self.one(node)?) {
            None => Ok(None),
            Some(v) => v.as_string().map(|s| Some(s.to_string())).ok_or_else(|| {
                self.err(
                    node,
                    format!(
                        "'{}' must be a string like {example}, or #null for none",
                        node.name().value()
                    ),
                )
            }),
        }
    }

    fn strings(&self, node: &KdlNode) -> Res<Vec<String>> {
        self.args(node, &[])?
            .into_iter()
            .map(|v| {
                v.as_string().map(str::to_string).ok_or_else(|| {
                    self.err(
                        node,
                        format!("every value of '{}' must be a string", node.name().value()),
                    )
                })
            })
            .collect()
    }

    fn size_mb(&self, node: &KdlNode, v: &KdlValue) -> Res<u64> {
        let bytes = match v.as_string() {
            Some(text) => {
                parse_size(text).map_err(|e| self.err(node, format!("max-log-size: {e}")))?
            }
            None => self.number::<u64>(node, v, "max-log-size")?,
        };
        let mib = 1024 * 1024;
        if bytes == 0 || !bytes.is_multiple_of(mib) {
            return Err(self.err(
                node,
                "max-log-size must be whole megabytes, like \"10M\" or \"1G\"",
            ));
        }
        Ok(bytes / mib)
    }

    /// `health "SPEC"` or `health "SPEC" { interval "5s" ... }`.
    fn health(&self, node: &KdlNode) -> Res<Option<Health>> {
        let values = self.entries(node, &[])?;
        let spec = match values.as_slice() {
            [v] if v.is_null() => {
                if node.children().is_some_and(|c| !c.nodes().is_empty()) {
                    return Err(self.err(node, "'health #null' takes no block"));
                }
                return Ok(None);
            }
            [v] => v.as_string().ok_or_else(|| {
                self.err(
                    node,
                    "health needs a check like \"http://127.0.0.1:{port}/health\"",
                )
            })?,
            _ => {
                return Err(self.err(
                    node,
                    "health takes one check: \"http://127.0.0.1:{port}/health\", \"tcp:{port}\", \"cmd: ./check.sh\" or \"notify\"",
                ));
            }
        };
        let check = Health::parse_spec(spec).map_err(|e| self.err(node, format!("health: {e}")))?;
        let mut h = Health::new(check);
        let keys = HEALTH_KEYS;
        let mut seen = std::collections::HashSet::new();
        for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
            let key = child.name().value();
            if !keys.contains(&key) {
                let mut msg = format!("unknown health setting '{key}'");
                if let Some(near) = crate::suggest::closest(key, keys) {
                    msg.push_str(&format!(" (did you mean '{near}'?)"));
                }
                msg.push_str(&format!("; settings: {}", keys.join(", ")));
                return Err(self.err(child, msg));
            }
            if !seen.insert(key) {
                return Err(self.err(child, format!("'{key}' is given twice")));
            }
            match key {
                "interval" => h.interval_ms = self.duration(child, self.one(child)?)?,
                "timeout" => h.timeout_ms = self.duration(child, self.one(child)?)?,
                "start-period" => h.start_period_ms = self.duration(child, self.one(child)?)?,
                "start-interval" => h.start_interval_ms = self.duration(child, self.one(child)?)?,
                "retries" => h.retries = self.number(child, self.one(child)?, "retries")?,
                "passes" => h.passes = self.number(child, self.one(child)?, "passes")?,
                "method" => {
                    let m = self.string(child)?.to_ascii_uppercase();
                    if !matches!(m.as_str(), "GET" | "HEAD" | "POST" | "PUT" | "OPTIONS") {
                        return Err(
                            self.err(child, "method must be GET, HEAD, POST, PUT or OPTIONS")
                        );
                    }
                    h.method = m;
                }
                "expect-status" => {
                    let text = self.string(child)?;
                    h.expect_status = parse_status_range(&text).ok_or_else(|| {
                        self.err(
                            child,
                            "expect-status is a code or a range: \"200\", \"200-299\"",
                        )
                    })?;
                }
                "body-regex" => {
                    h.body_regex = self.opt_string(child, "\"ok\"")?;
                    if let Some(re) = &h.body_regex {
                        regex_lite::Regex::new(re)
                            .map_err(|e| self.err(child, format!("body-regex: {e}")))?;
                    }
                }
                "max-response" => h.max_response_ms = self.opt_duration(child)?,
                "on-unhealthy" => {
                    h.restart_unhealthy = match self.string(child)?.as_str() {
                        "restart" => true,
                        "none" => false,
                        _ => return Err(self.err(child, "on-unhealthy is \"restart\" or \"none\"")),
                    }
                }
                "headers" => {
                    if !child.entries().is_empty() {
                        return Err(self.err(
                            child,
                            "headers take a block: headers { Authorization \"Bearer x\" }",
                        ));
                    }
                    for header in child.children().map(|c| c.nodes()).unwrap_or_default() {
                        let value = self.string(header)?;
                        h.headers.push((header.name().value().to_string(), value));
                    }
                }
                _ => unreachable!(),
            }
        }
        Ok(Some(h))
    }

    /// One setting line, stored into `cfg`.
    fn entity_setting(&self, child: &KdlNode, cfg: &mut ProcessConfig) -> Res<()> {
        let key = child.name().value();
        if cfg.kind == Kind::Database && DATABASE.contains(&key) {
            let db = cfg
                .database
                .get_or_insert_with(|| DbSettings::new(Engine::Postgres));
            return self.database_setting(child, db);
        }
        match key {
            "uses" => self.uses(child, cfg)?,
            "alerts" => {
                let mut problems = Vec::new();
                let rules = crate::watch::parse_rules(self, child, &mut problems);
                if let Some(p) = problems.into_iter().next() {
                    return Err(p);
                }
                cfg.alerts = Some(rules);
            }
            "metrics" => cfg.metrics = Some(crate::watch::parse_entity_metrics(self, child)?),
            "on" if self.one(child)?.is_null() => job(cfg).on_up = false,
            "on" => match self.string(child)?.as_str() {
                "up" => job(cfg).on_up = true,
                other => {
                    return Err(self.err(
                        child,
                        format!("on \"{other}\": a job runs on \"up\" (each pm3 up/apply)"),
                    ));
                }
            },
            "run" => {
                let mut words = self.strings(child)?;
                if words.len() == 1 {
                    words = crate::words::split(&words[0])
                        .map_err(|e| self.err(child, format!("run: {e}")))?;
                }
                if words.first().is_none_or(String::is_empty) {
                    return Err(self.err(child, "run needs a command: run \"node server.js\""));
                }
                cfg.exec_name = PathBuf::from(words.remove(0));
                cfg.exec_args = words;
            }
            "exec" => cfg.exec_name = PathBuf::from(self.string(child)?),
            "args" => cfg.exec_args = self.strings(child)?,
            "cwd" => cfg.exec_dir = PathBuf::from(self.string(child)?),
            "active" => cfg.active = self.boolean(child, self.one(child)?, "active")?,
            "env-file" => cfg.env_file = self.optional_path(child)?,
            "log-dir" => cfg.log_dir = self.optional_path(child)?,
            "infra-file" => cfg.infra_file = self.optional_path(child)?,
            "project" => cfg.project = self.opt_string(child, "\"shop\"")?,
            "log-timestamps" => {
                cfg.log_timestamps = self.boolean(child, self.one(child)?, "log-timestamps")?
            }
            "kill-timeout" => cfg.kill_timeout_ms = self.duration(child, self.one(child)?)?,
            "kill-timeout-ms" => {
                cfg.kill_timeout_ms = self.number(child, self.one(child)?, "kill-timeout-ms")?
            }
            "max-log-size" => cfg.max_log_size = Some(self.size_mb(child, self.one(child)?)?),
            "max-log-size-mb" => {
                cfg.max_log_size = Some(self.number(child, self.one(child)?, "max-log-size-mb")?)
            }
            "restart" => {
                let props = ["autorestart", "max-restarts", "min-uptime-ms", "delay-ms"];
                let values = self.args(child, &props)?;
                match values.as_slice() {
                    [] => {}
                    [v] => {
                        cfg.restart.autorestart = match v.as_string() {
                            Some("always") => true,
                            Some("never") => false,
                            _ => return Err(self.err(child, "restart is \"always\" or \"never\"")),
                        }
                    }
                    _ => {
                        return Err(
                            self.err(child, "restart takes one value: \"always\" or \"never\"")
                        );
                    }
                }
                if let Some(v) = Ctx::property(child, "autorestart") {
                    if !values.is_empty() {
                        return Err(self.err(
                            child,
                            "write restart \"always\" or restart autorestart=..., not both",
                        ));
                    }
                    cfg.restart.autorestart = self.boolean(child, v, "autorestart")?;
                }
                if let Some(v) = Ctx::property(child, "max-restarts") {
                    cfg.restart.max_restarts = self.number(child, v, "max-restarts")?;
                }
                if let Some(v) = Ctx::property(child, "min-uptime-ms") {
                    cfg.restart.min_uptime_ms = self.number(child, v, "min-uptime-ms")?;
                }
                if let Some(v) = Ctx::property(child, "delay-ms") {
                    cfg.restart.delay_ms = self.number(child, v, "delay-ms")?;
                }
            }
            "max-restarts" => {
                cfg.restart.max_restarts = self.number(child, self.one(child)?, "max-restarts")?
            }
            "min-uptime" => cfg.restart.min_uptime_ms = self.duration(child, self.one(child)?)?,
            "restart-delay" => cfg.restart.delay_ms = self.duration(child, self.one(child)?)?,
            "cron" => cfg.cron = self.opt_string(child, "\"0 3 * * *\"")?,
            "max-memory" => {
                let v = self.one(child)?;
                cfg.max_memory = if v.is_null() {
                    None
                } else if let Some(text) = v.as_string() {
                    Some(
                        parse_size(text)
                            .map_err(|e| self.err(child, format!("max-memory: {e}")))?,
                    )
                } else {
                    Some(self.number(child, v, "max-memory").map_err(|_| {
                        self.err(
                            child,
                            "'max-memory' must be a size like \"500M\", or #null for none",
                        )
                    })?)
                };
            }
            "stop-exit-codes" => {
                let values = self.args(child, &[])?;
                cfg.stop_exit_codes = match values.as_slice() {
                    [v] if v.is_null() => Vec::new(),
                    [] => {
                        return Err(self.err(
                            child,
                            "'stop-exit-codes' needs codes (stop-exit-codes 0 2) or #null for none",
                        ));
                    }
                    values => values
                        .iter()
                        .map(|v| self.number::<i32>(child, v, "every stop exit code"))
                        .collect::<Res<_>>()?,
                };
            }
            "depends-on" => {
                let values = self.args(child, &[])?;
                cfg.depends_on = match values.as_slice() {
                    [v] if v.is_null() => Vec::new(),
                    [] => {
                        return Err(self.err(child, "depends-on names entities: depends-on \"db\""));
                    }
                    _ => self.strings(child)?,
                };
            }
            "port" => {
                cfg.port =
                    match null_or(self.one(child)?) {
                        None => None,
                        Some(v) => Some(self.number::<u16>(child, v, "port").map_err(|_| {
                            self.err(child, "port must be a number from 1 to 65535")
                        })?),
                    }
            }
            "instances" => cfg.instances = self.number(child, self.one(child)?, "instances")?,
            "health" => cfg.health = self.health(child)?,
            "schedule" => job(cfg).schedule = self.string(child)?,
            "timezone" => job(cfg).timezone = self.opt_string(child, "\"Europe/Moscow\"")?,
            "timeout" => job(cfg).timeout_ms = self.opt_duration(child)?,
            "retries" => job(cfg).retries = self.number(child, self.one(child)?, "retries")?,
            "retry-delay" => job(cfg).retry_delay_ms = self.duration(child, self.one(child)?)?,
            "concurrency" => {
                job(cfg).concurrency =
                    Concurrency::parse(&self.string(child)?).ok_or_else(|| {
                        self.err(child, "concurrency is \"forbid\", \"replace\" or \"allow\"")
                    })?
            }
            "catch-up" => job(cfg).catch_up = self.boolean(child, self.one(child)?, "catch-up")?,
            "keep-runs" => {
                job(cfg).keep_runs = self.number(child, self.one(child)?, "keep-runs")?
            }
            other => unreachable!("'{other}' is not a setting"),
        }
        Ok(())
    }

    /// The kind and name of an entity line, and its `id=` in the saved state.
    pub(crate) fn entity_head(
        &self,
        node: &KdlNode,
        mode: Mode,
    ) -> Res<(Kind, String, Option<u64>)> {
        let word = node.name().value();
        let Some(kind) = Kind::from_name(word) else {
            let mut msg = format!("unknown block '{word}'");
            if let Some(near) =
                crate::suggest::closest(word, ["process", "job", "cluster", "database", "project"])
            {
                msg.push_str(&format!(" (did you mean '{near}'?)"));
            }
            msg.push_str(
                "; a file holds process, job, cluster and database blocks, and one project line",
            );
            return Err(self.err(node, msg));
        };
        // The engines pm3 installs are Linux builds.
        if cfg!(windows) && kind == Kind::Database {
            return Err(self.err(
                node,
                "databases are not in the Windows build of pm3 yet (planned for 0.8.4); run them on Linux, or as a process of your own",
            ));
        }
        let mut name = None;
        let mut id = None;
        for entry in node.entries() {
            match entry.name().map(|n| n.value()) {
                None if name.is_none() => {
                    name = Some(entry.value().as_string().map(str::to_string).ok_or_else(
                        || {
                            self.err(
                                node,
                                format!(
                                    "the {kind} name must be a string: {kind} \"api\" {{ ... }}"
                                ),
                            )
                        },
                    )?);
                }
                None => {
                    return Err(self.err(
                        node,
                        format!("'{kind}' takes one name: {kind} \"api\" {{ ... }}"),
                    ));
                }
                Some("id") if mode == Mode::Saved => {
                    id = Some(self.number::<u64>(node, entry.value(), "id")?);
                }
                Some("id") => {
                    return Err(self.err(node, "remove id=; the daemon numbers entities itself"));
                }
                Some(other) => {
                    return Err(self.err(node, format!("'{kind}' has no property '{other}'")));
                }
            }
        }
        let name = name.ok_or_else(|| {
            self.err(
                node,
                format!("{kind} needs a name: {kind} \"api\" {{ ... }}"),
            )
        })?;
        Ok((kind, name, id))
    }

    /// An entity block. Every problem goes to `problems`; the block is as
    /// good as it could be read.
    pub(crate) fn entity<'n>(
        &self,
        node: &'n KdlNode,
        kind: Kind,
        name: String,
        mode: Mode,
        problems: &mut Vec<Problem>,
    ) -> Block<'n> {
        let mut cfg = ProcessConfig::new(name, PathBuf::new(), PathBuf::new(), Vec::new());
        cfg.kind = kind;
        if kind == Kind::Job {
            cfg.restart.autorestart = false;
        }
        if kind == Kind::Database {
            cfg.database = Some(DbSettings::new(Engine::Postgres));
        }
        let allowed = settings_for(kind, mode);
        let mut nodes: HashMap<&str, &KdlNode> = HashMap::new();
        let mut spelled: HashMap<&str, &str> = HashMap::new();
        for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
            let key = child.name().value();
            if !allowed.contains(&key) {
                let msg = misplaced(kind, key, &cfg.proc_name).unwrap_or_else(|| {
                    let mut msg = format!("unknown setting '{key}'");
                    let shown: Vec<&str> = allowed
                        .iter()
                        .copied()
                        .filter(|k| {
                            !matches!(*k, "exec" | "args" | "kill-timeout-ms" | "max-log-size-mb")
                        })
                        .collect();
                    if let Some(near) = crate::suggest::closest(key, shown.iter().copied()) {
                        msg.push_str(&format!(" (did you mean '{near}'?)"));
                    }
                    msg.push_str(&format!("; a {kind} takes: {}", shown.join(", ")));
                    msg
                });
                problems.push(self.err(child, msg));
                continue;
            }
            let canon = canonical(key);
            if REPEATABLE.contains(&key) {
                if let Err(e) = self.entity_setting(child, &mut cfg) {
                    problems.push(e);
                }
                nodes.entry(key).or_insert(child);
                continue;
            }
            if let Some(first) = spelled.insert(canon, key) {
                let msg = if first == key {
                    format!("'{key}' is given twice")
                } else {
                    format!("'{key}' and '{first}' say the same; keep one")
                };
                problems.push(self.err(child, msg));
                continue;
            }
            nodes.insert(key, child);
            if let Err(e) = self.entity_setting(child, &mut cfg) {
                problems.push(e);
            }
        }
        if nodes.contains_key("args") && !nodes.contains_key("exec") {
            problems.push(self.err(
                nodes["args"],
                "'args' goes with 'exec'; write run \"program arg1 arg2\"",
            ));
        }
        if let Some(restart) = nodes.get("restart") {
            for (prop, setting) in [
                ("max-restarts", "max-restarts"),
                ("min-uptime-ms", "min-uptime"),
                ("delay-ms", "restart-delay"),
            ] {
                if Ctx::property(restart, prop).is_some() && nodes.contains_key(setting) {
                    problems.push(self.err(
                        restart,
                        format!("restart {prop}=... and '{setting}' say the same; keep one"),
                    ));
                }
            }
        }
        if kind == Kind::Database {
            if !nodes.contains_key("engine") {
                problems.push(self.err(
                    node,
                    format!(
                        "database \"{}\" needs an engine: engine \"postgres 18\"",
                        cfg.proc_name
                    ),
                ));
            }
            if !nodes.contains_key("kill-timeout")
                && !nodes.contains_key("kill-timeout-ms")
                && let Some(db) = &cfg.database
            {
                cfg.kill_timeout_ms = db.engine.default_kill_timeout_ms();
            }
        } else if !nodes.contains_key("run") && !nodes.contains_key("exec") {
            problems.push(self.err(
                node,
                format!(
                    "{kind} \"{}\" needs a command: run \"node server.js\"",
                    cfg.proc_name
                ),
            ));
        }
        if kind == Kind::Job && !nodes.contains_key("schedule") && !nodes.contains_key("on") {
            problems.push(self.err(
                node,
                format!(
                    "job \"{}\" needs a schedule: schedule \"0 3 * * *\" (or on \"up\")",
                    cfg.proc_name
                ),
            ));
        }
        if mode == Mode::Saved && kind != Kind::Database && !nodes.contains_key("cwd") {
            problems.push(self.err(
                node,
                format!("{kind} \"{}\" is missing 'cwd'", cfg.proc_name),
            ));
        }
        let has_cwd = nodes.contains_key("cwd");
        Block {
            cfg,
            nodes,
            has_cwd,
        }
    }

    /// What [`ProcessConfig::problems`] finds, each on the line it is about.
    pub(crate) fn invalid(&self, node: &KdlNode, block: &Block) -> Vec<Problem> {
        block
            .cfg
            .problems()
            .into_iter()
            .map(|e| {
                let at = block
                    .nodes
                    .iter()
                    .find(|(key, _)| {
                        let k = canonical(key);
                        e.starts_with(**key)
                            || e.starts_with(k)
                            || (**key == "restart"
                                && ["max-restarts", "min-uptime", "delay-ms"]
                                    .iter()
                                    .any(|p| e.starts_with(p)))
                            || (**key == "run" && e.starts_with("exec_name"))
                            || (**key == "cwd" && e.starts_with("exec_dir"))
                    })
                    .map_or(node, |(_, n)| n);
                self.err(at, e)
            })
            .collect()
    }
}

/// Settings of a database block.
const DATABASE: &[&str] = &[
    "engine",
    "file",
    "image",
    "build",
    "extensions",
    "extension",
    "port",
    "data",
    "memory",
    "databases",
    "password-env",
    "auth",
    "listen",
    "tls",
    "allow",
    "settings",
    "update",
    "backup",
];
/// Settings shared with the other kinds that a database takes too.
const DATABASE_COMMON: &[&str] = &[
    "active",
    "kill-timeout",
    "kill-timeout-ms",
    "max-log-size",
    "max-log-size-mb",
    "log-timestamps",
    "log-dir",
    "depends-on",
    "alerts",
    "metrics",
];
/// The children of a `health` block.
pub(crate) const HEALTH_KEYS: [&str; 12] = [
    "interval",
    "timeout",
    "retries",
    "passes",
    "start-period",
    "start-interval",
    "method",
    "expect-status",
    "body-regex",
    "headers",
    "max-response",
    "on-unhealthy",
];
pub(crate) const BUILD_KEYS: &[&str] = &[
    "source",
    "patch",
    "configure",
    "cmake-options",
    "env",
    "jobs",
];
pub(crate) const TLS_KEYS: &[&str] = &["cert", "key"];
pub(crate) const UPDATE_KEYS: &[&str] = &["schedule", "mode", "backup"];
pub(crate) const BACKUP_KEYS: &[&str] = &[
    "schedule",
    "timezone",
    "format",
    "compress",
    "keep",
    "keep-local",
    "to",
    "encrypt-env",
    "verify",
    "run",
    "restore",
    "before",
    "after",
    "timeout",
    "jobs",
];
/// Settings that may be given more than once.
const REPEATABLE: &[&str] = &["extension", "backup", "uses"];

/// A KDL scalar as it is written: `"16MB"`, `200`, `#true`.
fn literal(v: &KdlValue) -> String {
    if let Some(s) = v.as_string() {
        quote(s)
    } else if let Some(b) = v.as_bool() {
        bool_lit(b)
    } else if v.is_null() {
        "#null".into()
    } else {
        v.to_string()
    }
}

impl Ctx<'_> {
    fn children<'n>(&self, node: &'n KdlNode) -> &'n [KdlNode] {
        node.children().map(|c| c.nodes()).unwrap_or_default()
    }

    /// A string property, if given.
    fn prop_string(&self, node: &KdlNode, key: &str) -> Res<Option<String>> {
        match Ctx::property(node, key) {
            None => Ok(None),
            Some(v) => v
                .as_string()
                .map(|s| Some(s.to_string()))
                .ok_or_else(|| self.err(node, format!("{key}= must be a string"))),
        }
    }

    fn prop_bool(&self, node: &KdlNode, key: &str) -> Res<bool> {
        match Ctx::property(node, key) {
            None => Ok(false),
            Some(v) => self.boolean(node, v, &format!("{key}=")),
        }
    }

    /// Children of a block, each known and given once (unless repeatable).
    fn sub_block<'n>(
        &self,
        node: &'n KdlNode,
        allowed: &[&str],
        repeatable: &[&str],
        what: &str,
    ) -> Res<Vec<&'n KdlNode>> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for child in self.children(node) {
            let key = child.name().value();
            if !allowed.contains(&key) {
                let mut msg = format!("unknown setting '{key}' in {what}");
                if let Some(near) = crate::suggest::closest(key, allowed.iter().copied()) {
                    msg.push_str(&format!(" (did you mean '{near}'?)"));
                }
                msg.push_str(&format!("; it takes: {}", allowed.join(", ")));
                return Err(self.err(child, msg));
            }
            if !repeatable.contains(&key) && !seen.insert(key) {
                return Err(self.err(child, format!("'{key}' is given twice in {what}")));
            }
            out.push(child);
        }
        Ok(out)
    }

    /// One setting line of a database block.
    fn database_setting(&self, child: &KdlNode, db: &mut DbSettings) -> Res<()> {
        let key = child.name().value();
        match key {
            "engine" => {
                let text = self.string(child)?;
                let mut words = text.split_whitespace();
                let name = words.next().unwrap_or_default();
                let version = words.next();
                if words.next().is_some() {
                    return Err(self.err(
                        child,
                        "engine is a name and a version: engine \"postgres 18\"",
                    ));
                }
                let engine = Engine::parse(name).ok_or_else(|| {
                    let mut msg = format!("unknown engine '{name}'");
                    if let Some(near) = crate::suggest::closest(
                        name,
                        crate::database::ENGINES.iter().map(|e| e.as_str()),
                    ) {
                        msg.push_str(&format!(" (did you mean '{near}'?)"));
                    }
                    msg.push_str("; pm3 runs postgres, mysql, mariadb, valkey, mongodb and sqlite");
                    self.err(child, msg)
                })?;
                db.engine = engine;
                db.version = version.map(str::to_string);
                crate::database::VersionReq::parse(engine, version)
                    .map_err(|e| self.err(child, format!("engine: {e}")))?;
            }
            "file" => db.file = self.optional_path(child)?,
            "data" => db.data = self.optional_path(child)?,
            "image" => {
                let values = self.args(child, &["sha256"])?;
                db.image = match values.as_slice() {
                    [v] if v.is_null() => None,
                    [v] => Some(Image {
                        source: v
                            .as_string()
                            .ok_or_else(|| self.err(child, "image must be a URL or a directory"))?
                            .to_string(),
                        sha256: self.prop_string(child, "sha256")?,
                    }),
                    _ => return Err(self.err(child, "image takes one URL or directory")),
                };
            }
            "build" => {
                if self
                    .entries(child, &[])?
                    .first()
                    .is_some_and(|v| v.is_null())
                {
                    db.build = None;
                    return Ok(());
                }
                let mut b = Build::default();
                let mut source = false;
                for n in self.sub_block(child, BUILD_KEYS, &["patch", "env"], "build")? {
                    match n.name().value() {
                        "source" => {
                            source = true;
                            let v = self.args(n, &["sha256", "ref", "commit"])?;
                            b.source = v
                                .first()
                                .and_then(|v| v.as_string())
                                .ok_or_else(|| {
                                    self.err(
                                        n,
                                        "source is a URL: source \"https://…\" sha256=\"…\"",
                                    )
                                })?
                                .to_string();
                            b.sha256 = self.prop_string(n, "sha256")?;
                            b.git_ref = self.prop_string(n, "ref")?;
                            b.commit = self.prop_string(n, "commit")?;
                        }
                        "patch" => b.patches.push(PathBuf::from(self.string(n)?)),
                        "configure" => b.configure = self.strings(n)?,
                        "cmake-options" => b.cmake_options = self.strings(n)?,
                        "env" => match self.strings(n)?.as_slice() {
                            [k, v] => b.env.push((k.clone(), v.clone())),
                            _ => {
                                return Err(self.err(
                                    n,
                                    "env takes a name and a value: env \"CFLAGS\" \"-O2\"",
                                ));
                            }
                        },
                        "jobs" => b.jobs = Some(self.number(n, self.one(n)?, "jobs")?),
                        _ => {}
                    }
                }
                if !source {
                    return Err(self.err(
                        child,
                        "build needs a source: source \"https://…\" sha256=\"…\"",
                    ));
                }
                db.build = Some(b);
            }
            "extensions" => {
                let values = self.args(child, &[])?;
                db.extensions = match values.as_slice() {
                    [v] if v.is_null() => Vec::new(),
                    _ => self.strings(child)?,
                };
            }
            "extension" => {
                let values = self.args(child, &["from", "sha256", "preload", "build"])?;
                let name = match values.as_slice() {
                    [v] => v.as_string().map(str::to_string),
                    _ => None,
                }
                .ok_or_else(|| {
                    self.err(
                        child,
                        "extension takes a name: extension \"my_ext\" from=\"…\" sha256=\"…\"",
                    )
                })?;
                let x = CustomExtension {
                    name,
                    from: self.prop_string(child, "from")?,
                    sha256: self.prop_string(child, "sha256")?,
                    preload: self.prop_bool(child, "preload")?,
                    build: self.prop_bool(child, "build")?,
                };
                if x.from.is_some() && x.sha256.is_none() {
                    return Err(self.err(child, "extension from=… needs sha256=\"…\""));
                }
                if x.from.is_none() && !x.build {
                    return Err(self.err(child, "extension needs from=\"…\" sha256=\"…\", or build=#true; packaged ones go in 'extensions'"));
                }
                db.custom_extensions.push(x);
            }
            "port" => {
                db.port =
                    match null_or(self.one(child)?) {
                        None => None,
                        Some(v) => Some(self.number::<u16>(child, v, "port").map_err(|_| {
                            self.err(child, "port must be a number from 1 to 65535")
                        })?),
                    };
                if db.port == Some(0) {
                    return Err(self.err(child, "port must be a number from 1 to 65535"));
                }
            }
            "memory" => {
                db.memory = match null_or(self.one(child)?) {
                    None => None,
                    Some(v) => Some(match v.as_string() {
                        Some(t) => {
                            parse_size(t).map_err(|e| self.err(child, format!("memory: {e}")))?
                        }
                        None => return Err(self.err(child, "memory is a size like \"512M\"")),
                    }),
                };
            }
            "databases" | "listen" | "allow" => {
                let values = self.args(child, &[])?;
                let list = match values.as_slice() {
                    [v] if v.is_null() => Vec::new(),
                    [] => return Err(self.err(child, format!("'{key}' needs at least one value"))),
                    _ => self.strings(child)?,
                };
                match key {
                    "databases" => db.databases = list,
                    "listen" => db.listen = list,
                    _ => db.allow = list,
                }
            }
            "password-env" => db.password_env = self.opt_string(child, "\"DB_PASSWORD\"")?,
            "auth" => db.auth = self.boolean(child, self.one(child)?, "auth")?,
            "tls" => {
                let values = self.entries(child, &[])?;
                db.tls = match (values.as_slice(), child.children()) {
                    ([v], None) if v.is_null() => None,
                    ([v], None) if v.as_string() == Some("self-signed") => Some(Tls::SelfSigned),
                    ([], Some(_)) => {
                        let mut cert = None;
                        let mut key = None;
                        for n in self.sub_block(child, TLS_KEYS, &[], "tls")? {
                            let p = PathBuf::from(self.string(n)?);
                            if n.name().value() == "cert" {
                                cert = Some(p);
                            } else {
                                key = Some(p);
                            }
                        }
                        match (cert, key) {
                            (Some(cert), Some(key)) => Some(Tls::Files { cert, key }),
                            _ => {
                                return Err(
                                    self.err(child, "tls { cert \"…\"; key \"…\" } needs both")
                                );
                            }
                        }
                    }
                    _ => {
                        return Err(self.err(
                            child,
                            "tls is \"self-signed\" or { cert \"server.crt\"; key \"server.key\" }",
                        ));
                    }
                };
            }
            "settings" => {
                if self
                    .entries(child, &[])?
                    .first()
                    .is_some_and(|v| v.is_null())
                {
                    db.settings.clear();
                    return Ok(());
                }
                let mut seen = std::collections::HashSet::new();
                for n in self.children(child) {
                    let k = n.name().value().to_string();
                    if !seen.insert(k.clone()) {
                        return Err(self.err(n, format!("'{k}' is given twice in settings")));
                    }
                    let v = self.one(n)?;
                    db.settings.push((k, literal(v)));
                }
            }
            "update" => {
                let values = self.entries(child, &[])?;
                match (values.as_slice(), child.children()) {
                    ([v], None) if v.as_string() == Some("off") => {
                        db.update.mode = Some(UpdateMode::Off);
                    }
                    ([v], None) if v.as_string().is_some() => {
                        db.update.schedule = v.as_string().unwrap_or_default().to_string();
                    }
                    ([], Some(_)) => {
                        for n in self.sub_block(child, UPDATE_KEYS, &[], "update")? {
                            match n.name().value() {
                                "schedule" => db.update.schedule = self.string(n)?,
                                "mode" => {
                                    db.update.mode = Some(
                                        UpdateMode::parse(&self.string(n)?).ok_or_else(|| {
                                            self.err(n, "mode is \"auto\", \"notify\" or \"off\"")
                                        })?,
                                    )
                                }
                                _ => db.update.backup = self.boolean(n, self.one(n)?, "backup")?,
                            }
                        }
                    }
                    _ => {
                        return Err(self.err(
                            child,
                            "update is a schedule (update \"0 4 * * 0\"), \"off\", or a block { schedule …; mode … }",
                        ));
                    }
                }
            }
            "backup" => db.backups.push(self.backup(child)?),
            _ => {}
        }
        Ok(())
    }

    /// `backup "0 3 * * *"`, `backup { ... }` or `backup "NAME" { ... }`.
    fn backup(&self, node: &KdlNode) -> Res<Backup> {
        if !cfg!(feature = "backups") {
            return Err(self.err(
                node,
                "this pm3 is built without backups (cargo feature \"backups\"); install a release build",
            ));
        }
        let values = self.entries(node, &[])?;
        let head = match values.as_slice() {
            [] => None,
            [v] => Some(
                v.as_string()
                    .ok_or_else(|| self.err(node, "backup takes a schedule or a name"))?
                    .to_string(),
            ),
            _ => {
                return Err(self.err(
                    node,
                    "backup takes one value: a schedule, or a name before { … }",
                ));
            }
        };
        let Some(_) = node.children() else {
            return match head {
                Some(schedule) => Ok(Backup::new(schedule)),
                None => Err(self.err(node, "backup needs a schedule: backup \"0 3 * * *\"")),
            };
        };
        let mut b = Backup::new(String::new());
        b.name = head;
        let mut schedule = false;
        for n in self.sub_block(node, BACKUP_KEYS, &["to"], "backup")? {
            match n.name().value() {
                "schedule" => {
                    schedule = true;
                    b.schedule = self.string(n)?;
                }
                "timezone" => b.timezone = Some(self.string(n)?),
                "format" => b.format = Some(self.string(n)?),
                "compress" => {
                    b.compress =
                        Some(Compress::parse(&self.string(n)?).map_err(|e| self.err(n, e))?)
                }
                "keep" => {
                    b.keep = match (self.entries(n, &[])?.as_slice(), n.children()) {
                        ([v], None) => Keep::Count {
                            n: self.number(n, v, "keep")?,
                        },
                        ([], Some(_)) => {
                            let (mut d, mut w, mut m) = (0, 0, 0);
                            for k in
                                self.sub_block(n, &["daily", "weekly", "monthly"], &[], "keep")?
                            {
                                let v: u32 = self.number(k, self.one(k)?, k.name().value())?;
                                match k.name().value() {
                                    "daily" => d = v,
                                    "weekly" => w = v,
                                    _ => m = v,
                                }
                            }
                            Keep::Calendar {
                                daily: d,
                                weekly: w,
                                monthly: m,
                            }
                        }
                        _ => {
                            return Err(self
                                .err(n, "keep is a number, or { daily 7; weekly 4; monthly 6 }"));
                        }
                    }
                }
                "keep-local" => b.keep_local = Some(self.number(n, self.one(n)?, "keep-local")?),
                "to" => {
                    let values = self.args(n, crate::database::TARGET_PROPS)?;
                    let url = match values.as_slice() {
                        [v] => v.as_string().map(str::to_string),
                        _ => None,
                    }
                    .ok_or_else(|| {
                        self.err(n, "to takes one address: to \"s3://bucket/prefix\"")
                    })?;
                    let mut props = std::collections::BTreeMap::new();
                    for p in crate::database::TARGET_PROPS {
                        if let Some(v) = Ctx::property(n, p) {
                            let text = match (v.as_string(), v.as_integer()) {
                                (Some(s), _) => s.to_string(),
                                (None, Some(i)) => i.to_string(),
                                _ => {
                                    return Err(
                                        self.err(n, format!("{p}= must be a string or a number"))
                                    );
                                }
                            };
                            props.insert(p.to_string(), text);
                        }
                    }
                    b.to.push(crate::database::Target { url, props });
                }
                "encrypt-env" => b.encrypt_env = Some(self.string(n)?),
                "verify" => b.verify = Some(self.string(n)?),
                "run" => b.run = Some(self.string(n)?),
                "restore" => b.restore = Some(self.string(n)?),
                "before" => b.before = Some(self.string(n)?),
                "after" => b.after = Some(self.string(n)?),
                "timeout" => b.timeout_ms = Some(self.duration(n, self.one(n)?)?),
                "jobs" => b.jobs = Some(self.number(n, self.one(n)?, "jobs")?),
                _ => {}
            }
        }
        if !schedule {
            return Err(self.err(
                node,
                "the backup block needs a schedule: schedule \"0 3 * * *\"",
            ));
        }
        Ok(b)
    }

    /// `uses "db" "cache"` or `uses "db" env="ANALYTICS_URL"`.
    fn uses(&self, node: &KdlNode, cfg: &mut ProcessConfig) -> Res<()> {
        let values = self.args(node, &["env"])?;
        if let [v] = values.as_slice()
            && v.is_null()
        {
            return Ok(());
        }
        let names: Vec<String> = values
            .iter()
            .map(|v| v.as_string().map(str::to_string))
            .collect::<Option<_>>()
            .ok_or_else(|| self.err(node, "uses names databases: uses \"db\""))?;
        if names.is_empty() {
            return Err(self.err(node, "uses names databases: uses \"db\""));
        }
        let env = self.prop_string(node, "env")?;
        if env.is_some() && names.len() > 1 {
            return Err(self.err(
                node,
                "env= names the variable of one database: uses \"db\" env=\"ANALYTICS_URL\"",
            ));
        }
        for name in names {
            if cfg.uses.iter().any(|u| u.name == name) {
                return Err(self.err(node, format!("uses \"{name}\" is given twice")));
            }
            cfg.uses.push(Uses {
                name,
                env: env.clone(),
            });
        }
        Ok(())
    }
}

fn job(cfg: &mut ProcessConfig) -> &mut JobSettings {
    cfg.job
        .get_or_insert_with(|| JobSettings::new(String::new()))
}

fn parse_status_range(text: &str) -> Option<(u16, u16)> {
    let (a, b) = text.split_once('-').unwrap_or((text, text));
    let a: u16 = a.trim().parse().ok()?;
    let b: u16 = b.trim().parse().ok()?;
    (100..=599).contains(&a).then_some(())?;
    (a..=599).contains(&b).then_some((a, b))
}

/// Whether a saved file spells a setting the way pm3 0.3 to 0.6.1 did
/// (`exec`, `args`, `kill-timeout-ms`, `max-log-size-mb`): such a file was
/// written by an older pm3, not edited by hand.
pub fn old_spellings(text: &str) -> bool {
    const OLD: [&str; 4] = ["exec", "args", "kill-timeout-ms", "max-log-size-mb"];
    kdl::KdlDocument::parse(text).is_ok_and(|doc| {
        doc.nodes().iter().any(|node| {
            node.entry("format").is_some()
                || node.children().is_some_and(|c| {
                    c.nodes()
                        .iter()
                        .any(|child| OLD.contains(&child.name().value()))
                })
        })
    })
}

/// A saved definition `NAME.kdl`: one entity block named like the file.
pub fn read_saved(text: &str, file_stem: &str) -> Result<ProcessConfig, String> {
    let doc = parse_document(text).map_err(|e| e.to_string())?;
    let ctx = Ctx { text };
    let node = match doc.nodes() {
        [node] => node,
        [] => return Err("no process, job or cluster in the file".into()),
        nodes => {
            return Err(format!(
                "{} blocks; a saved definition holds one",
                nodes.len()
            ));
        }
    };
    let (kind, name, id) = ctx
        .entity_head(node, Mode::Saved)
        .map_err(|e| e.to_string())?;
    let mut problems = Vec::new();
    let mut block = ctx.entity(node, kind, name, Mode::Saved, &mut problems);
    block.cfg.id = id;
    if problems.is_empty() {
        problems = ctx.invalid(node, &block);
    }
    if let Some(first) = problems.into_iter().min_by_key(|p| p.line) {
        return Err(first.to_string());
    }
    if block.cfg.proc_name != file_stem {
        return Err(format!(
            "the {kind} is named '{}' but the file is {file_stem}.kdl; each lives in its own file named after it (rename the file to {}.kdl or the {kind} to \"{file_stem}\")",
            block.cfg.proc_name, block.cfg.proc_name
        ));
    }
    Ok(block.cfg)
}

fn bool_lit(b: bool) -> String {
    if b { "#true" } else { "#false" }.to_string()
}

fn opt<T>(v: &Option<T>, f: impl Fn(&T) -> String) -> String {
    v.as_ref().map_or("#null".to_string(), f)
}

/// A setting's value as written in a block.
fn health_value(h: &Health, full: bool) -> String {
    let mut out = quote(&h.spec());
    let base = Health::new(h.check.clone());
    let mut parts = Vec::new();
    let dur = |ms: u64| quote(&format_duration_ms(ms));
    for (key, value, default) in [
        ("interval", dur(h.interval_ms), dur(base.interval_ms)),
        ("timeout", dur(h.timeout_ms), dur(base.timeout_ms)),
        ("retries", h.retries.to_string(), base.retries.to_string()),
        ("passes", h.passes.to_string(), base.passes.to_string()),
        (
            "start-period",
            dur(h.start_period_ms),
            dur(base.start_period_ms),
        ),
        (
            "start-interval",
            dur(h.start_interval_ms),
            dur(base.start_interval_ms),
        ),
        ("method", quote(&h.method), quote(&base.method)),
        (
            "expect-status",
            quote(&status_text(h.expect_status)),
            quote(&status_text(base.expect_status)),
        ),
        (
            "body-regex",
            opt(&h.body_regex, |s| quote(s)),
            "#null".into(),
        ),
        (
            "max-response",
            opt(&h.max_response_ms, |ms| dur(*ms)),
            "#null".into(),
        ),
        (
            "on-unhealthy",
            quote(if h.restart_unhealthy {
                "restart"
            } else {
                "none"
            }),
            quote("restart"),
        ),
    ] {
        if full || value != default {
            parts.push(format!("{key} {value}"));
        }
    }
    if !h.headers.is_empty() {
        let headers: Vec<String> = h
            .headers
            .iter()
            .map(|(k, v)| format!("{} {}", quote(k), quote(v)))
            .collect();
        parts.push(format!("headers {{ {} }}", headers.join("; ")));
    }
    if !parts.is_empty() {
        out.push_str(&format!(" {{ {} }}", parts.join("; ")));
    }
    out
}

fn status_text((a, b): (u16, u16)) -> String {
    if a == b {
        a.to_string()
    } else {
        format!("{a}-{b}")
    }
}

/// Every setting of an entity as the saved state writes it, in file order.
/// `pm3 apply` and `pm3 up` compare entities with it.
pub fn lines(cfg: &ProcessConfig) -> Vec<(&'static str, String)> {
    lines_in(cfg, true)
}

fn lines_in(cfg: &ProcessConfig, full: bool) -> Vec<(&'static str, String)> {
    let dur = |ms: u64| quote(&format_duration_ms(ms));
    // Two or more values are the exact argv; one alone is split like a
    // shell would, so a lone program is written in shell quoting.
    let program = cfg.exec_name.to_string_lossy();
    let mut run = if cfg.exec_args.is_empty() {
        vec![quote(&crate::words::quote(&program))]
    } else {
        vec![quote(&program)]
    };
    run.extend(cfg.exec_args.iter().map(|a| quote(a)));
    let mut out = if cfg.kind == Kind::Database {
        vec![("active", bool_lit(cfg.active))]
    } else {
        vec![
            ("run", run.join(" ")),
            ("cwd", path_str(&cfg.exec_dir)),
            ("active", bool_lit(cfg.active)),
        ]
    };
    match cfg.kind {
        Kind::Database => {
            if let Some(db) = &cfg.database {
                out.extend(db.lines());
            }
        }
        Kind::Process | Kind::Cluster => {
            if cfg.kind == Kind::Cluster {
                out.push(("instances", cfg.instances.to_string()));
            }
            out.push(("port", opt(&cfg.port, u16::to_string)));
            out.push(("health", opt(&cfg.health, |h| health_value(h, full))));
            out.push((
                "restart",
                quote(if cfg.restart.autorestart {
                    "always"
                } else {
                    "never"
                }),
            ));
            out.push(("max-restarts", cfg.restart.max_restarts.to_string()));
            out.push(("min-uptime", dur(cfg.restart.min_uptime_ms)));
            out.push(("restart-delay", dur(cfg.restart.delay_ms)));
            out.push(("cron", opt(&cfg.cron, |c| quote(c))));
        }
        Kind::Job => {
            let job = cfg
                .job
                .clone()
                .unwrap_or_else(|| JobSettings::new(String::new()));
            out.push(("schedule", quote(&job.schedule)));
            out.push(("timezone", opt(&job.timezone, |t| quote(t))));
            out.push(("timeout", opt(&job.timeout_ms, |ms| dur(*ms))));
            out.push(("retries", job.retries.to_string()));
            out.push(("retry-delay", dur(job.retry_delay_ms)));
            out.push(("concurrency", quote(job.concurrency.as_str())));
            out.push(("catch-up", bool_lit(job.catch_up)));
            out.push(("keep-runs", job.keep_runs.to_string()));
            out.push((
                "on",
                if job.on_up {
                    quote("up")
                } else {
                    "#null".into()
                },
            ));
        }
    }
    if cfg.kind != Kind::Database {
        if cfg.uses.is_empty() {
            out.push(("uses", "#null".into()));
        }
        for u in &cfg.uses {
            out.push((
                "uses",
                match &u.env {
                    Some(env) => format!("{} env={}", quote(&u.name), quote(env)),
                    None => quote(&u.name),
                },
            ));
        }
    }
    out.push(("kill-timeout", dur(cfg.kill_timeout_ms)));
    if cfg.kind == Kind::Database {
        out.push(("max-log-size", quote(&format_size(cfg.max_log_bytes()))));
        out.push(("log-timestamps", bool_lit(cfg.log_timestamps)));
        out.push(("log-dir", opt(&cfg.log_dir, |p| path_str(p))));
        out.push(("depends-on", list_or_null(&cfg.depends_on)));
        push_alerts(&mut out, cfg);
        push_metrics(&mut out, cfg);
        out.push(("project", opt(&cfg.project, |p| quote(p))));
        out.push(("infra-file", opt(&cfg.infra_file, |p| path_str(p))));
        return out;
    }
    out.push((
        "stop-exit-codes",
        if cfg.stop_exit_codes.is_empty() {
            "#null".into()
        } else {
            cfg.stop_exit_codes
                .iter()
                .map(i32::to_string)
                .collect::<Vec<_>>()
                .join(" ")
        },
    ));
    out.push((
        "max-memory",
        opt(&cfg.max_memory, |b| quote(&format_size(*b))),
    ));
    out.push(("max-log-size", quote(&format_size(cfg.max_log_bytes()))));
    out.push(("log-timestamps", bool_lit(cfg.log_timestamps)));
    out.push(("log-dir", opt(&cfg.log_dir, |p| path_str(p))));
    out.push(("env-file", opt(&cfg.env_file, |p| path_str(p))));
    out.push((
        "depends-on",
        if cfg.depends_on.is_empty() {
            "#null".into()
        } else {
            cfg.depends_on
                .iter()
                .map(|d| quote(d))
                .collect::<Vec<_>>()
                .join(" ")
        },
    ));
    push_alerts(&mut out, cfg);
    push_metrics(&mut out, cfg);
    out.push(("project", opt(&cfg.project, |p| quote(p))));
    out.push(("infra-file", opt(&cfg.infra_file, |p| path_str(p))));
    out
}

/// `metrics { tier "1s" keep="365d" }`, on one line.
fn push_metrics(out: &mut Vec<(&'static str, String)>, cfg: &ProcessConfig) {
    if let Some(t) = &cfg.metrics {
        out.push(("metrics", crate::watch::render_entity_metrics(t)));
    }
}

/// `alerts { memory "900M" for="5m"; restarts 5 in="10m" }`, on one line.
fn push_alerts(out: &mut Vec<(&'static str, String)>, cfg: &ProcessConfig) {
    if let Some(r) = &cfg.alerts {
        let block = r.render("");
        let inner: Vec<&str> = block
            .lines()
            .map(str::trim)
            .filter(|l| !l.starts_with("alerts") && *l != "}")
            .collect();
        out.push(("alerts", format!("{{ {} }}", inner.join("; "))));
    }
}

fn list_or_null(v: &[String]) -> String {
    if v.is_empty() {
        "#null".into()
    } else {
        v.iter().map(|d| quote(d)).collect::<Vec<_>>().join(" ")
    }
}

/// An entity of `kind` with nothing but the defaults.
pub fn default_of(kind: Kind) -> ProcessConfig {
    let mut cfg = ProcessConfig::new(String::new(), PathBuf::new(), PathBuf::new(), Vec::new());
    cfg.kind = kind;
    if kind == Kind::Database {
        cfg.database = Some(DbSettings::new(Engine::Postgres));
    }
    if kind == Kind::Job {
        cfg.restart.autorestart = false;
        cfg.job = Some(JobSettings::new(String::new()));
    }
    cfg
}

/// The default value of one setting as [`lines`] writes it, if it has one.
pub fn default_value(kind: Kind, setting: &str) -> Option<String> {
    lines(&default_of(kind))
        .into_iter()
        .find(|(k, _)| *k == setting)
        .map(|(_, v)| v)
        .filter(|_| !matches!(setting, "run" | "cwd" | "schedule" | "engine"))
}

/// The whole saved file of an entity: every setting spelled out.
pub fn to_saved(cfg: &ProcessConfig) -> String {
    let mut out = String::new();
    match &cfg.infra_file {
        None => out.push_str(&format!(
            "// pm3 {} definition. Edit it, then run `pm3 revive`.\n",
            cfg.kind
        )),
        Some(file) => out.push_str(&format!(
            "// Written by `pm3 up`; edit the project file, not this one: {}\n",
            path_str(file)
        )),
    }
    out.push_str(&format!(
        "// Environment variables: ~/.pm3/processes/{}/.env\n",
        cfg.proc_name
    ));
    out.push_str(&format!("{} {}", cfg.kind, quote(&cfg.proc_name)));
    if let Some(id) = cfg.id {
        out.push_str(&format!(" id={id}"));
    }
    out.push_str(" {\n");
    for (key, value) in lines(cfg) {
        out.push_str(&format!("    {key} {value}\n"));
    }
    out.push_str("}\n");
    out
}

/// One block of a project file with only what differs from the defaults.
/// Paths are written as they are: make them relative first. `run` is one
/// string, split again like a shell would.
pub fn to_project_block(cfg: &ProcessConfig) -> String {
    project_block(cfg, false)
}

/// [`to_project_block`] with every setting, defaults included
/// (`pm3 export --full`).
pub fn to_project_block_full(cfg: &ProcessConfig) -> String {
    project_block(cfg, true)
}

fn project_block(cfg: &ProcessConfig, full: bool) -> String {
    let mut base = default_of(cfg.kind);
    if let (Some(d), Some(db)) = (&mut base.database, &cfg.database) {
        // Defaults of its own engine.
        *d = DbSettings::new(db.engine);
        base.kill_timeout_ms = db.engine.default_kill_timeout_ms();
    }
    let defaults: HashMap<&str, String> = lines_in(&base, false).into_iter().collect();
    let mut out = format!("{} {} {{\n", cfg.kind, quote(&cfg.proc_name));
    if cfg.kind != Kind::Database {
        let mut words = vec![cfg.exec_name.to_string_lossy().into_owned()];
        words.extend(cfg.exec_args.iter().cloned());
        out.push_str(&format!("    run {}\n", quote(&crate::words::join(&words))));
    }
    for (key, value) in lines_in(cfg, false) {
        match key {
            "run" | "project" | "infra-file" => continue,
            "engine" => {}
            "cwd"
                if cfg.exec_dir.as_os_str().is_empty()
                    || cfg.exec_dir == std::path::Path::new(".") =>
            {
                continue;
            }
            "schedule" => {}
            _ if !full && defaults.get(key) == Some(&value) => continue,
            _ => {}
        }
        out.push_str(&format!("    {key} {value}\n"));
    }
    out.push_str("}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::HealthCheck;

    #[test]
    fn old_spellings_tell_an_older_file_from_a_hand_edited_one() {
        assert!(old_spellings(
            "process \"a\" {\n    exec \"/bin/true\"\n}\n"
        ));
        assert!(old_spellings(
            "process \"a\" {\n    run \"/bin/true\"\n    kill-timeout-ms 5000\n}\n"
        ));
        assert!(old_spellings(
            "process \"a\" format=4 {\n    run \"/bin/true\"\n}\n"
        ));
        // An edited current file: a comment and a setting left out.
        assert!(!old_spellings(
            "// mine\nprocess \"a\" {\n    run \"/bin/true\"\n}\n"
        ));
    }

    fn abs(p: &str) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(format!("C:\\{p}"))
        } else {
            PathBuf::from(format!("/{p}"))
        }
    }

    #[test]
    fn saved_files_round_trip_every_kind() {
        let mut cfg = ProcessConfig::new(
            "api".into(),
            abs("srv dir"),
            abs("bin/node"),
            vec!["a b".into(), "".into(), "it's \"q\"".into()],
        );
        cfg.id = Some(3);
        cfg.port = Some(3000);
        cfg.health = Some(Health::new(HealthCheck::Http {
            url: "http://127.0.0.1:{port}/health".into(),
        }));
        cfg.project = Some("shop".into());
        cfg.infra_file = Some(abs("srv/infra.pm3.kdl"));
        cfg.depends_on = vec!["db".into()];
        cfg.kill_timeout_ms = 1500;
        let text = to_saved(&cfg);
        let mut back = read_saved(&text, "api").unwrap();
        back.max_log_size = cfg.max_log_size;
        assert_eq!(back, cfg, "{text}");

        let mut web = cfg.clone();
        web.proc_name = "web".into();
        web.kind = Kind::Cluster;
        web.instances = 4;
        let text = to_saved(&web);
        assert!(text.starts_with("// Written by"), "{text}");
        assert!(text.contains("cluster \"web\" id=3 {"), "{text}");
        assert_eq!(read_saved(&text, "web").unwrap().instances, 4);

        let mut job = default_of(Kind::Job);
        job.proc_name = "backup".into();
        job.exec_name = abs("bin/backup");
        job.exec_dir = abs("srv");
        job.job.as_mut().unwrap().schedule = "0 3 * * *".into();
        job.job.as_mut().unwrap().timeout_ms = Some(60_000);
        let text = to_saved(&job);
        assert!(!text.contains("restart"), "{text}");
        let mut back = read_saved(&text, "backup").unwrap();
        back.max_log_size = None;
        assert_eq!(back, job, "{text}");
    }

    fn block(text: &str) -> Result<ProcessConfig, Vec<String>> {
        let doc = parse_document(text).map_err(|e| vec![e.to_string()])?;
        let ctx = Ctx { text };
        let node = &doc.nodes()[0];
        let (kind, name, _) = ctx
            .entity_head(node, Mode::Project)
            .map_err(|e| vec![e.to_string()])?;
        let mut problems = Vec::new();
        let b = ctx.entity(node, kind, name, Mode::Project, &mut problems);
        if problems.is_empty() {
            problems = ctx.invalid(node, &b);
            problems.retain(|p| !p.message.contains("must be an absolute path"));
        }
        if problems.is_empty() {
            Ok(b.cfg)
        } else {
            Err(problems.iter().map(ToString::to_string).collect())
        }
    }

    #[test]
    fn minimal_blocks_take_defaults() {
        let cfg = block("process \"api\" {\n    run \"node server.js --port 3000\"\n}").unwrap();
        assert_eq!(cfg.exec_name, PathBuf::from("node"));
        assert_eq!(cfg.exec_args, ["server.js", "--port", "3000"]);
        assert_eq!(cfg.kill_timeout_ms, crate::config::DEFAULT_KILL_TIMEOUT_MS);
        assert!(cfg.active && cfg.restart.autorestart);
        let exact = block("process \"api\" { run \"node\" \"a b.js\"; }").unwrap();
        assert_eq!(exact.exec_args, ["a b.js"]);
        let job =
            block("job \"b\" {\n run \"./b.sh\"\n schedule \"0 3 * * *\"\n timeout \"1h\"\n}")
                .unwrap();
        assert_eq!(job.kind, Kind::Job);
        assert!(!job.restart.autorestart);
        assert_eq!(job.job.as_ref().unwrap().timeout_ms, Some(3_600_000));
        let web = block("cluster \"web\" {\n run \"node web.js\"\n instances 4\n port 3000\n health \"http://127.0.0.1:{port}/health\" { interval \"5s\"; retries 2 }\n}").unwrap();
        assert_eq!((web.instances, web.port), (4, Some(3000)));
        let h = web.health.unwrap();
        assert_eq!((h.interval_ms, h.retries, h.timeout_ms), (5000, 2, 3000));
        // Old spellings are still read.
        let old = block("process \"a\" {\n exec \"node\"\n args \"x\"\n kill-timeout-ms 3000\n max-log-size-mb 2\n restart autorestart=#false max-restarts=3 min-uptime-ms=10 delay-ms=0\n}").unwrap();
        assert_eq!(
            (
                old.kill_timeout_ms,
                old.max_log_size,
                old.restart.max_restarts
            ),
            (3000, Some(2), 3)
        );
        assert!(!old.restart.autorestart);
    }

    #[test]
    fn mistakes_are_errors_with_lines_and_hints() {
        for (text, want) in [
            (
                "process \"a\" {\n run \"x\"\n kill-timout \"5s\"\n}",
                "line 3: unknown setting 'kill-timout' (did you mean 'kill-timeout'?)",
            ),
            (
                "process \"a\" {\n run \"x\"\n run \"y\"\n}",
                "line 3: 'run' is given twice",
            ),
            (
                "process \"a\" {\n run \"x\"\n kill-timeout \"5s\"\n kill-timeout-ms 5\n}",
                "line 4: 'kill-timeout-ms' and 'kill-timeout' say the same",
            ),
            (
                "process \"a\" {\n run \"x\"\n kill-timeout 5\n}",
                "line 3: kill-timeout needs a unit",
            ),
            (
                "process \"a\" {\n run \"x\"\n instances 4\n}",
                "line 3: 'instances' is for a cluster",
            ),
            (
                "process \"a\" {\n run \"x\"\n schedule \"0 3 * * *\"\n}",
                "line 3: 'schedule' makes it a job",
            ),
            (
                "job \"a\" {\n run \"x\"\n}",
                "line 1: job \"a\" needs a schedule",
            ),
            (
                "job \"a\" {\n run \"x\"\n schedule \"0 3 * * *\"\n cron \"0 3 * * *\"\n}",
                "line 4: a job runs on 'schedule'",
            ),
            (
                "process \"a\" {\n cwd \".\"\n}",
                "line 1: process \"a\" needs a command",
            ),
            (
                "process \"a\" {\n run \"x | y\"\n}",
                "line 2: run: '|' is shell syntax",
            ),
            (
                "process \"a\" {\n run \"x\"\n active \"yes\"\n}",
                "line 3: active must be #true or #false",
            ),
            ("process \"a\" id=3 {\n run \"x\"\n}", "line 1: remove id="),
            (
                "process \"a\" format=4 {\n run \"x\"\n}",
                "line 1: 'process' has no property 'format'",
            ),
            (
                "prcess \"a\" {\n run \"x\"\n}",
                "line 1: unknown block 'prcess' (did you mean 'process'?)",
            ),
            (
                "cluster \"w\" {\n run \"x\"\n health \"http://127.0.0.1:{port}/\"\n}",
                "line 3: health: \"http://127.0.0.1:{port}/\" uses {port}",
            ),
            (
                "cluster \"w\" {\n run \"x\"\n port 65535\n instances 2\n}",
                "port: 65535 + 2 instances",
            ),
            (
                "process \"a\" {\n run \"x\"\n health \"https://x/\"\n}",
                "line 3: health: https health checks are not supported",
            ),
            (
                "process \"a\" {\n run \"x\"\n infra-file \"/x\"\n}",
                "line 3: 'infra-file' is pm3's own record",
            ),
        ] {
            let err = block(text).unwrap_err();
            assert!(
                err.iter().any(|e| e.contains(want)),
                "{text}\n{err:?}\nwant {want}"
            );
        }
    }

    #[test]
    fn project_blocks_write_only_what_differs() {
        let mut cfg = block("process \"api\" {\n run \"node server.js\"\n}").unwrap();
        cfg.exec_dir = ".".into();
        assert_eq!(
            to_project_block(&cfg),
            "process \"api\" {\n    run \"node server.js\"\n}\n"
        );
        cfg.kill_timeout_ms = 30_000;
        cfg.env_file = Some("./.env".into());
        cfg.exec_args = vec!["a b.js".into()];
        let text = to_project_block(&cfg);
        assert_eq!(
            text,
            "process \"api\" {\n    run \"node 'a b.js'\"\n    kill-timeout \"30s\"\n    env-file \"./.env\"\n}\n"
        );
        assert_eq!(block(&text).unwrap().exec_args, ["a b.js"]);
        assert_eq!(
            default_value(Kind::Process, "kill-timeout").as_deref(),
            Some("\"5s\"")
        );
        assert_eq!(default_value(Kind::Job, "keep-runs").as_deref(), Some("50"));
    }

    #[test]
    fn database_blocks_read_write_and_round_trip() {
        let text = r#"database "db" {
    engine "postgres 18"
    extensions "pgvector" "postgis"
    extension "my_ext" from="https://example.com/x.tar.gz" sha256="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" preload=#true
    memory "512M"
    databases "shop" "analytics"
    listen "0.0.0.0"
    auth #false
    settings {
        max_connections 200
        work_mem "16MB"
    }
    update { mode "notify"; }
    backup "0 3 * * *"
    backup "hourly" {
        schedule "0 * * * *"
        keep { daily 7; weekly 4; monthly 6; }
        to "s3://bucket/db" endpoint="https://s3.example.com" region="auto"
    }
}"#;
        let cfg = block(text).unwrap();
        assert_eq!(cfg.kind, Kind::Database);
        let db = cfg.database.clone().unwrap();
        assert_eq!(db.engine, Engine::Postgres);
        assert_eq!(db.version.as_deref(), Some("18"));
        assert_eq!(db.memory, Some(512 << 20));
        assert!(!db.auth);
        assert_eq!(db.settings[0], ("max_connections".into(), "200".into()));
        assert_eq!(db.backups.len(), 2);
        assert_eq!(db.backups[1].label(), "backup:hourly");
        assert_eq!(db.update_mode(), crate::database::UpdateMode::Notify);
        assert_eq!(cfg.kill_timeout_ms, 300_000);
        // Outside without tls or a password: a warning, not an error.
        assert_eq!(db.warnings().len(), 2);

        let mut saved = cfg.clone();
        saved.project = Some("shop".into());
        saved.exec_dir = abs("srv");
        let text = to_saved(&saved);
        let back = read_saved(&text, "db").unwrap();
        assert_eq!(back.database, saved.database, "{text}");

        let short = to_project_block(&cfg);
        assert!(
            short.starts_with("database \"db\" {\n    engine \"postgres 18\"\n"),
            "{short}"
        );
        assert!(
            !short.contains("run ") && !short.contains("kill-timeout"),
            "{short}"
        );
        assert_eq!(block(&short).unwrap().database, cfg.database, "{short}");

        let cache = block("database \"cache\" {\n    engine \"valkey\"\n}").unwrap();
        assert_eq!(cache.listen_port(), Some(6379));
        assert_eq!(cache.kill_timeout_ms, 120_000);
    }

    #[test]
    fn database_mistakes_are_errors() {
        let err = |t: &str| block(t).unwrap_err().join("\n");
        for (text, want) in [
            ("database \"db\" {\n    port 5432\n}", "needs an engine"),
            (
                "database \"db\" {\n    engine \"postgress 18\"\n}",
                "did you mean 'postgres'",
            ),
            ("database \"db\" {\n    engine \"mysql 8\"\n}", "8.0 or 8.4"),
            (
                "database \"db\" {\n    engine \"postgres\"\n    run \"x\"\n}",
                "runs its engine",
            ),
            (
                "database \"db\" {\n    engine \"postgres\"\n    health \"tcp\"\n}",
                "checks a database itself",
            ),
            (
                "database \"db\" {\n    engine \"postgres\"\n    settings { listen_addresses \"*\"; }\n}",
                "'listen_addresses' is not set here",
            ),
            (
                "database \"db\" {\n    engine \"postgres\"\n    tls \"self-signed\"\n}",
                "goes with 'listen'",
            ),
            (
                "database \"c\" {\n    engine \"valkey\"\n    listen \"0.0.0.0\"\n    allow \"10.0.0.0/8\"\n}",
                "no filter by address",
            ),
            (
                "database \"db\" {\n    engine \"postgres\"\n    backup { keep 3; }\n}",
                "needs a schedule",
            ),
            (
                "database \"db\" {\n    engine \"postgres\"\n    backup \"0 3 * * *\" { schedule \"x\"; }\n}",
                "schedule",
            ),
            (
                "database \"l\" {\n    engine \"sqlite\"\n}",
                "needs its file",
            ),
            (
                "process \"api\" {\n    run \"x\"\n    engine \"postgres\"\n}",
                "is a database setting",
            ),
            (
                "job \"m\" {\n    run \"x\"\n    on \"down\"\n}",
                "a job runs on \"up\"",
            ),
            (
                "process \"api\" {\n    run \"x\"\n    uses \"a\" \"b\" env=\"X\"\n}",
                "names the variable of one",
            ),
        ] {
            let e = err(text);
            assert!(e.contains(want), "{want}: {e}");
        }
        let job =
            block("job \"migrate\" {\n    run \"./migrate\"\n    on \"up\"\n    uses \"db\"\n}")
                .unwrap();
        assert!(job.job.as_ref().unwrap().on_up);
        assert_eq!(job.uses[0].name, "db");
        assert_eq!(job.dependencies(), ["db"]);
    }
}
