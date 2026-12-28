//! `pm3 init`: writes `infra.pm3.kdl` step by step, like `npm create vite`.
//!
//! It looks at the project to offer what to run (`package.json` scripts,
//! Python entry points, Cargo and Go binaries, executable scripts), asks about
//! restarts, a memory limit, a schedule and the env file, checks each answer
//! at once with the same checks `pm3 apply` makes, shows the whole file and
//! the plan of `pm3 apply --dry-run`, and then writes it (and applies it if
//! asked). A file that exists gets a process added, or one changed; the rest
//! of it, comments included, stays as it is.
//!
//! The questions are in [`ask`]; turning answers into the file is separate
//! ([`Answers`], [`compose`]) and tested on its own.

use crate::tcp_connector::apply::{self, Infra, canonical};
use crate::tcp_connector::{Result, send_command, start};
use crate::utils::start_helpers::{has_path_separators, search_in_path};
use crate::{parse_duration, ui};
use pm3_common::config::{
    DEFAULT_KILL_TIMEOUT_MS, DEFAULT_MAX_LOG_SIZE_MB, DEFAULT_MAX_RESTARTS, DEFAULT_MIN_UPTIME_MS,
    MAX_RESTART_DELAY_MS, MAX_RESTARTS_LIMIT, ProcessConfig, format_size, parse_size,
    validate_max_memory, validate_proc_name, validate_stop_exit_codes,
};
use pm3_common::cron::Cron;
use pm3_common::infra;
use pm3_common::protocol::{ApplyReply, ApplyRequest, Command, ErrorReport};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

pub struct InitOptions {
    pub file: PathBuf,
    pub add: bool,
    pub yes: bool,
}

/// Something the project can be started with.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// The program as the infra file writes it: a command, or `./path`.
    pub exec: String,
    pub args: Vec<String>,
    /// Where it was found ("package.json").
    pub from: String,
}

impl Candidate {
    fn new(exec: &str, args: &[&str], from: &str) -> Self {
        Self {
            exec: exec.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            from: from.into(),
        }
    }

    pub fn line(&self) -> String {
        command_line(&self.exec, &self.args)
    }
}

/// `exec args` for showing, quoted where needed.
fn command_line(exec: &str, args: &[String]) -> String {
    std::iter::once(exec)
        .chain(args.iter().map(String::as_str))
        .map(|a| {
            if a.is_empty() || a.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
                format!("\"{}\"", a.replace('\\', "\\\\").replace('"', "\\\""))
            } else {
                a.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Splits a command line as a shell would for simple cases: spaces separate,
/// quotes group, a backslash escapes. No variables, globs or pipes.
pub fn split_command(line: &str) -> std::result::Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') | (None, '\\') => match chars.next() {
                Some(n) => cur.push(n),
                None => return Err("the line ends with a lone \\".into()),
            },
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (None, c) if c.is_whitespace() => {
                if started || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            (None, '|' | '&' | ';' | '<' | '>' | '$' | '`') => {
                return Err(format!(
                    "'{c}' needs a shell; put the command in a script (run.sh) and run that"
                ));
            }
            (None, c) => cur.push(c),
        }
    }
    if quote.is_some() {
        return Err("a quote is not closed".into());
    }
    if started || !cur.is_empty() {
        out.push(cur);
    }
    if out.is_empty() {
        return Err("type the command to run, like: node server.js".into());
    }
    Ok(out)
}

/// The same check `pm3 apply` makes of `exec`: a path is relative to the
/// infra file's directory, a name is looked up in PATH.
pub fn check_exec(dir: &Path, exec: &str) -> std::result::Result<(), String> {
    if has_path_separators(exec) {
        let path = dir.join(exec);
        if path.is_file() {
            Ok(())
        } else {
            Err(format!("{} does not exist", path.display()))
        }
    } else if search_in_path(exec).is_some() {
        Ok(())
    } else if dir.join(exec).is_file() {
        Err(format!(
            "'{exec}' is not in PATH; a file here is written ./{exec}"
        ))
    } else {
        Err(format!("'{exec}' is not installed or not in PATH"))
    }
}

fn read_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// `name = "..."` of a TOML section, without a TOML parser.
fn toml_name(text: &str, section: &str) -> Option<String> {
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == section;
        } else if inside
            && let Some(value) = line.strip_prefix("name")
            && let Some(value) = value.trim_start().strip_prefix('=')
        {
            return Some(value.trim().trim_matches('"').to_string());
        }
    }
    None
}

/// What the project in `dir` can be started with, most likely first.
pub fn detect(dir: &Path) -> Vec<Candidate> {
    let mut found = Vec::new();
    let has = |name: &str| dir.join(name).is_file();

    if let Some(pkg) = read_json(&dir.join("package.json")) {
        let scripts = pkg["scripts"].as_object();
        let mut names: Vec<&str> = scripts
            .map(|s| s.keys().map(String::as_str).collect())
            .unwrap_or_default();
        let rank = |n: &str| match n {
            "start" => 0,
            "serve" | "prod" | "production" => 1,
            "dev" => 2,
            _ => 3,
        };
        names.retain(|n| {
            !matches!(*n, "test" | "lint" | "build" | "format")
                && !n.starts_with("pre")
                && !n.starts_with("post")
        });
        names.sort_by_key(|n| (rank(n), n.to_string()));
        for name in names.into_iter().take(6) {
            found.push(Candidate::new("npm", &["run", name], "package.json"));
        }
        if let Some(main) = pkg["main"].as_str().filter(|m| dir.join(m).is_file()) {
            found.push(Candidate::new("node", &[main], "package.json main"));
        }
    }
    for file in ["server.js", "index.js", "app.js", "main.js"] {
        if has(file) && !found.iter().any(|c| c.args == [file]) {
            found.push(Candidate::new("node", &[file], file));
        }
    }

    let python = has("pyproject.toml") || has("requirements.txt");
    let py_files: Vec<&str> = [
        "main.py",
        "app.py",
        "server.py",
        "bot.py",
        "run.py",
        "manage.py",
    ]
    .into_iter()
    .filter(|f| has(f))
    .collect();
    if python || !py_files.is_empty() {
        let interpreter = [".venv/bin/python", "venv/bin/python"]
            .into_iter()
            .find(|p| dir.join(p).is_file())
            .map(|p| format!("./{p}"))
            .unwrap_or_else(|| "python3".into());
        let from = if has("pyproject.toml") {
            "pyproject.toml"
        } else if has("requirements.txt") {
            "requirements.txt"
        } else {
            "Python"
        };
        for f in py_files {
            let args: &[&str] = if f == "manage.py" {
                &["manage.py", "runserver", "--noreload"]
            } else {
                &[f]
            };
            found.push(Candidate::new(&interpreter, args, from));
        }
    }

    if let Ok(text) = std::fs::read_to_string(dir.join("Cargo.toml")) {
        let bins: Vec<String> = text
            .split("[[bin]]")
            .skip(1)
            .filter_map(|b| toml_name(&format!("[bin]\n{b}"), "[bin]"))
            .chain(toml_name(&text, "[package]"))
            .collect();
        for bin in bins {
            let path = format!("./target/release/{bin}");
            if dir.join(&path).is_file() && !found.iter().any(|c| c.exec == path) {
                found.push(Candidate::new(&path, &[], "Cargo.toml"));
            }
        }
        found.push(Candidate::new("cargo", &["run", "--release"], "Cargo.toml"));
    }

    if let Ok(text) = std::fs::read_to_string(dir.join("go.mod")) {
        if let Some(module) = text.lines().find_map(|l| l.trim().strip_prefix("module ")) {
            let bin = module.trim().rsplit('/').next().unwrap_or_default();
            let path = format!("./{bin}");
            if !bin.is_empty() && is_executable(&dir.join(bin)) {
                found.push(Candidate::new(&path, &[], "go.mod"));
            }
        }
        found.push(Candidate::new("go", &["run", "."], "go.mod"));
    }

    let mut scripts: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".sh") && is_executable(&dir.join(n)))
        .collect();
    scripts.sort();
    for s in scripts {
        found.push(Candidate::new(&format!("./{s}"), &[], "executable script"));
    }
    found
}

/// The answers about one process.
#[derive(Debug, Clone, PartialEq)]
pub struct Answers {
    pub name: String,
    pub exec: String,
    pub args: Vec<String>,
    pub autorestart: bool,
    pub max_restarts: u32,
    pub delay_ms: u64,
    pub stop_exit_codes: Vec<i32>,
    pub max_memory: Option<u64>,
    pub cron: Option<String>,
    /// As the file writes it: `./.env`.
    pub env_file: Option<String>,
    /// What an existing block had that is not asked about.
    pub kept: Option<ProcessConfig>,
}

impl Answers {
    pub fn new(name: &str, run: &Candidate) -> Self {
        Self {
            name: name.into(),
            exec: run.exec.clone(),
            args: run.args.clone(),
            autorestart: true,
            max_restarts: DEFAULT_MAX_RESTARTS,
            delay_ms: 0,
            stop_exit_codes: Vec::new(),
            max_memory: None,
            cron: None,
            env_file: None,
            kept: None,
        }
    }

    /// The answers an existing process of the file stands for; paths
    /// relative to `dir`, as the file writes them.
    pub fn from_config(cfg: &ProcessConfig, dir: &Path) -> Self {
        let exec = if cfg.exec_name.starts_with(dir) {
            infra::relative_to(dir, &cfg.exec_name)
                .to_string_lossy()
                .into_owned()
        } else {
            // A command from PATH is written by name.
            let name = cfg
                .exec_name
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if search_in_path(&name).as_deref() == Some(cfg.exec_name.as_path()) {
                name
            } else {
                cfg.exec_name.display().to_string()
            }
        };
        let mut kept = cfg.clone();
        kept.exec_dir = infra::relative_to(dir, &cfg.exec_dir);
        kept.log_dir = cfg.log_dir.as_ref().map(|d| infra::relative_to(dir, d));
        Self {
            name: cfg.proc_name.clone(),
            exec,
            args: cfg.exec_args.clone(),
            autorestart: cfg.restart.autorestart,
            max_restarts: cfg.restart.max_restarts,
            delay_ms: cfg.restart.delay_ms,
            stop_exit_codes: cfg.stop_exit_codes.clone(),
            max_memory: cfg.max_memory,
            cron: cfg.cron.clone(),
            env_file: cfg
                .env_file
                .as_ref()
                .map(|f| infra::relative_to(dir, f).to_string_lossy().into_owned()),
            kept: Some(kept),
        }
    }

    /// The process as the infra file writes it (paths relative to it).
    pub fn config(&self) -> ProcessConfig {
        let mut cfg = ProcessConfig::new(
            self.name.clone(),
            PathBuf::from("."),
            PathBuf::from(&self.exec),
            self.args.clone(),
        );
        if let Some(kept) = &self.kept {
            cfg.exec_dir = kept.exec_dir.clone();
            cfg.active = kept.active;
            cfg.restart.min_uptime_ms = kept.restart.min_uptime_ms;
            cfg.kill_timeout_ms = kept.kill_timeout_ms;
            cfg.max_log_size = kept.max_log_size;
            cfg.log_timestamps = kept.log_timestamps;
            cfg.log_dir = kept.log_dir.clone();
        } else {
            cfg.restart.min_uptime_ms = DEFAULT_MIN_UPTIME_MS;
            cfg.kill_timeout_ms = DEFAULT_KILL_TIMEOUT_MS;
            cfg.max_log_size = Some(DEFAULT_MAX_LOG_SIZE_MB);
        }
        cfg.restart.autorestart = self.autorestart;
        cfg.restart.max_restarts = self.max_restarts;
        cfg.restart.delay_ms = self.delay_ms;
        cfg.stop_exit_codes = self.stop_exit_codes.clone();
        cfg.max_memory = self.max_memory;
        cfg.cron = self.cron.clone();
        cfg.env_file = self.env_file.as_ref().map(PathBuf::from);
        cfg
    }
}

/// The new text of the file: a new file, `existing` with the processes
/// added, or with the block of a changed process replaced.
pub fn compose(existing: Option<&str>, answers: &[Answers], changing: Option<&str>) -> String {
    let Some(text) = existing else {
        let configs: Vec<ProcessConfig> = answers.iter().map(Answers::config).collect();
        return infra::render(&configs);
    };
    let mut out = text.to_string();
    let mut rest = answers;
    if let Some(name) = changing
        && let Some((first, others)) = answers.split_first()
        && let Some(span) = infra::block_span(text, name)
    {
        out.replace_range(span, infra::render_block(&first.config()).trim_end());
        rest = others;
    }
    for a in rest {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
        out.push_str(&infra::render_block(&a.config()));
    }
    out
}

/// The next `n` runs of a schedule, in local time.
pub fn next_runs(cron: &Cron, n: usize) -> Vec<String> {
    let mut at = pm3_common::time::now_unix_ms() / 1000;
    let mut out = Vec::new();
    let mut last = None;
    while out.len() < n {
        let Some(t) = cron.next_run(at, last.as_ref()) else {
            break;
        };
        let c = pm3_common::time::local(t);
        const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        out.push(format!(
            "{} {:04}-{:02}-{:02} {:02}:{:02}",
            DAYS[c.weekday as usize % 7],
            c.year,
            c.month,
            c.day,
            c.hour,
            c.minute
        ));
        last = Some(c);
        at = t;
    }
    out
}

/// Reads `0 2`, `0,2` or nothing.
pub fn parse_codes(text: &str) -> std::result::Result<Vec<i32>, String> {
    let codes = text
        .split([' ', ','])
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.parse::<i32>()
                .map_err(|_| format!("'{s}' is not an exit code (0 to 255)"))
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    validate_stop_exit_codes(&codes)?;
    Ok(codes)
}

/// `.env`, `.env.production`, ... in `dir`, as the file writes them.
fn env_files(dir: &Path) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            (n == ".env" || n.starts_with(".env."))
                && !n.ends_with(".example")
                && !n.ends_with(".sample")
                && !n.ends_with(".tmp")
                && dir.join(n).is_file()
        })
        .collect();
    found.sort_by_key(|n| (n != ".env", n.clone()));
    found.into_iter().map(|n| format!("./{n}")).collect()
}

fn cancelled(e: std::io::Error) -> ErrorReport {
    if e.kind() == std::io::ErrorKind::Interrupted {
        ErrorReport::new("cancelled; nothing was written")
    } else {
        ErrorReport::new("cannot ask on this terminal").detail("cause", e)
    }
}

/// Asks about one process. `base`: the answers to start from (a process
/// being changed).
fn ask(
    dir: &Path,
    candidates: &[Candidate],
    taken: &[String],
    base: Option<Answers>,
) -> std::io::Result<Answers> {
    let default_name = base.as_ref().map(|b| b.name.clone()).unwrap_or_else(|| {
        let dir_name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        start::default_proc_name(&dir_name)
    });
    let taken_names: Vec<String> = taken.to_vec();
    let name: String = cliclack::input("Process name")
        .default_input(&default_name)
        .validate(move |s: &String| {
            let s = s.trim();
            validate_proc_name(s)?;
            if taken_names.iter().any(|t| t == s) {
                return Err(format!("'{s}' is in the file already; pick another name"));
            }
            Ok::<(), String>(())
        })
        .interact()?;
    let name = name.trim().to_string();

    // What to run.
    const CUSTOM: usize = usize::MAX;
    let mut select = cliclack::select("What to run?");
    let mut initial = None;
    for (i, c) in candidates.iter().enumerate() {
        if base
            .as_ref()
            .is_some_and(|b| b.exec == c.exec && b.args == c.args)
        {
            initial = Some(i);
        }
        select = select.item(i, c.line(), &c.from);
    }
    select = select.item(CUSTOM, "Custom command…", "type it");
    if base.is_some() && initial.is_none() {
        initial = Some(CUSTOM);
    }
    if let Some(i) = initial {
        select = select.initial_value(i);
    }
    let picked = select.interact()?;
    let (exec, args) = if picked == CUSTOM {
        let check_dir = dir.to_path_buf();
        let mut input = cliclack::input("Command").placeholder("node server.js --port 3000");
        if let Some(b) = &base {
            input = input.default_input(&command_line(&b.exec, &b.args));
        }
        let line: String = input
            .validate(move |s: &String| {
                let words = split_command(s)?;
                check_exec(&check_dir, &words[0])
            })
            .interact()?;
        let mut words = split_command(&line).unwrap_or_default();
        let exec = words.remove(0);
        (exec, words)
    } else {
        let c = &candidates[picked];
        (c.exec.clone(), c.args.clone())
    };
    let mut answers = base.unwrap_or_else(|| Answers::new(&name, &Candidate::new("", &[], "")));
    answers.name = name;
    answers.exec = exec;
    answers.args = args;

    // Restarts.
    #[derive(Clone, PartialEq, Eq)]
    enum Restart {
        Always,
        Never,
        Custom,
    }
    let restart = cliclack::select("Restart")
        .item(
            Restart::Always,
            "Always",
            "recommended: after a crash or exit",
        )
        .item(Restart::Never, "Do not restart", "for a job that runs once")
        .item(
            Restart::Custom,
            "Set up…",
            "max-restarts, delay, stop-exit-codes",
        )
        .initial_value(if answers.autorestart {
            Restart::Always
        } else {
            Restart::Never
        })
        .interact()?;
    answers.autorestart = restart != Restart::Never;
    if restart == Restart::Custom {
        let n: String = cliclack::input("Give up after how many quick crashes in a row?")
            .default_input(&answers.max_restarts.to_string())
            .validate(|s: &String| match s.trim().parse::<u32>() {
                Ok(n) if n <= MAX_RESTARTS_LIMIT => Ok(()),
                _ => Err(format!("a whole number from 0 to {MAX_RESTARTS_LIMIT}")),
            })
            .interact()?;
        answers.max_restarts = n.trim().parse().unwrap_or(DEFAULT_MAX_RESTARTS);
        let delay: String = cliclack::input("Wait before each restart")
            .default_input(&format!("{}ms", answers.delay_ms))
            .validate(|s: &String| match parse_duration(s) {
                Ok(d) if d.as_millis() as u64 <= MAX_RESTART_DELAY_MS => Ok(()),
                Ok(_) => Err("at most 1h".to_string()),
                Err(e) => Err(e),
            })
            .interact()?;
        answers.delay_ms = parse_duration(&delay).map_or(0, |d| d.as_millis() as u64);
        let codes: String = cliclack::input("Exit codes that mean \"done\" (not restarted)")
            .placeholder("none; for example: 0 2")
            .default_input(
                &answers
                    .stop_exit_codes
                    .iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(" "),
            )
            .required(false)
            .validate(|s: &String| parse_codes(s).map(|_| ()))
            .interact()?;
        answers.stop_exit_codes = parse_codes(&codes).unwrap_or_default();
    }

    // Memory limit.
    const OWN: u64 = u64::MAX;
    let mut memory = cliclack::select("Memory limit (restart above it)")
        .item(0u64, "None", "")
        .item(256 << 20, "256M", "")
        .item(512 << 20, "512M", "")
        .item(1 << 30, "1G", "")
        .item(OWN, "Other…", "500M, 2G, ...");
    memory = memory.initial_value(match answers.max_memory {
        None => 0,
        Some(b) if [256 << 20, 512 << 20, 1 << 30].contains(&b) => b,
        Some(_) => OWN,
    });
    answers.max_memory = match memory.interact()? {
        0 => None,
        OWN => {
            let mut input = cliclack::input("Memory limit").placeholder("500M");
            if let Some(b) = answers.max_memory {
                input = input.default_input(&format_size(b));
            }
            let text: String = input
                .validate(|s: &String| parse_size(s).and_then(validate_max_memory))
                .interact()?;
            parse_size(&text).ok()
        }
        bytes => Some(bytes),
    };

    // Schedule.
    const NIGHTLY: &str = "0 3 * * *";
    let schedule = cliclack::select("Restart on a schedule")
        .item(String::new(), "No", "")
        .item(NIGHTLY.to_string(), "Every night at 03:00", NIGHTLY)
        .item(
            "custom".to_string(),
            "Own cron…",
            "minute hour day month weekday",
        )
        .initial_value(match answers.cron.as_deref() {
            None => String::new(),
            Some(NIGHTLY) => NIGHTLY.to_string(),
            Some(_) => "custom".to_string(),
        })
        .interact()?;
    answers.cron = match schedule.as_str() {
        "" => None,
        "custom" => {
            let mut input = cliclack::input("Schedule (server time)").placeholder("30 4 * * 1-5");
            if let Some(c) = &answers.cron {
                input = input.default_input(c);
            }
            let text: String = input
                .validate(|s: &String| Cron::parse(s).map(|_| ()))
                .interact()?;
            Some(text.trim().to_string())
        }
        other => Some(other.to_string()),
    };
    if let Some(cron) = answers.cron.as_deref().and_then(|c| Cron::parse(c).ok()) {
        cliclack::log::remark(format!(
            "next restarts: {}",
            next_runs(&cron, 3).join(" · ")
        ))?;
    }

    // Variables.
    let files = env_files(dir);
    if files.is_empty() {
        answers.env_file = None;
        cliclack::log::remark(
            "no .env file here; the process starts with only the base variables (PATH, HOME, ...)",
        )?;
    } else {
        let mut select = cliclack::select("Variables file");
        for f in &files {
            select = select.item(Some(f.clone()), f.trim_start_matches("./"), "");
        }
        select = select.item(None, "No file", "");
        let initial = match &answers.env_file {
            Some(f) if files.contains(f) => Some(f.clone()),
            Some(_) | None if answers.kept.is_some() => None,
            _ => files.first().cloned(),
        };
        answers.env_file = select.initial_value(initial).interact()?;
    }
    Ok(answers)
}

/// Checks the whole text as `pm3 apply` will read it.
fn check(text: &str, file: &Path) -> Result<infra::Parsed> {
    let current = std::env::current_dir().unwrap_or_default();
    let which = |command: &str| search_in_path(command).map(|p| current.join(p));
    infra::parse(
        text,
        &infra::Source {
            file,
            env: None,
            which: &which,
        },
    )
    .map_err(|problems| {
        let mut report = ErrorReport::new("the file would not be valid; nothing was written");
        for p in problems {
            report = report.detail(format!("line {}", p.line), p.message);
        }
        report
    })
}

/// The plan of `pm3 apply --dry-run`, or why there is none.
fn dry_run(file: &Path, parsed: &infra::Parsed) -> std::result::Result<String, String> {
    let req = ApplyRequest {
        infra_file: file.to_path_buf(),
        processes: parsed.processes.clone(),
        prune: false,
        adopt: false,
        restart: false,
        dry_run: true,
    };
    let reply = send_command(Command::Apply(req)).map_err(|e| e.message)?;
    let reply: ApplyReply = serde_json::from_str(&reply).map_err(|e| e.to_string())?;
    let infra = Infra {
        file: file.to_path_buf(),
        processes: parsed.processes.clone(),
        outdated: Vec::new(),
    };
    // Shown inside cliclack's frame, three columns in.
    Ok(apply::render_plan_in(
        &reply.plan,
        &infra,
        None,
        ui::width().saturating_sub(3),
    ))
}

fn write(file: &Path, text: &str) -> Result<()> {
    super::export::write_file(file, text, false).map_err(|e| {
        ErrorReport::new("cannot write the file")
            .detail("file", file.display())
            .detail("cause", e)
    })
}

/// cliclack's look with the step marks that the console fonts of Windows and
/// PuTTY have: its own `◆ ◇` show as empty boxes there.
struct ConsoleFonts;

impl cliclack::Theme for ConsoleFonts {
    fn state_symbol(&self, state: &cliclack::ThemeState) -> String {
        let g = ui::glyphs();
        let mark = match state {
            cliclack::ThemeState::Active => g.running,
            cliclack::ThemeState::Cancel => g.fail,
            cliclack::ThemeState::Submit => g.ok,
            cliclack::ThemeState::Error(_) => g.warn,
        };
        self.state_symbol_color(state).apply_to(mark).to_string()
    }
    fn active_symbol(&self) -> String {
        console::style(ui::glyphs().running).green().to_string()
    }
    fn submit_symbol(&self) -> String {
        console::style(ui::glyphs().ok).green().to_string()
    }
}

pub fn run(opts: InitOptions) -> Result<()> {
    let current = std::env::current_dir()
        .map_err(|e| ErrorReport::new("cannot read the current directory").detail("cause", e))?;
    let given = current.join(&opts.file);
    let parent = given.parent().unwrap_or(&current);
    let dir = canonical(parent).map_err(|e| {
        ErrorReport::new("cannot use the file's directory")
            .detail("directory", parent.display())
            .detail("cause", e)
    })?;
    let file = dir.join(
        given
            .file_name()
            .unwrap_or_else(|| infra::FILE_NAME.as_ref()),
    );
    let existing = match std::fs::read_to_string(&file) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(
                ErrorReport::new(format!("cannot read {}", file.display())).detail("cause", e)
            );
        }
    };
    let present = match &existing {
        Some(text) => {
            check(text, &file)
                .map_err(|r| {
                    ErrorReport {
                        message: format!("{} is not valid; fix it first", file.display()),
                        ..r
                    }
                    .hint(format!("see every problem: pm3 check {}", file.display()))
                })?
                .processes
        }
        None => Vec::new(),
    };
    let candidates = detect(&dir);
    let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if opts.yes {
        return defaults(&file, existing.as_deref(), &present, &candidates, &dir);
    }
    if !interactive {
        return Err(
            ErrorReport::new("pm3 init asks questions and needs a terminal")
                .hint("take every default: pm3 init --yes")
                .hint("or write the file from the processes pm3 runs now: pm3 export"),
        );
    }
    interview(
        &file,
        &dir,
        existing.as_deref(),
        &present,
        &candidates,
        opts.add,
    )
    .map_err(cancelled)?
}

/// `--yes`: the first thing that can be run, every default, then apply.
fn defaults(
    file: &Path,
    existing: Option<&str>,
    present: &[ProcessConfig],
    candidates: &[Candidate],
    dir: &Path,
) -> Result<()> {
    let run = candidates.first().ok_or_else(|| {
        ErrorReport::new("found nothing to run here")
            .detail("looked for", "package.json, pyproject.toml, requirements.txt, *.py, Cargo.toml, go.mod, executable *.sh")
            .hint("run pm3 init in a terminal and type the command")
    })?;
    let base = dir
        .file_name()
        .map(|n| start::default_proc_name(&n.to_string_lossy()))
        .unwrap_or_else(|| "app".into());
    let mut name = base.clone();
    let mut n = 2;
    while present.iter().any(|p| p.proc_name == name) {
        name = format!("{base}-{n}");
        n += 1;
    }
    let mut answers = Answers::new(&name, run);
    answers.env_file = env_files(dir).into_iter().find(|f| f == "./.env");
    let text = compose(existing, &[answers], None);
    check(&text, file)?;
    write(file, &text)?;
    if !ui::json() {
        println!(
            "{} {} written: {name} ({})",
            ui::paint(ui::ok_mark(), crossterm::style::Color::Green),
            file.display(),
            run.line()
        );
    }
    apply_now(file)
}

fn apply_now(file: &Path) -> Result<()> {
    apply::run(apply::ApplyOptions {
        file: file.to_path_buf(),
        env: None,
        prune: false,
        adopt: false,
        restart: false,
        dry_run: false,
        wait: true,
        show_plan: false,
    })
}

#[derive(Clone, PartialEq, Eq)]
enum Next {
    Apply,
    Write,
    Cancel,
}

fn interview(
    file: &Path,
    dir: &Path,
    existing: Option<&str>,
    present: &[ProcessConfig],
    candidates: &[Candidate],
    add: bool,
) -> std::io::Result<Result<()>> {
    cliclack::set_theme(ConsoleFonts);
    cliclack::intro("pm3 init")?;
    let shown = file
        .strip_prefix(std::env::current_dir().unwrap_or_default())
        .unwrap_or(file);
    let mut changing: Option<String> = None;
    if existing.is_some() && !add {
        #[derive(Clone, PartialEq, Eq)]
        enum Mode {
            Add,
            Change(String),
            Cancel,
        }
        let names: Vec<&str> = present.iter().map(|p| p.proc_name.as_str()).collect();
        let mut select = cliclack::select(format!(
            "{} exists ({}). What now?",
            shown.display(),
            names.join(", ")
        ))
        .item(Mode::Add, "Add a process", "");
        for n in &names {
            select = select.item(Mode::Change(n.to_string()), format!("Change {n}"), "");
        }
        match select.item(Mode::Cancel, "Cancel", "").interact()? {
            Mode::Add => {}
            Mode::Change(name) => changing = Some(name),
            Mode::Cancel => {
                cliclack::outro_cancel("nothing was written")?;
                return Ok(Ok(()));
            }
        }
    }
    if candidates.is_empty() {
        cliclack::log::remark(
            "found no package.json, Python, Cargo or Go project, or executable script here; type the command",
        )?;
    }

    let mut answers: Vec<Answers> = Vec::new();
    loop {
        let mut taken: Vec<String> = present
            .iter()
            .map(|p| p.proc_name.clone())
            .filter(|n| Some(n) != changing.as_ref())
            .collect();
        taken.extend(answers.iter().map(|a| a.name.clone()));
        let base = match (&changing, answers.is_empty()) {
            (Some(name), true) => present
                .iter()
                .find(|p| p.proc_name == *name)
                .map(|cfg| Answers::from_config(cfg, dir)),
            _ => None,
        };
        answers.push(ask(dir, candidates, &taken, base)?);
        if !cliclack::confirm("Add another process?")
            .initial_value(false)
            .interact()?
        {
            break;
        }
    }

    let text = compose(existing, &answers, changing.as_deref());
    let parsed = match check(&text, file) {
        Ok(parsed) => parsed,
        Err(report) => {
            cliclack::outro_cancel(&report.message)?;
            return Ok(Err(report));
        }
    };
    cliclack::note(shown.display(), text.trim_end())?;
    match dry_run(file, &parsed) {
        Ok(plan) => cliclack::note("pm3 apply --dry-run", plan)?,
        Err(why) => cliclack::log::warning(format!("no plan: {why}"))?,
    }
    let next = cliclack::select("What next?")
        .item(
            Next::Apply,
            format!("Write {} and run pm3 apply", shown.display()),
            "",
        )
        .item(Next::Write, "Only write it", "")
        .item(Next::Cancel, "Cancel", "nothing is written")
        .interact()?;
    if next == Next::Cancel {
        cliclack::outro_cancel("nothing was written")?;
        return Ok(Ok(()));
    }
    if let Err(report) = write(file, &text) {
        cliclack::outro_cancel(&report.message)?;
        return Ok(Err(report));
    }
    if next == Next::Write {
        cliclack::outro(format!(
            "{} written · start it with: pm3 apply",
            shown.display()
        ))?;
        return Ok(Ok(()));
    }
    cliclack::outro(format!("{} written · applying", shown.display()))?;
    Ok(apply_now(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pm3-init-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        canonical(&d).unwrap()
    }

    #[test]
    fn projects_are_recognised() {
        let d = project("detect");
        std::fs::write(
            d.join("package.json"),
            r#"{"main":"server.js","scripts":{"test":"jest","dev":"vite","start":"node server.js","prestart":"x"}}"#,
        )
        .unwrap();
        std::fs::write(d.join("server.js"), "").unwrap();
        std::fs::write(d.join("requirements.txt"), "").unwrap();
        std::fs::write(d.join("bot.py"), "").unwrap();
        let found: Vec<String> = detect(&d).iter().map(Candidate::line).collect();
        assert_eq!(
            found,
            [
                "npm run start",
                "npm run dev",
                "node server.js",
                "python3 bot.py"
            ]
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn command_lines_split_like_a_shell() {
        assert_eq!(
            split_command(r#"node server.js --msg "hello world" '' a\ b"#).unwrap(),
            ["node", "server.js", "--msg", "hello world", "", "a b"]
        );
        assert!(
            split_command("node a.js | tee x")
                .unwrap_err()
                .contains("needs a shell")
        );
        assert!(split_command("'open").is_err());
        assert!(split_command("   ").is_err());
        assert_eq!(
            command_line("node", &["a b".into(), "x".into()]),
            "node \"a b\" x"
        );
    }

    #[test]
    fn answers_become_a_complete_format_4_file() {
        let d = project("answers");
        std::fs::write(d.join("run.sh"), "").unwrap();
        std::fs::write(d.join(".env"), "A=1\n").unwrap();
        let mut a = Answers::new("api", &Candidate::new("./run.sh", &["--port", "3000"], ""));
        a.stop_exit_codes = vec![0, 2];
        a.max_memory = Some(512 << 20);
        a.cron = Some("0 3 * * *".into());
        a.delay_ms = 2000;
        a.env_file = Some("./.env".into());
        let text = compose(None, &[a.clone()], None);
        for want in [
            "process \"api\" format=4 {",
            "    exec \"./run.sh\"",
            "    args \"--port\" \"3000\"",
            "    restart autorestart=#true max-restarts=15 min-uptime-ms=1000 delay-ms=2000",
            "    stop-exit-codes 0 2",
            "    max-memory \"512M\"",
            "    cron \"0 3 * * *\"",
            "    log-timestamps #false",
            "    log-dir #null",
            "    env-file \"./.env\"",
        ] {
            assert!(text.contains(want), "{want} in\n{text}");
        }
        let file = d.join(infra::FILE_NAME);
        let parsed = check(&text, &file).unwrap();
        assert_eq!(parsed.processes[0].max_memory, Some(512 << 20));
        // Read back, the same answers come out.
        let again = Answers::from_config(&parsed.processes[0], &d);
        assert_eq!(compose(None, &[again], None), text);

        // Added to a file with comments, which stay; then one changed.
        let existing = format!("// keep me\n{text}// and me\n");
        let mut b = Answers::new("worker", &Candidate::new("./run.sh", &[], ""));
        b.autorestart = false;
        let added = compose(Some(&existing), &[b], None);
        assert!(added.starts_with(&existing), "{added}");
        assert!(
            added.contains("// and me\n\nprocess \"worker\" format=4"),
            "{added}"
        );
        assert_eq!(check(&added, &file).unwrap().processes.len(), 2);
        let mut changed_api = a;
        changed_api.max_memory = None;
        let changed = compose(Some(&added), &[changed_api], Some("api"));
        assert!(
            changed.contains("max-memory #null") && changed.contains("// and me"),
            "{changed}"
        );
        assert_eq!(check(&changed, &file).unwrap().processes.len(), 2);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn answers_are_checked_on_the_spot() {
        assert_eq!(parse_codes("0 2").unwrap(), [0, 2]);
        assert_eq!(parse_codes("0,2").unwrap(), [0, 2]);
        assert!(parse_codes("").unwrap().is_empty());
        assert!(parse_codes("x").is_err() && parse_codes("1 1").is_err());
        let d = project("exec");
        std::fs::write(d.join("tool"), "").unwrap();
        assert!(check_exec(&d, "./tool").is_ok());
        assert!(
            check_exec(&d, "tool")
                .unwrap_err()
                .contains("written ./tool")
        );
        assert!(check_exec(&d, "./missing").is_err());
        let cron = Cron::parse("0 3 * * *").unwrap();
        let runs = next_runs(&cron, 3);
        assert_eq!(runs.len(), 3);
        assert!(runs.iter().all(|r| r.ends_with("03:00")), "{runs:?}");
        let _ = std::fs::remove_dir_all(d);
    }
}
