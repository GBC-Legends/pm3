//! `pm3 start`: builds the definition here (paths resolved against this
//! shell's PATH and directory), sends it, then watches the first second so a
//! program that dies at once is reported with its exit code and stderr.

use crate::tcp_connector::batch;
use crate::tcp_connector::{Result, open_command_stream, send_command};
use crate::ui;
use crate::utils::start_helpers;
use crossterm::style::Color;
use pm3_common::config::{ProcessConfig, validate_proc_name};
use pm3_common::protocol::{Command, ErrorReport, parse_log_line};
use std::collections::BTreeMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Turns a file stem into a valid process name: characters outside
/// `[A-Za-z0-9._-]` become `-`.
pub(crate) fn default_proc_name(stem: &str) -> String {
    let name: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    match name.trim_matches('-') {
        "" | "." | ".." => "app".to_string(),
        n => n.to_string(),
    }
}

pub struct StartOptions {
    pub program: String,
    pub args: Vec<String>,
    pub interpreter: Option<String>,
    pub name: Option<String>,
    pub max_size: Option<u16>,
    pub env: Vec<(String, String)>,
    pub env_file: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub no_autorestart: bool,
    pub kill_timeout: Option<Duration>,
    pub max_restarts: Option<u32>,
    pub restart_delay: Option<Duration>,
    pub stop_exit_codes: Vec<i32>,
    pub max_memory: Option<u64>,
    pub cron: Option<String>,
    pub log_timestamps: bool,
    pub log_dir: Option<PathBuf>,
    pub instances: Option<u32>,
    pub port: Option<u16>,
    pub wait: bool,
}

/// `--log-dir` against the current directory: an existing directory, or one
/// whose parent exists (the daemon creates it).
pub(crate) fn resolve_log_dir(current: &Path, dir: &Path) -> Result<PathBuf> {
    let dir = start_helpers::normalize_path(&current.join(dir));
    if dir.exists() && !dir.is_dir() {
        return Err(ErrorReport::new("--log-dir is not a directory")
            .detail("--log-dir", dir.display())
            .hint("name a directory; stdout.log and stderr.log are written into it"));
    }
    if !dir.exists() && !dir.parent().is_some_and(Path::is_dir) {
        return Err(ErrorReport::new("--log-dir does not exist")
            .detail("--log-dir", dir.display())
            .hint("create it first (mkdir -p), or name an existing directory"));
    }
    Ok(dir)
}

/// PATH as a list, for "not found" reports: duplicates dropped, at most 12.
fn path_dirs() -> String {
    let Some(path) = std::env::var_os("PATH") else {
        return "(PATH is not set)".into();
    };
    let mut dirs: Vec<String> = Vec::new();
    for d in std::env::split_paths(&path) {
        let d = d.display().to_string();
        if !d.is_empty() && !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    const SHOWN: usize = 12;
    let more = dirs.len().saturating_sub(SHOWN);
    dirs.truncate(SHOWN);
    if more > 0 {
        dirs.push(format!("… and {more} more (echo $PATH)"));
    }
    dirs.join("\n")
}

/// Checks that what will be run exists, with a report saying where it looked.
fn check_program(
    exec: &str,
    program: &str,
    interpreter: &Option<String>,
    script: bool,
    cwd: &Path,
) -> Result<()> {
    let exec_path = Path::new(exec);
    if script {
        let script_path = cwd.join(program);
        if !script_path.is_file() {
            return Err(ErrorReport::new(format!("script '{program}' does not exist"))
                .detail("looked at", script_path.display())
                .hint("check the file name, or run pm3 start from the script's directory (or pass --cwd DIR)"));
        }
        if !exec_path.is_absolute() {
            let runner = interpreter
                .clone()
                .or_else(|| start_helpers::runner_for_ext(Path::new(program)).map(String::from))
                .unwrap_or_default();
            let mut r = ErrorReport::new(format!(
                "interpreter '{runner}' is not installed or not in PATH"
            ))
            .detail("script", script_path.display())
            .detail("searched PATH", path_dirs());
            r = match runner.as_str() {
                "node" => r.hint("install Node.js, or name it: --interpreter /path/to/node"),
                "python3" => r.hint("install Python 3, or name it: --interpreter /usr/bin/python3 (or a venv's bin/python)"),
                "ts-node" => r.hint("install it (npm i -g ts-node), or run the compiled .js instead"),
                _ => r.hint(format!("install {runner}, or name another: --interpreter /path/to/program")),
            };
            return Err(r);
        }
        return Ok(());
    }
    if exec_path.is_file() {
        return Ok(());
    }
    if start_helpers::has_path_separators(program) {
        return Err(ErrorReport::new(format!("'{program}' does not exist"))
            .detail("looked at", exec_path.display())
            .hint("check the path; it is relative to the current directory"));
    }
    let local = cwd.join(program);
    let mut r = ErrorReport::new(format!("command '{program}' was not found"))
        .detail("searched PATH", path_dirs());
    if local.is_file() {
        r = r.detail("but found", local.display()).hint(format!(
            "to run the file in this directory: pm3 start ./{program}"
        ));
        if Path::new(program).extension().is_none() {
            r = r.hint(format!(
                "if it is a script without an extension: pm3 start --interpreter bash ./{program}"
            ));
        }
    } else {
        r = r.hint("check the spelling, or give the full path: pm3 start /path/to/program");
    }
    Err(r)
}

pub fn start(opts: StartOptions) -> Result<()> {
    let StartOptions {
        program,
        args,
        interpreter,
        name,
        max_size,
        env,
        env_file,
        cwd,
        no_autorestart,
        kill_timeout,
        max_restarts,
        restart_delay,
        stop_exit_codes,
        max_memory,
        cron,
        log_timestamps,
        log_dir,
        instances,
        port,
        wait,
    } = opts;
    let has_settings = max_restarts.is_some()
        || restart_delay.is_some()
        || !stop_exit_codes.is_empty()
        || max_memory.is_some()
        || cron.is_some()
        || log_timestamps
        || log_dir.is_some();

    let current = std::env::current_dir().map_err(|e| {
        ErrorReport::new("cannot read the current directory")
            .detail("cause", e)
            .hint("cd into an existing directory, or pass --cwd DIR")
    })?;
    let exec_dir = match cwd {
        Some(dir) => {
            let dir = start_helpers::normalize_path(&current.join(&dir));
            if !dir.is_dir() {
                return Err(ErrorReport::new("the working directory does not exist")
                    .detail("--cwd", dir.display())
                    .hint("create it, or point --cwd at an existing directory"));
            }
            dir
        }
        None => current.clone(),
    };

    // `pm3 start api` with a saved process named api: start that one, as
    // before, unless `api` is also a file here.
    if args.is_empty()
        && name.is_none()
        && !has_settings
        && !start_helpers::has_path_separators(&program)
        && !current.join(&program).exists()
        && let Ok(list) = super::status::fetch()
        && list
            .iter()
            .any(|p| super::status::wanted(p, std::slice::from_ref(&program)))
    {
        let matching: Vec<_> = list
            .iter()
            .filter(|p| super::status::wanted(p, std::slice::from_ref(&program)))
            .collect();
        let stopped: Vec<String> = matching
            .iter()
            .filter(|p| p.status != crate::models::process::ProcessStatus::Running)
            .map(|p| p.display_name())
            .collect();
        if stopped.is_empty() {
            let existing = matching[0];
            return Err(ErrorReport::new(format!("'{program}' is already running"))
                .detail("id", existing.id_label())
                .detail(
                    "pid",
                    existing
                        .pid
                        .map(|p| p.to_string())
                        .unwrap_or_else(|| "-".into()),
                )
                .hint(format!("to restart it: pm3 restart {program}")));
        }
        let reply = batch::request(
            Command::Restart { targets: stopped },
            &format!("starting {program}"),
        )?;
        let reply = pm3_common::protocol::BatchReply {
            action: "started".into(),
            ..reply
        };
        batch::finish(&reply);
        return Ok(());
    }

    let path = Path::new(&program);
    let script = interpreter.is_some() || start_helpers::is_script_ext(path);
    let (exec_name, exec_args) = start_helpers::process_inputs(&interpreter, path, args, &program);
    check_program(&exec_name, &program, &interpreter, script, &current)?;

    let proc_name = match name {
        Some(name) => name,
        None => default_proc_name(
            &path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| program.clone()),
        ),
    };
    validate_proc_name(&proc_name).map_err(|e| {
        ErrorReport::new(format!("'{proc_name}' cannot be a process name"))
            .detail("cause", e)
            .hint("names use letters, digits, '.', '_' and '-' (for example --name api-v2)")
    })?;

    // --env-file first, --env on top.
    let mut vars = BTreeMap::new();
    if let Some(file) = &env_file {
        let text = std::fs::read_to_string(file).map_err(|e| {
            ErrorReport::new("cannot read the --env-file")
                .detail("file", file.display())
                .detail("cause", e)
        })?;
        vars = pm3_common::envfile::parse(&text).map_err(|e| {
            ErrorReport::new("the --env-file is not valid")
                .detail("file", file.display())
                .detail("problem", e)
                .hint("lines are KEY=value; quote values with spaces or '#'; no $VAR expansion")
        })?;
    }
    vars.extend(env);

    let mut config = ProcessConfig::new(
        proc_name.clone(),
        exec_dir,
        PathBuf::from(exec_name),
        exec_args,
    );
    config.max_log_size = max_size.map(u64::from);
    config.env = vars;
    config.restart.autorestart = !no_autorestart;
    if let Some(t) = kill_timeout {
        config.kill_timeout_ms = t.as_millis() as u64;
    }
    if let Some(n) = max_restarts {
        config.restart.max_restarts = n;
    }
    if let Some(t) = restart_delay {
        config.restart.delay_ms = t.as_millis() as u64;
    }
    config.stop_exit_codes = stop_exit_codes;
    config.max_memory = max_memory;
    config.cron = cron;
    config.log_timestamps = log_timestamps;
    if let Some(dir) = log_dir {
        config.log_dir = Some(resolve_log_dir(&current, &dir)?);
    }
    if let Some(n) = instances {
        config.kind = pm3_common::config::Kind::Cluster;
        config.instances = n;
    }
    config.port = port;
    config.validate().map_err(|e| {
        ErrorReport::new("the process definition is not valid")
            .detail("problem", e)
            .hint("see: pm3 start --help")
    })?;

    let reply = batch::request(Command::Start { config }, &format!("starting {proc_name}"))?;
    let started = reply.results.iter().any(|o| o.ok());
    if wait
        && started
        && !ui::json()
        && let Some(report) = watch_first_second(&proc_name)
    {
        ui::fail(&report);
    }
    batch::finish(&reply);
    Ok(())
}

/// Polls the new process for about a second; a report if it died.
pub(crate) fn watch_first_second(name: &str) -> Option<ErrorReport> {
    watch_first_second_of(&[name.to_string()], false)
        .pop()
        .map(|(_, report)| report)
}

/// Polls new processes for about a second; a report for each that died.
/// `may_finish`: one that ended with code 0 and is not to be restarted is fine.
pub(crate) fn watch_first_second_of(
    names: &[String],
    may_finish: bool,
) -> Vec<(String, ErrorReport)> {
    let mut dead = Vec::new();
    if names.is_empty() {
        return dead;
    }
    let _spin = ui::Spinner::start(format!("watching {}", names.join(", ")));
    let until = Instant::now() + Duration::from_millis(1200);
    let mut watched = names.to_vec();
    while Instant::now() < until && !watched.is_empty() {
        std::thread::sleep(Duration::from_millis(200));
        let Ok(list) = super::status::fetch() else {
            return dead;
        };
        watched.retain(|name| {
            let running = list.iter().any(|p| {
                p.name == *name && p.status == crate::models::process::ProcessStatus::Running
            });
            if running {
                return true;
            }
            let info = send_command(Command::Describe {
                target: name.clone(),
            })
            .ok()
            .and_then(|reply| serde_json::from_str::<serde_json::Value>(&reply).ok());
            if let Some(info) = info
                && !(may_finish && info["status"] == "exited" && info["exit_code"] == 0)
            {
                dead.push((name.clone(), death_report(name, &info)));
            }
            false
        });
    }
    dead
}

fn death_report(name: &str, info: &serde_json::Value) -> ErrorReport {
    let code = info["exit_code"]
        .as_i64()
        .or_else(|| info["last_exit"].as_i64());
    let mut r = ErrorReport::new(format!("{name} exited right after it started"))
        .detail("status", info["status"].as_str().unwrap_or("?"));
    if let Some(code) = code {
        r = r.detail("exit code", code);
    }
    if let Some(n) = info["restarts"].as_u64().filter(|n| *n > 0) {
        r = r.detail("restarts", n);
    }
    let tail = stderr_tail(name, 8);
    if !tail.is_empty() {
        r = r.detail("last stderr", tail.join("\n"));
    }
    if let Some(file) = info["logs"]["stderr"].as_str() {
        r = r.detail("stderr log", file);
    }
    r.hint(format!("full output: pm3 logs {name} --nostream -n 100"))
        .hint(format!("definition and environment: pm3 describe {name}"))
}

/// The last `n` stderr lines (the daemon flushes its buffer first).
fn stderr_tail(name: &str, n: usize) -> Vec<String> {
    let Ok((mut reader, key)) = open_command_stream(Command::Logs {
        targets: vec![name.into()],
        lines: 50,
        follow: false,
    }) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    let mut buf = String::new();
    loop {
        buf.clear();
        match reader.read_line(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let Ok(msg) = super::decode_reply_line(&key, &buf) else {
            break;
        };
        let msg = msg.strip_prefix("OK ").unwrap_or(&msg);
        if msg == "EOF" || msg.starts_with("ERR") {
            break;
        }
        if let Some(log) = msg.strip_prefix("LOG ").and_then(parse_log_line)
            && log.stderr
        {
            lines.extend(log.text.lines().map(|l| l.trim_end().to_string()));
        }
    }
    lines.retain(|l| !l.is_empty());
    let skip = lines.len().saturating_sub(n);
    lines
        .into_iter()
        .skip(skip)
        .map(|l| ui::paint_err(l, Color::Red))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_names_are_sanitized() {
        assert_eq!(default_proc_name("server"), "server");
        assert_eq!(default_proc_name("my app v2"), "my-app-v2");
        assert_eq!(default_proc_name("..."), "...");
        assert_eq!(default_proc_name("привет"), "app");
    }

    #[test]
    fn missing_commands_are_explained() {
        let dir = std::env::temp_dir();
        let r = check_program("nosuchcmd-pm3", "nosuchcmd-pm3", &None, false, &dir).unwrap_err();
        assert!(r.message.contains("was not found"), "{r}");
        assert!(r.details.iter().any(|(k, _)| k == "searched PATH"));
        let r = check_program("node", "missing.js", &None, true, &dir).unwrap_err();
        assert!(
            r.message.contains("script 'missing.js' does not exist"),
            "{r}"
        );
    }
}
