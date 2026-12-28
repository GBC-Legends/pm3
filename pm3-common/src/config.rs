//! Process definition shared by the CLI (`pm3 start`, ecosystem files) and the
//! daemon (`configs/<name>.json`).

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
    /// The project's env file `pm3 apply` took the variables from. Only says
    /// where they came from: the process reads its own `.env`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_file: Option<PathBuf>,
    /// The `infra.pm3.kdl` (canonical path) this process belongs to.
    /// `None`: started by hand, `pm3 apply` leaves it alone.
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
        }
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
        found.extend(absolute("exec_dir", &self.exec_dir).err());
        found.extend(absolute("exec_name", &self.exec_name).err());
        if let Some(mb) = self.max_log_size
            && !(1..=MAX_LOG_SIZE_MB).contains(&mb)
        {
            found.push(format!(
                "max-log-size-mb must be 1 to {MAX_LOG_SIZE_MB}, not {mb}"
            ));
        }
        if self.kill_timeout_ms > MAX_KILL_TIMEOUT_MS {
            found.push(format!(
                "kill-timeout-ms must be at most {MAX_KILL_TIMEOUT_MS} (1 hour), not {}",
                self.kill_timeout_ms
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
                "min-uptime-ms must be at most {MAX_MIN_UPTIME_MS} (1 day), not {}",
                self.restart.min_uptime_ms
            ));
        }
        if self.restart.delay_ms > MAX_RESTART_DELAY_MS {
            found.push(format!(
                "delay-ms must be at most {MAX_RESTART_DELAY_MS} (1 hour), not {}",
                self.restart.delay_ms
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
            "delay-ms must be",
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
