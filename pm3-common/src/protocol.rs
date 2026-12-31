//! Wire protocol v4 between `pm3` and `pm3-daemon`.
//!
//! Each request is one line `ENC <token>\n`, where the token is a JSON
//! [`Request`] encrypted with [`AAD_REQUEST`]. Replies are lines encrypted with
//! [`AAD_REPLY`] (bodies: `OK ...`, `ERR <ErrorReport JSON>`, `LOG ...`).
//! Separate AADs mean a captured reply can never be replayed as a request.
//!
//! v4 (pm3 0.7): jobs and clusters (`ProcessConfig` has new fields),
//! targets like `@project`, `project/name` and `web:2`, and `up`, `down`,
//! `scale`, `reload` and `job` commands.
//!
//! v3 (pm3 0.4): errors are [`ErrorReport`]s, `start`/`stop`/`restart`/
//! `delete`/`flush` reply with a [`BatchReply`], and `logs` can stop after
//! the past lines (`follow: false`).
//!
//! Log lines are `LOG <id> <stream>[@<unix_ms>] <text>`: live output carries
//! the time the daemon read it and holds only whole lines (a line that stays
//! unfinished is sent after a short pause, a very long one in pieces); past
//! lines from the log files have no time. See [`parse_log_line`].

use crate::config::ProcessConfig;
use crate::crypto::{DecryptError, decrypt_wire_line, encrypt_reply_to_token};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub const PROTOCOL_VERSION: u8 = 6;
pub const AAD_REQUEST: &[u8] = b"pm3:v4:c2s";
pub const AAD_REPLY: &[u8] = b"pm3:v4:s2c";
/// Requests of older CLIs (0.4-0.6, 0.2/0.3 and 0.1), recognised only to tell them to update.
pub const OLDER_REQUEST_AADS: &[&[u8]] = &[b"pm3:v3:c2s", b"pm3:v2:c2s", b"pm3:tcp:v1"];
/// Reply AAD matching each of [`OLDER_REQUEST_AADS`].
pub const OLDER_REPLY_AADS: &[&[u8]] = &[b"pm3:v3:s2c", b"pm3:v2:s2c", b"pm3:tcp:v1"];
/// Requests older (or further in the future) than this are rejected.
pub const MAX_CLOCK_SKEW_SECS: u64 = 30;
/// Longest request line the daemon reads; a `start` config is far smaller.
pub const MAX_REQUEST_BYTES: usize = 1024 * 1024;
/// Most past lines `logs` sends per stream; larger requests are capped.
pub const MAX_LOG_LINES: u64 = 10_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub v: u8,
    /// Random per-request id, used for replay detection.
    pub id: String,
    /// Unix seconds when the request was made.
    pub ts: u64,
    pub cmd: Command,
}

// One request per connection: the size of the biggest variant does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Command {
    Ping,
    Start {
        config: ProcessConfig,
    },
    Stop {
        targets: Vec<String>,
    },
    Restart {
        targets: Vec<String>,
    },
    Delete {
        targets: Vec<String>,
    },
    Flush {
        targets: Vec<String>,
    },
    /// Count restarts from zero again (pm3 0.6); the processes keep running
    /// or stay stopped.
    Reset {
        targets: Vec<String>,
    },
    List,
    ListPrograms,
    Logs {
        targets: Vec<String>,
        lines: u64,
        /// After the past lines, keep sending live output (`pm3 logs`
        /// without `--nostream`).
        #[serde(default = "yes")]
        follow: bool,
    },
    /// Points of one copy's history (`id`), or of the server's (`None`), in
    /// `[since, until]` (until: now) at about `step` seconds each:
    /// `<count> <step>`, then `<ts> <cpu_avg> <mem_avg> <cpu_max> <mem_max> <n>`
    /// a line (CPU percent x 10, memory KiB, n one-second samples).
    Metrics {
        id: Option<u64>,
        since: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<i64>,
        #[serde(default)]
        step: u32,
    },
    /// The server now: `OK <ServerSnapshot>`.
    Server,
    /// One process in detail: `OK <json>` (see the daemon's `describe`).
    Describe {
        target: String,
    },
    Dump,
    Revive,
    /// Make the entities of one project file match it: `OK <ApplyReply>`.
    Apply(ApplyRequest),
    /// Stop a project, dependents first: `OK <BatchReply>`.
    Down {
        project: String,
        /// Also forget its entities and the project.
        delete: bool,
    },
    /// Change the number of instances of a cluster: `OK <BatchReply>`.
    Scale {
        target: String,
        /// `6`, `+2` or `-1`.
        count: String,
    },
    /// Restart one instance at a time, each waiting for the one before to be
    /// healthy (or up for min-uptime): `OK <BatchReply>`.
    Reload {
        targets: Vec<String>,
    },
    /// Jobs: run now, stop the run, or show the history.
    Job {
        action: JobAction,
        target: String,
    },
    /// Databases: the address, a shell, a new password, trust a build.
    Db {
        action: DbAction,
        target: String,
        /// `url`: with the password.
        #[serde(default)]
        reveal: bool,
        /// The backup block or backup id.
        #[serde(default)]
        arg: Option<String>,
        /// `restore --from`: a `to` of the backup's block (its URL, or s3,
        /// ssh, dsync, a path).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
    },
    /// A message to every alert channel of `pm3.kdl` now: `OK <json>`.
    NotifyTest,
    /// The engine store: list, remove unused builds, reinstall changed ones.
    Engines {
        action: EnginesAction,
        #[serde(default)]
        target: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EnginesAction {
    Ls,
    Gc,
    Repair,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DbAction {
    Url,
    Shell,
    Rotate,
    Trust,
    /// A backup now (`arg`: the block).
    Backup,
    /// The backups made.
    Backups,
    /// `arg`: the backup id, or none for the newest.
    Restore,
    /// The end of `backup.log` of a block (`arg`; none: the first block).
    BackupLog,
    /// Data from elsewhere: `from` is a URL or `file:PATH`; `arg` the
    /// database inside (none: the first).
    Import,
    /// A newer release of the engine's major version: say (`arg` none) or
    /// install it (`arg` "now").
    Update,
    /// Another major version: `arg` `to:18` (`to:18:yes` without backups),
    /// or `finish` to drop the data kept from before.
    Upgrade,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JobAction {
    Run,
    Cancel,
    History,
}

fn yes() -> bool {
    true
}

/// A failure explained: what went wrong, the facts that matter, and what to
/// do about it. Sent as `ERR <json>`; shown by the CLI as a block.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ErrorReport {
    /// One line: what failed ("cannot start api").
    pub message: String,
    /// Facts, in order: ("executable", "/usr/bin/nod"), ("cause", "...").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<(String, String)>,
    /// What to do next, one suggestion per entry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hints: Vec<String>,
}

impl ErrorReport {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
        }
    }

    pub fn detail(mut self, key: impl Into<String>, value: impl std::fmt::Display) -> Self {
        self.details.push((key.into(), value.to_string()));
        self
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hints.push(hint.into());
        self
    }

    /// The body of an `ERR` reply.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| self.message.clone())
    }

    /// Reads an `ERR` body: a JSON report, or plain text from an older daemon.
    pub fn from_reply(body: &str) -> Self {
        let body = body.trim();
        if body.starts_with('{')
            && let Ok(report) = serde_json::from_str(body)
        {
            return report;
        }
        Self::new(body)
    }
}

impl std::fmt::Display for ErrorReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)?;
        for (k, v) in &self.details {
            write!(f, "; {k}: {v}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ErrorReport {}

/// The outcome for one target of a batch command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TargetOutcome {
    /// What the user asked for (name, id or `all`).
    pub target: String,
    #[serde(default)]
    pub id: Option<u64>,
    #[serde(default)]
    pub name: Option<String>,
    /// Milliseconds the action took.
    #[serde(default)]
    pub ms: u64,
    /// Extra information on success ("was stopped; started again").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Set when this target failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorReport>,
}

impl TargetOutcome {
    pub fn ok(&self) -> bool {
        self.error.is_none()
    }
}

/// Reply of `start`, `stop`, `restart`, `delete` and `flush`: `OK <json>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchReply {
    /// Past tense of the action: "started", "stopped", ...
    pub action: String,
    pub results: Vec<TargetOutcome>,
}

/// `pm3 up` and `pm3 apply`: a whole project file, already checked and
/// with absolute paths.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApplyRequest {
    /// The project: with the file, the owner of its entities.
    pub project: String,
    /// Canonical path of the file.
    pub infra_file: PathBuf,
    /// Every process in it; `env` holds the variables of its env file.
    pub processes: Vec<ProcessConfig>,
    /// Delete this file's processes that are no longer in it.
    pub prune: bool,
    /// Take over processes of the same names that were started by hand or
    /// belong to another file, instead of refusing.
    pub adopt: bool,
    /// Also restart running processes whose definition did not change.
    pub restart: bool,
    /// Only make the plan.
    pub dry_run: bool,
}

/// What `apply` does (or would do) with one process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlanChange {
    /// `+` In the file, not in pm3 yet.
    Create,
    /// `~` Differs from the file.
    Update,
    /// `=` Already as the file says.
    Unchanged,
    /// `-` No longer in the file; deleted (`--prune`).
    Remove,
    /// No longer in the file, but kept (no `--prune`).
    Orphan,
}

/// One setting that differs, as written in KDL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingChange {
    pub setting: String,
    pub from: String,
    pub to: String,
}

/// Names of the variables that differ. Values are secrets and stay out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EnvChange {
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
}

impl EnvChange {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.changed.is_empty() && self.removed.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanEntry {
    pub name: String,
    /// `None` for a process that does not exist yet.
    pub id: Option<u64>,
    /// process, job or cluster.
    #[serde(default)]
    pub kind: crate::config::Kind,
    pub change: PlanChange,
    /// Whether the application is started or restarted.
    pub restart: bool,
    /// `Update`: what differs.
    pub settings: Vec<SettingChange>,
    pub env: EnvChange,
    /// The env file used and the names of the variables in it.
    pub env_file: Option<PathBuf>,
    pub env_keys: Vec<String>,
    /// Why something happens that the change alone does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Reply of `apply`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApplyReply {
    pub plan: Vec<PlanEntry>,
    /// One outcome per process that was touched; `None` for a dry run.
    pub applied: Option<BatchReply>,
}

/// One `LOG` message body (after `LOG `), parsed.
#[derive(Debug, Clone, PartialEq)]
pub struct LogLine<'a> {
    pub id: u64,
    pub stderr: bool,
    /// Unix milliseconds when the daemon read live output; `None` for past lines.
    pub ts_ms: Option<u64>,
    /// One or more lines, usually ending with `\n`.
    pub text: &'a str,
}

pub fn parse_log_line(body: &str) -> Option<LogLine<'_>> {
    let mut parts = body.splitn(3, ' ');
    let id = parts.next()?.parse().ok()?;
    let stream = parts.next()?;
    let (stream, ts_ms) = match stream.split_once('@') {
        Some((s, ts)) => (s, ts.parse().ok()),
        None => (stream, None),
    };
    let stderr = match stream {
        "stdout" => false,
        "stderr" => true,
        _ => return None,
    };
    Some(LogLine {
        id,
        stderr,
        ts_ms,
        text: parts.next().unwrap_or(""),
    })
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The server's CPU, memory and disks, as `pm3 monit` shows them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerSnapshot {
    pub host: String,
    pub cores: u32,
    /// Of the whole machine: all cores make 100.
    pub cpu_percent: f32,
    /// 1, 5 and 15 minutes.
    pub load: [f64; 3],
    pub mem_total: u64,
    pub mem_used: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub uptime_s: u64,
    /// The disk of `~/.pm3` first.
    pub disks: Vec<ServerDisk>,
    /// The levels the disk guard acts at.
    pub limits: crate::watch::DiskLimits,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerDisk {
    pub mount: String,
    pub fs: String,
    pub total: u64,
    pub used: u64,
    pub pct: u8,
    /// `~/.pm3` is on it.
    pub home: bool,
}

/// One point of a `metrics` reply.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MetricsRow {
    pub ts: i64,
    /// Percent.
    pub cpu_avg: f64,
    pub cpu_max: f64,
    /// Bytes.
    pub mem_avg: u64,
    pub mem_max: u64,
    /// One-second samples in it.
    pub n: u32,
}

/// Writes a `metrics` reply.
pub fn render_metrics(step: u32, rows: impl ExactSizeIterator<Item = [i64; 6]>) -> String {
    let mut out = format!("{} {step}", rows.len());
    for r in rows {
        out.push_str(&format!(
            "\n{} {} {} {} {} {}",
            r[0], r[1], r[2], r[3], r[4], r[5]
        ));
    }
    out
}

/// Reads a `metrics` reply: the step, and the points.
pub fn parse_metrics(text: &str) -> (u32, Vec<MetricsRow>) {
    let mut lines = text.lines();
    let step = lines
        .next()
        .and_then(|l| l.split_ascii_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let rows = lines
        .filter_map(|line| {
            let v: Vec<i64> = line
                .split_ascii_whitespace()
                .map(|p| p.parse().ok())
                .collect::<Option<_>>()?;
            let [ts, cpu, mem, cpu_max, mem_max, n] = v[..] else {
                return None;
            };
            Some(MetricsRow {
                ts,
                cpu_avg: cpu as f64 / 10.0,
                cpu_max: cpu_max as f64 / 10.0,
                mem_avg: mem.max(0) as u64 * 1024,
                mem_max: mem_max.max(0) as u64 * 1024,
                n: n.max(0) as u32,
            })
        })
        .collect();
    (step, rows)
}

impl Request {
    pub fn new(cmd: Command) -> Self {
        let mut id = [0u8; 12];
        OsRng.fill_bytes(&mut id);
        Self {
            v: PROTOCOL_VERSION,
            id: id.iter().map(|b| format!("{b:02x}")).collect(),
            ts: now_unix_secs(),
            cmd,
        }
    }

    /// The full wire line, including the trailing newline.
    pub fn to_wire_line(&self, key: &[u8; 32]) -> String {
        let json = serde_json::to_vec(self).unwrap_or_default();
        format!("ENC {}\n", encrypt_reply_to_token(key, &json, AAD_REQUEST))
    }
}

#[derive(Debug)]
pub enum RequestError {
    Decrypt(DecryptError),
    Malformed(String),
    Version(u8),
    Stale,
}

impl std::fmt::Display for RequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Decrypt(_) => write!(f, "request could not be authenticated"),
            Self::Malformed(e) => write!(f, "malformed request: {e}"),
            Self::Version(v) => write!(
                f,
                "protocol version {v} is not supported (daemon speaks {PROTOCOL_VERSION}); update pm3 and restart the daemon"
            ),
            Self::Stale => write!(f, "request timestamp is outside the allowed window"),
        }
    }
}

/// Decrypts and parses a request line, checking version and freshness.
/// Replay detection by `id` is the caller's job (it needs shared state).
pub fn decode_request(key: &[u8; 32], line: &str, now: u64) -> Result<Request, RequestError> {
    let plain = decrypt_wire_line(key, line, AAD_REQUEST).map_err(RequestError::Decrypt)?;
    #[derive(Deserialize)]
    struct Version {
        v: u8,
    }
    let version: Version =
        serde_json::from_slice(&plain).map_err(|e| RequestError::Malformed(e.to_string()))?;
    if version.v != PROTOCOL_VERSION {
        return Err(RequestError::Version(version.v));
    }
    let req: Request =
        serde_json::from_slice(&plain).map_err(|e| RequestError::Malformed(e.to_string()))?;
    if req.ts.abs_diff(now) > MAX_CLOCK_SKEW_SECS {
        return Err(RequestError::Stale);
    }
    Ok(req)
}

/// Encrypts one reply line body (e.g. `OK pong`) into a wire line.
pub fn encode_reply(key: &[u8; 32], body: &str) -> String {
    format!(
        "ENC {}\n",
        encrypt_reply_to_token(key, body.as_bytes(), AAD_REPLY)
    )
}

/// Decrypts one reply wire line into its body.
pub fn decode_reply(key: &[u8; 32], line: &str) -> Result<String, DecryptError> {
    decrypt_wire_line(key, line, AAD_REPLY).map(|b| String::from_utf8_lossy(&b).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [3; 32];

    #[test]
    fn request_roundtrip() {
        let req = Request::new(Command::Stop {
            targets: vec!["api".into(), "2".into()],
        });
        let line = req.to_wire_line(&KEY);
        let back = decode_request(&KEY, &line, req.ts).unwrap();
        assert_eq!(back, req);
        assert_eq!(back.id.len(), 24);
    }

    #[test]
    fn apply_requests_survive_the_wire() {
        let root = if cfg!(windows) { "C:\\x" } else { "/x" };
        let mut cfg = ProcessConfig::new("a".into(), root.into(), root.into(), vec!["".into()]);
        cfg.env_file = Some(root.into());
        cfg.env.insert("K".into(), "v".into());
        let req = Request::new(Command::Apply(ApplyRequest {
            project: "shop".into(),
            infra_file: root.into(),
            processes: vec![cfg],
            prune: true,
            adopt: false,
            restart: false,
            dry_run: true,
        }));
        let back = decode_request(&KEY, &req.to_wire_line(&KEY), req.ts).unwrap();
        assert_eq!(back, req);
    }

    #[test]
    fn stale_and_future_requests_are_rejected() {
        let req = Request::new(Command::Ping);
        let line = req.to_wire_line(&KEY);
        assert!(matches!(
            decode_request(&KEY, &line, req.ts + 31),
            Err(RequestError::Stale)
        ));
        assert!(matches!(
            decode_request(&KEY, &line, req.ts - 31),
            Err(RequestError::Stale)
        ));
        assert!(decode_request(&KEY, &line, req.ts + 30).is_ok());
    }

    #[test]
    fn a_reply_cannot_be_replayed_as_a_request() {
        let reply = encode_reply(&KEY, r#"{"v":2,"id":"x","ts":0,"cmd":{"type":"ping"}}"#);
        assert!(matches!(
            decode_request(&KEY, &reply, 0),
            Err(RequestError::Decrypt(_))
        ));
    }

    #[test]
    fn log_lines_parse_with_and_without_time() {
        let l = parse_log_line("3 stderr@1700000000123 boom\nnext\n").unwrap();
        assert_eq!(
            (l.id, l.stderr, l.ts_ms),
            (3, true, Some(1_700_000_000_123))
        );
        assert_eq!(l.text, "boom\nnext\n");
        let l = parse_log_line("12 stdout hello world\n").unwrap();
        assert_eq!(
            (l.id, l.stderr, l.ts_ms, l.text),
            (12, false, None, "hello world\n")
        );
        assert!(parse_log_line("x stdout a").is_none());
        assert!(parse_log_line("1 other a").is_none());
    }

    #[test]
    fn other_versions_get_a_clear_error() {
        let token = encrypt_reply_to_token(&KEY, br#"{"v":3}"#, AAD_REQUEST);
        assert!(matches!(
            decode_request(&KEY, &format!("ENC {token}"), 0),
            Err(RequestError::Version(3))
        ));
        let plain_v1 = "ping";
        assert!(decode_request(&KEY, plain_v1, 0).is_err());
    }
}
