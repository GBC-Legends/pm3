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
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            autorestart: true,
            max_restarts: DEFAULT_MAX_RESTARTS,
            min_uptime_ms: DEFAULT_MIN_UPTIME_MS,
        }
    }
}

fn default_true() -> bool {
    true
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
