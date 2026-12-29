//! `pm3 init`: writes a project file step by step, like `docker init`.
//!
//! It looks at the project to offer what to run (`package.json` scripts,
//! Python entry points, Cargo and Go binaries, executable scripts) and the
//! port it listens on, then asks at most seven questions, each with a
//! default: the name, what to run, whether it is a web application (its
//! port and a check that it answers), how many instances (more than one is
//! a cluster), whether a job runs on a schedule, and, when the dependencies
//! point at databases (pg, ioredis, psycopg, sqlx, ...), whether to add them
//! and back them up every night. The file is minimal,
//! with commented hints at the settings people add next. It shows the file
//! and the plan of `pm3 up --dry-run`, then writes it and starts it if
//! asked. `--add` adds an entity to a file that exists; the rest of it,
//! comments included, stays as it is.

use crate::tcp_connector::apply::{self, Infra, canonical};
use crate::tcp_connector::{Result, send_command, start};
use crate::ui;
use crate::utils::start_helpers::{has_path_separators, search_in_path};
use pm3_common::config::validate_proc_name;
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

/// The same check `pm3 up` makes of `exec`: a path is relative to the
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

/// One entity `pm3 init` writes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Entity {
    pub name: String,
    /// The command line, as `run` writes it.
    pub run: String,
    /// A web application's port: `PORT` in its variables.
    pub port: Option<u16>,
    /// More than one: a cluster.
    pub instances: u32,
    /// A job's schedule.
    pub schedule: Option<String>,
    /// `.env` is there.
    pub env_file: bool,
    /// Databases of the file it connects to.
    pub uses: Vec<String>,
}

/// A database the project's dependencies point at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Db {
    pub name: String,
    /// `postgres`, `mysql`, `mariadb`, `valkey`, `sqlite`.
    pub engine: &'static str,
    /// What gave it away: `pg in package.json`.
    pub why: String,
    pub backup: bool,
}

impl Db {
    pub fn render(&self) -> String {
        let mut s = format!(
            "database {} {{
",
            quote(&self.name)
        );
        let engine = match self.engine {
            "postgres" => "postgres 18",
            "mysql" => "mysql 8.4",
            "mariadb" => "mariadb 11.8",
            "valkey" => "valkey 9",
            other => other,
        };
        s.push_str(&format!(
            "    engine {}
",
            quote(engine)
        ));
        if self.engine == "sqlite" {
            s.push_str("    file \"data/app.db\"\n");
        }
        if self.backup {
            s.push_str("    backup \"0 3 * * *\"\n");
        } else {
            s.push_str("    // backup \"0 3 * * *\"\n");
        }
        s.push_str("}\n");
        s
    }
}

/// Databases the project's dependencies and `.env.example` point at, one
/// per engine.
pub fn detect_databases(dir: &Path) -> Vec<(&'static str, String)> {
    let mut found: Vec<(&'static str, String)> = Vec::new();
    let mut add = |engine: &'static str, why: String| {
        if !found.iter().any(|(e, _)| *e == engine) {
            found.push((engine, why));
        }
    };
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    if let Some(pkg) = read_json(&dir.join("package.json")) {
        let mut deps: Vec<String> = Vec::new();
        for section in ["dependencies", "devDependencies"] {
            if let Some(o) = pkg[section].as_object() {
                deps.extend(o.keys().cloned());
            }
        }
        for d in &deps {
            let engine = match d.as_str() {
                "pg" | "postgres" | "pg-promise" => Some("postgres"),
                "mysql2" | "mysql" => Some("mysql"),
                "mariadb" => Some("mariadb"),
                "ioredis" | "redis" => Some("valkey"),
                "better-sqlite3" | "sqlite3" => Some("sqlite"),
                "prisma" | "@prisma/client" => {
                    let schema = read("prisma/schema.prisma");
                    let provider = schema
                        .lines()
                        .map(str::trim)
                        .find(|l| l.starts_with("provider") && !l.contains("prisma-client"))
                        .unwrap_or_default()
                        .to_string();
                    if provider.contains("postgres") {
                        Some("postgres")
                    } else if provider.contains("mysql") {
                        Some("mysql")
                    } else if provider.contains("sqlite") {
                        Some("sqlite")
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(e) = engine {
                add(e, format!("{d} in package.json"));
            }
        }
    }
    let python = format!("{}\n{}", read("requirements.txt"), read("pyproject.toml")).to_lowercase();
    for (pkg, engine) in [
        ("psycopg", "postgres"),
        ("asyncpg", "postgres"),
        ("pymysql", "mysql"),
        ("mysqlclient", "mysql"),
        ("redis", "valkey"),
    ] {
        if python.contains(pkg) {
            add(engine, format!("{pkg} in the Python dependencies"));
        }
    }
    let cargo = read("Cargo.toml");
    if let Some(line) = cargo.lines().find(|l| l.trim_start().starts_with("sqlx")) {
        for (feature, engine) in [
            ("postgres", "postgres"),
            ("mysql", "mysql"),
            ("sqlite", "sqlite"),
        ] {
            if line.contains(&format!("\"{feature}\"")) {
                add(engine, "sqlx in Cargo.toml".into());
            }
        }
    }
    for (krate, engine) in [
        ("redis", "valkey"),
        ("rusqlite", "sqlite"),
        ("tokio-postgres", "postgres"),
    ] {
        if cargo.lines().any(|l| {
            l.trim_start().starts_with(&format!("{krate} "))
                || l.trim_start().starts_with(&format!("{krate}="))
        }) {
            add(engine, format!("{krate} in Cargo.toml"));
        }
    }
    for line in read(".env.example").lines() {
        let Some((_, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        let engine = if value.starts_with("postgres://") || value.starts_with("postgresql://") {
            "postgres"
        } else if value.starts_with("mysql://") {
            "mysql"
        } else if value.starts_with("mariadb://") {
            "mariadb"
        } else if value.starts_with("redis://") || value.starts_with("valkey://") {
            "valkey"
        } else {
            continue;
        };
        add(engine, ".env.example".into());
    }
    let order = ["postgres", "mysql", "mariadb", "valkey", "sqlite"];
    found.sort_by_key(|(e, _)| order.iter().position(|o| o == e));
    found
}

/// Names for the databases found: db, cache, local.
fn name_databases(found: &[(&'static str, String)], taken: &[String], backup: bool) -> Vec<Db> {
    let mut taken = taken.to_vec();
    found
        .iter()
        .map(|(engine, why)| {
            let base = match *engine {
                "valkey" => "cache",
                "sqlite" => "local",
                _ => "db",
            };
            let name = free_name(base, &taken);
            taken.push(name.clone());
            Db {
                name,
                engine,
                why: why.clone(),
                backup,
            }
        })
        .collect()
}

/// A KDL string.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

impl Entity {
    pub fn kind(&self) -> &'static str {
        if self.schedule.is_some() {
            "job"
        } else if self.instances > 1 {
            "cluster"
        } else {
            "process"
        }
    }

    /// The block, with commented hints at what else it can say.
    pub fn render(&self) -> String {
        let mut s = format!("{} {} {{\n", self.kind(), quote(&self.name));
        let mut line = |text: String| {
            s.push_str("    ");
            s.push_str(&text);
            s.push('\n');
        };
        line(format!("run {}", quote(&self.run)));
        if let Some(schedule) = &self.schedule {
            line(format!("schedule {}", quote(schedule)));
        }
        if self.instances > 1 {
            line(format!("instances {}", self.instances));
        }
        if let Some(port) = self.port {
            line(format!("port {port}"));
            line("health \"tcp:{port}\"".into());
            line("// when it answers /health: health \"http://127.0.0.1:{port}/health\"".into());
        }
        if self.env_file {
            line("env-file \".env\"".into());
        } else {
            line("// env-file \".env\"".into());
        }
        if self.schedule.is_some() {
            line("// timeout \"1h\"".into());
            line("// retries 2".into());
        } else {
            line("// max-memory \"512M\"".into());
        }
        if !self.uses.is_empty() {
            let names: Vec<String> = self.uses.iter().map(|u| quote(u)).collect();
            line(format!("uses {}", names.join(" ")));
        } else if self.schedule.is_none() {
            line("// uses \"db\"".into());
        }
        s.push_str("}\n");
        s
    }
}

/// A new project file.
pub fn compose(project: &str, entities: &[Entity], dbs: &[Db]) -> String {
    let mut out = format!(
        "// pm3 up starts this project, pm3 down stops it; pm3 check shows every setting.\n\
         project {}\n",
        quote(project)
    );
    for d in dbs {
        out.push('\n');
        out.push_str(&d.render());
    }
    for e in entities {
        out.push('\n');
        out.push_str(&e.render());
    }
    out.push_str(
        "\n// Another one:\n\
         // process \"worker\" {\n\
         //     run \"python3 worker.py\"\n\
         // }\n",
    );
    out
}

/// `existing` with the entities added at its end.
pub fn append(existing: &str, entities: &[Entity], dbs: &[Db]) -> String {
    let mut out = existing.to_string();
    let blocks = dbs
        .iter()
        .map(Db::render)
        .chain(entities.iter().map(Entity::render));
    for block in blocks {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
        out.push_str(&block);
    }
    out
}

/// The digits right after `pattern` (and spaces, `=` or `:`) in `text`.
fn number_after(text: &str, pattern: &str) -> Option<u16> {
    let mut rest = text;
    while let Some(i) = rest.find(pattern) {
        rest = &rest[i + pattern.len()..];
        let digits: String = rest
            .trim_start_matches([' ', '=', ':', '"', '\''])
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if let Ok(port) = digits.parse::<u16>()
            && port >= 80
        {
            return Some(port);
        }
    }
    None
}

/// The port the project listens on, if it says: `PORT=` in `.env`,
/// `--port` in the command, `listen(3000)` or `port = 8000` in the code.
pub fn detect_port(dir: &Path, run: &str) -> Option<u16> {
    let env = std::fs::read_to_string(dir.join(".env")).unwrap_or_default();
    if let Some(p) = env.lines().find_map(|l| {
        l.trim()
            .strip_prefix("PORT=")
            .and_then(|v| v.trim_matches('"').parse().ok())
    }) {
        return Some(p);
    }
    if let Some(p) = number_after(run, "--port") {
        return Some(p);
    }
    let mut sources: Vec<String> = Vec::new();
    for word in split_command(run).unwrap_or_default() {
        if word.contains('.') && dir.join(&word).is_file() {
            sources.push(word);
        }
    }
    for f in [
        "server.js",
        "index.js",
        "app.js",
        "main.js",
        "main.py",
        "app.py",
        "server.py",
    ] {
        sources.push(f.into());
    }
    if let Some(pkg) = read_json(&dir.join("package.json")) {
        let start = pkg["scripts"]["start"].as_str().unwrap_or_default();
        if let Some(p) = number_after(start, "--port").or_else(|| number_after(start, "PORT=")) {
            return Some(p);
        }
    }
    sources.into_iter().find_map(|f| {
        let text = std::fs::read_to_string(dir.join(f)).ok()?;
        ["listen(", "port=", "port =", "PORT ||", "--port"]
            .iter()
            .find_map(|p| number_after(&text, p))
    })
}

/// The number of cores here.
fn cores() -> u32 {
    std::thread::available_parallelism().map_or(2, |n| n.get() as u32)
}

/// A name not in `taken`: `base`, `base-2`, ...
fn free_name(base: &str, taken: &[String]) -> String {
    let mut name = base.to_string();
    let mut n = 2;
    while taken.contains(&name) {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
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

fn cancelled(e: std::io::Error) -> ErrorReport {
    if e.kind() == std::io::ErrorKind::Interrupted {
        ErrorReport::new("cancelled; nothing was written")
    } else {
        ErrorReport::new("cannot ask on this terminal").detail("cause", e)
    }
}

/// Checks the whole text as `pm3 up` will read it.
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

/// The plan of `pm3 up --dry-run`, or why there is none.
fn dry_run(file: &Path, parsed: &infra::Parsed) -> std::result::Result<String, String> {
    let req = ApplyRequest {
        project: parsed.project.clone(),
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
        project: parsed.project.clone(),
        processes: parsed.processes.clone(),
        rewrite: None,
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
    let taken: Vec<String> = match &existing {
        Some(_) if !opts.add => {
            return Err(ErrorReport::new(format!("{} exists", file.display()))
                .hint("add an entity to it: pm3 init --add")
                .hint("or change it in an editor, then: pm3 up --dry-run"));
        }
        Some(text) => check(text, &file)
            .map_err(|r| {
                ErrorReport {
                    message: format!("{} is not valid; fix it first", file.display()),
                    ..r
                }
                .hint(format!("see every problem: pm3 check {}", file.display()))
            })?
            .processes
            .into_iter()
            .map(|p| p.proc_name)
            .collect(),
        None => Vec::new(),
    };
    let candidates = detect(&dir);
    let dir_name = dir
        .file_name()
        .map(|n| start::default_proc_name(&n.to_string_lossy()))
        .unwrap_or_else(|| "app".into());
    if opts.yes {
        return defaults(
            &file,
            existing.as_deref(),
            &taken,
            &candidates,
            &dir,
            &dir_name,
        );
    }
    let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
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
        &taken,
        &candidates,
        &dir_name,
    )
    .map_err(cancelled)?
}

/// `--yes`: the first thing that can be run, its port if the project says
/// one, then `pm3 up`.
fn defaults(
    file: &Path,
    existing: Option<&str>,
    taken: &[String],
    candidates: &[Candidate],
    dir: &Path,
    dir_name: &str,
) -> Result<()> {
    let run = candidates.first().ok_or_else(|| {
        ErrorReport::new("found nothing to run here")
            .detail("looked for", "package.json, pyproject.toml, requirements.txt, *.py, Cargo.toml, go.mod, executable *.sh")
            .hint("run pm3 init in a terminal and type the command")
    })?;
    let entity = Entity {
        name: free_name(dir_name, taken),
        run: run.line(),
        port: detect_port(dir, &run.line()),
        instances: 1,
        schedule: None,
        env_file: dir.join(".env").is_file(),
        uses: Vec::new(),
    };
    let text = match existing {
        Some(text) => append(text, std::slice::from_ref(&entity), &[]),
        None => compose(dir_name, std::slice::from_ref(&entity), &[]),
    };
    let found = detect_databases(dir);
    check(&text, file)?;
    write(file, &text)?;
    if !ui::json() {
        println!(
            "{} {} written: {} {} ({})",
            ui::paint(ui::ok_mark(), crossterm::style::Color::Green),
            file.display(),
            entity.kind(),
            entity.name,
            entity.run
        );
        if !found.is_empty() {
            let engines: Vec<&str> = found.iter().map(|(e, _)| *e).collect();
            println!(
                "{}",
                ui::dim(format!(
                    "found {} in the dependencies; pm3 init --add (without --yes) adds them as databases",
                    engines.join(", ")
                ))
            );
        }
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

/// "What to run?": one of `candidates` or a typed command.
fn ask_command(dir: &Path, candidates: &[Candidate], title: &str) -> std::io::Result<String> {
    const CUSTOM: usize = usize::MAX;
    if !candidates.is_empty() {
        let mut select = cliclack::select(title);
        for (i, c) in candidates.iter().enumerate() {
            select = select.item(i, c.line(), &c.from);
        }
        let picked = select.item(CUSTOM, "Own command…", "type it").interact()?;
        if picked != CUSTOM {
            return Ok(candidates[picked].line());
        }
    }
    let check_dir = dir.to_path_buf();
    let line: String = cliclack::input(if candidates.is_empty() {
        title
    } else {
        "Command"
    })
    .placeholder("node server.js")
    .validate(move |s: &String| {
        let words = split_command(s)?;
        check_exec(&check_dir, &words[0])
    })
    .interact()?;
    Ok(line.trim().to_string())
}

/// The questions; at most seven, each with a default.
fn interview(
    file: &Path,
    dir: &Path,
    existing: Option<&str>,
    taken: &[String],
    candidates: &[Candidate],
    dir_name: &str,
) -> std::io::Result<Result<()>> {
    cliclack::set_theme(ConsoleFonts);
    cliclack::intro("pm3 init")?;
    let shown = file
        .strip_prefix(std::env::current_dir().unwrap_or_default())
        .unwrap_or(file);
    if candidates.is_empty() {
        cliclack::log::remark(
            "found no package.json, Python, Cargo or Go project, or executable script here; type the command",
        )?;
    }

    // 1. The name: the project's in a new file, the entity's with --add.
    let adding = existing.is_some();
    let taken_names = taken.to_vec();
    let name: String = cliclack::input(if adding { "Name" } else { "Project name" })
        .default_input(&free_name(dir_name, taken))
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

    // 2. What to run.
    let run = ask_command(dir, candidates, "What to run?")?;

    // 3. A web application: its port, and a check that it answers.
    let found = detect_port(dir, &run);
    let web = cliclack::select("Is it a web application?")
        .item(true, "Yes", "it listens on a port")
        .item(false, "No", "")
        .initial_value(found.is_some())
        .interact()?;
    let port = if web {
        let text: String = cliclack::input("Port")
            .default_input(&found.unwrap_or(3000).to_string())
            .validate(|s: &String| match s.trim().parse::<u16>() {
                Ok(p) if p > 0 => Ok(()),
                _ => Err("a port from 1 to 65535".to_string()),
            })
            .interact()?;
        text.trim().parse().ok()
    } else {
        None
    };

    // 4. How many copies: more than one is a cluster.
    // At least two: the same value twice would make one item of two.
    let n = cores().max(2);
    const OWN: u32 = 0;
    let picked = cliclack::select("How many instances?")
        .item(1u32, "One", "")
        .item(n, format!("One per core ({n})"), "a cluster")
        .item(OWN, "Other…", "")
        .interact()?;
    let instances = if picked == OWN {
        let text: String = cliclack::input("Instances")
            .default_input("2")
            .validate(|s: &String| match s.trim().parse::<u32>() {
                Ok(n) if (1..=pm3_common::config::MAX_INSTANCES).contains(&n) => Ok(()),
                _ => Err(format!(
                    "a whole number from 1 to {}",
                    pm3_common::config::MAX_INSTANCES
                )),
            })
            .interact()?;
        text.trim().parse().unwrap_or(1)
    } else {
        picked
    };
    if instances > 1 && port.is_some() {
        cliclack::log::remark(
            "each instance gets its own port: PORT is the port + the instance number",
        )?;
    }
    let mut entities = vec![Entity {
        name: name.clone(),
        run,
        port,
        instances,
        schedule: None,
        env_file: dir.join(".env").is_file(),
        uses: Vec::new(),
    }];

    // 5. A job on a schedule.
    const NIGHTLY: &str = "0 3 * * *";
    let schedule = cliclack::select("Also a job on a schedule?")
        .item(String::new(), "No", "")
        .item(NIGHTLY.to_string(), "Every night at 03:00", NIGHTLY)
        .item(
            "own".to_string(),
            "Own schedule…",
            "cron, @hourly, @every 10m",
        )
        .interact()?;
    if !schedule.is_empty() {
        let schedule = if schedule == "own" {
            let text: String = cliclack::input("Schedule (server time)")
                .placeholder("30 4 * * 1-5")
                .validate(|s: &String| Cron::parse(s).map(|_| ()))
                .interact()?;
            text.trim().to_string()
        } else {
            schedule
        };
        if let Ok(cron) = Cron::parse(&schedule) {
            cliclack::log::remark(format!("next runs: {}", next_runs(&cron, 3).join(" · ")))?;
        }
        let run = ask_command(dir, &[], "What does the job run?")?;
        let mut taken: Vec<String> = taken.to_vec();
        taken.push(name.clone());
        entities.push(Entity {
            name: free_name(
                if schedule == NIGHTLY {
                    "nightly"
                } else {
                    "scheduled"
                },
                &taken,
            ),
            run,
            port: None,
            instances: 1,
            schedule: Some(schedule),
            env_file: dir.join(".env").is_file(),
            uses: Vec::new(),
        });
    }

    // 6. Databases the dependencies point at; 7. a nightly backup of them.
    let mut dbs = Vec::new();
    let found = detect_databases(dir);
    if !found.is_empty() {
        let engines: Vec<&str> = found.iter().map(|(e, _)| *e).collect();
        let why: Vec<&str> = found.iter().map(|(_, w)| w.as_str()).collect();
        let add = cliclack::select(format!(
            "Found {}: add as databases?",
            engines.join(" and ")
        ))
        .item(
            true,
            "Yes",
            "pm3 installs and runs them; the app gets DATABASE_URL",
        )
        .item(false, "No", "")
        .initial_value(true)
        .interact()?;
        if add {
            cliclack::log::remark(format!("from: {}", why.join(", ")))?;
            let backup = cliclack::select("Back them up every night at 03:00?")
                .item(false, "No", "add a backup block later")
                .item(true, "Yes", "kept here, 7 copies")
                .initial_value(false)
                .interact()?;
            let mut all_taken: Vec<String> = taken.to_vec();
            all_taken.extend(entities.iter().map(|e| e.name.clone()));
            dbs = name_databases(&found, &all_taken, backup);
            let names: Vec<String> = dbs.iter().map(|d| d.name.clone()).collect();
            for e in entities.iter_mut() {
                e.uses = names.clone();
            }
        }
    }

    let text = match existing {
        Some(text) => append(text, &entities, &dbs),
        None => compose(&name, &entities, &dbs),
    };
    let parsed = match check(&text, file) {
        Ok(parsed) => parsed,
        Err(report) => {
            cliclack::outro_cancel(&report.message)?;
            return Ok(Err(report));
        }
    };
    cliclack::note(shown.display(), text.trim_end())?;
    match dry_run(file, &parsed) {
        Ok(plan) => cliclack::note("pm3 up --dry-run", plan)?,
        Err(why) => cliclack::log::warning(format!("no plan: {why}"))?,
    }
    let next = cliclack::select("What next?")
        .item(Next::Apply, "Start it now (pm3 up)", "")
        .item(Next::Write, format!("Only write {}", shown.display()), "")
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
            "{} written · start it with: pm3 up",
            shown.display()
        ))?;
        return Ok(Ok(()));
    }
    cliclack::outro(format!("{} written · starting", shown.display()))?;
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
    fn answers_become_a_minimal_project_file() {
        let d = project("answers");
        std::fs::write(d.join("run.sh"), "").unwrap();
        std::fs::write(d.join(".env"), "").unwrap();
        std::fs::write(d.join("backup.sh"), "").unwrap();
        let file = d.join("infra.pm3.kdl");
        let web = Entity {
            name: "shop".into(),
            run: "./run.sh --name \"a b\"".into(),
            port: Some(3000),
            instances: 4,
            schedule: None,
            env_file: true,
            uses: vec!["db".into()],
        };
        let job = Entity {
            name: "nightly".into(),
            run: "./backup.sh".into(),
            port: None,
            instances: 1,
            schedule: Some("0 3 * * *".into()),
            env_file: false,
            uses: Vec::new(),
        };
        let db = Db {
            name: "db".into(),
            engine: "postgres",
            why: "pg in package.json".into(),
            backup: true,
        };
        let text = compose("shop", &[web, job.clone()], &[db]);
        for want in [
            "project \"shop\"\n",
            "cluster \"shop\" {\n    run \"./run.sh --name \\\"a b\\\"\"\n    instances 4\n    port 3000\n    health \"tcp:{port}\"\n",
            "    env-file \".env\"\n",
            "job \"nightly\" {\n    run \"./backup.sh\"\n    schedule \"0 3 * * *\"\n    // env-file \".env\"\n",
            "database \"db\" {\n    engine \"postgres 18\"\n    backup \"0 3 * * *\"\n}\n",
            "    uses \"db\"\n",
        ] {
            assert!(text.contains(want), "{want} in\n{text}");
        }
        let parsed = check(&text, &file).unwrap();
        assert_eq!(parsed.project, "shop");
        assert_eq!(parsed.processes.len(), 3);
        let web = parsed
            .processes
            .iter()
            .find(|p| p.proc_name == "shop")
            .unwrap();
        assert_eq!(web.instances, 4);
        assert_eq!(web.exec_args, ["--name", "a b"]);

        // --add: the file stays as it is, the entity goes at its end.
        let mut more = job;
        more.name = "nightly-2".into();
        let added = append(&text, &[more], &[]);
        assert!(added.starts_with(&text), "{added}");
        assert_eq!(check(&added, &file).unwrap().processes.len(), 4);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn databases_are_found_in_the_dependencies() {
        let d = project("dbs");
        std::fs::write(
            d.join("package.json"),
            r#"{"dependencies": {"pg": "8", "ioredis": "5", "express": "4"}}"#,
        )
        .unwrap();
        std::fs::write(
            d.join(".env.example"),
            "DATABASE_URL=postgres://x\nQ=mysql://y\n",
        )
        .unwrap();
        let found = detect_databases(&d);
        let engines: Vec<&str> = found.iter().map(|(e, _)| *e).collect();
        assert_eq!(engines, ["postgres", "mysql", "valkey"]);
        let dbs = name_databases(&found, &["db".into()], false);
        let names: Vec<&str> = dbs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["db-2", "db-3", "cache"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_port_is_found_where_projects_say_it() {
        let d = project("port");
        assert_eq!(detect_port(&d, "node server.js"), None);
        assert_eq!(detect_port(&d, "uvicorn app:app --port 8000"), Some(8000));
        std::fs::write(d.join("server.js"), "app.listen(4000, () => {})").unwrap();
        assert_eq!(detect_port(&d, "node server.js"), Some(4000));
        std::fs::write(d.join(".env"), "A=1\nPORT=5000\n").unwrap();
        assert_eq!(detect_port(&d, "node server.js"), Some(5000));
        assert_eq!(number_after("x --port=8080 y", "--port"), Some(8080));
        assert_eq!(number_after("listen(8)", "listen("), None);
        assert_eq!(free_name("web", &["web".into(), "web-2".into()]), "web-3");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn answers_are_checked_on_the_spot() {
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
