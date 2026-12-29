//! `infra.pm3.kdl`: one project, in its repository (see [`crate::format`]
//! for the blocks).
//!
//! ```kdl
//! project "shop" {
//!     env-file ".env"
//! }
//!
//! process "api" {
//!     run "node server.js"
//! }
//! ```
//!
//! The `project` line is optional: the project is then named after the
//! file's directory. Its `env-file` gives every entity its variables; an
//! entity's own `env-file` goes on top of it.
//!
//! `cwd` (by default the file's directory), `env-file`, `log-dir` and a
//! program with a slash are relative to the file's directory; a program
//! without one is a command, looked up in PATH.
//!
//! With `--env NAME`, `env-file "X"` means the file `X.NAME` instead of `X`.
//! It must exist; the two are never merged.
//!
//! Project files of pm3 0.5 to 0.6.1 (`process "x" format=3|4 { ... }`) are
//! still read, by the older reader; `pm3 up` and `pm3 apply` then write the
//! file anew in the current form.

use crate::config::{Kind, ProcessConfig, validate_proc_name};
use crate::format::{Mode, to_project_block};
use crate::kdl_config::{
    Ctx, FORMAT, Layout, Problem, RESTART, RESTART_3, Reader, parse_document, quote,
};
use kdl::KdlNode;
use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};

/// The file `pm3 up`, `apply` and `export` use when none is named.
pub const FILE_NAME: &str = "infra.pm3.kdl";

/// Settings of a `format=4` block (pm3 0.6).
const SETTINGS_4: &[&str] = &[
    "exec",
    "args",
    "cwd",
    "active",
    "restart",
    "stop-exit-codes",
    "kill-timeout-ms",
    "max-memory",
    "cron",
    "max-log-size-mb",
    "log-timestamps",
    "log-dir",
    "env-file",
];

/// Settings of a `format=3` block (pm3 0.5).
const SETTINGS_3: &[&str] = &[
    "exec",
    "args",
    "cwd",
    "active",
    "restart",
    "kill-timeout-ms",
    "max-log-size-mb",
    "env-file",
];

/// A whole project file, read and checked.
#[derive(Debug)]
pub struct Parsed {
    /// The project's name: its `project` line, or the directory's name.
    pub project: String,
    /// The project's own env file, resolved.
    pub env_file: Option<PathBuf>,
    /// Every entity with absolute paths, the variables of its env files in
    /// `env`, the file and the project as its owner.
    pub processes: Vec<ProcessConfig>,
    /// Which reader took the file.
    pub reader: Reader,
    /// The paths of each entity as the file writes them, and the project's
    /// env file: to write the file anew ([`Parsed::render`]).
    written: Vec<Written>,
    written_env: Option<PathBuf>,
}

#[derive(Debug, Clone)]
struct Written {
    exec: PathBuf,
    cwd: Option<PathBuf>,
    env_file: Option<PathBuf>,
    log_dir: Option<PathBuf>,
    database: Option<crate::database::DbSettings>,
}

impl Parsed {
    /// Read by the older reader: should be written anew.
    pub fn older(&self) -> bool {
        self.reader == Reader::Older
    }

    /// The file in the current form, with every path as it was written.
    pub fn render(&self) -> String {
        let entities: Vec<ProcessConfig> = self
            .processes
            .iter()
            .zip(&self.written)
            .map(|(cfg, w)| {
                let mut cfg = cfg.clone();
                cfg.env.clear();
                cfg.exec_name = w.exec.clone();
                cfg.exec_dir = w.cwd.clone().unwrap_or_else(|| PathBuf::from("."));
                cfg.env_file = w.env_file.clone();
                cfg.log_dir = w.log_dir.clone();
                cfg.database = w.database.clone();
                cfg
            })
            .collect();
        render(Some(&self.project), self.written_env.as_deref(), &entities)
    }
}

/// Where a file is read from, and how.
pub struct Source<'a> {
    /// The project file itself: absolute, symlinks resolved.
    pub file: &'a Path,
    /// `--env NAME`.
    pub env: Option<&'a str>,
    /// Finds a command in PATH.
    pub which: &'a dyn Fn(&str) -> Option<PathBuf>,
}

/// `--env` names end up in file names: letters, digits, `.`, `_`, `-`.
pub fn validate_env_name(name: &str) -> Result<(), String> {
    validate_proc_name(name).map_err(|_| {
        format!("'{name}' is not an environment name (letters, digits, '.', '_', '-')")
    })
}

/// Resolves `.` and `..` without touching the disk.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            // `..` of the root is the root.
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// `X` and `--env NAME` → `X.NAME`.
fn variant(file: &Path, env: &str) -> PathBuf {
    let mut name = file.as_os_str().to_os_string();
    name.push(".");
    name.push(env);
    PathBuf::from(name)
}

/// The name a project gets from the directory of its file.
pub fn default_project(file: &Path) -> Option<String> {
    let name = file.parent()?.file_name()?.to_str()?;
    validate_proc_name(name).ok()?;
    Some(name.to_string())
}

/// A block as read, by either reader.
struct Read<'n> {
    node: &'n KdlNode,
    cfg: ProcessConfig,
    nodes: HashMap<&'n str, &'n KdlNode>,
    has_cwd: bool,
}

/// The `project` line: its name and env file as written.
struct Head<'n> {
    node: &'n KdlNode,
    name: Option<String>,
    env_file: Option<(PathBuf, &'n KdlNode)>,
}

fn project_head<'n>(ctx: &Ctx, node: &'n KdlNode, problems: &mut Vec<Problem>) -> Head<'n> {
    let mut head = Head {
        node,
        name: None,
        env_file: None,
    };
    match ctx.entries(node, &[]) {
        Ok(values) => match values.as_slice() {
            [] => {}
            [v] => match v.as_string() {
                Some(name) => head.name = Some(name.to_string()),
                None => problems
                    .push(ctx.err(node, "the project name must be a string: project \"shop\"")),
            },
            _ => problems.push(ctx.err(node, "'project' takes one name: project \"shop\"")),
        },
        Err(e) => problems.push(e),
    }
    if let Some(name) = &head.name
        && let Err(e) = validate_proc_name(name)
    {
        problems.push(ctx.err(node, format!("project: {e}")));
    }
    let mut seen = false;
    for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
        match child.name().value() {
            "env-file" if seen => problems.push(ctx.err(child, "'env-file' is given twice")),
            "env-file" => {
                seen = true;
                match ctx.optional_path(child) {
                    Ok(Some(p)) => head.env_file = Some((p, child)),
                    Ok(None) => {}
                    Err(e) => problems.push(e),
                }
            }
            other => problems.push(ctx.err(
                child,
                format!("unknown project setting '{other}'; a project takes: env-file"),
            )),
        }
    }
    head
}

/// The blocks by the current reader.
fn read_current<'n>(
    ctx: &Ctx,
    nodes: &'n [KdlNode],
    problems: &mut Vec<Problem>,
) -> (Option<Head<'n>>, Vec<Read<'n>>) {
    let mut head: Option<Head> = None;
    let mut all = Vec::new();
    for node in nodes {
        if node.name().value() == "project" {
            let h = project_head(ctx, node, problems);
            if let Some(first) = &head {
                problems.push(ctx.err(
                    node,
                    format!(
                        "a second 'project' line (the first is on line {}); one file is one project",
                        ctx.err(first.node, "").line
                    ),
                ));
            } else {
                head = Some(h);
            }
            continue;
        }
        let (kind, name) = match ctx.entity_head(node, Mode::Project) {
            Ok((kind, name, _)) => (kind, name),
            Err(e) => {
                problems.push(e);
                continue;
            }
        };
        let b = ctx.entity(node, kind, name, Mode::Project, problems);
        all.push(Read {
            node,
            cfg: b.cfg,
            nodes: b.nodes,
            has_cwd: b.has_cwd,
        });
    }
    (head, all)
}

/// The blocks by the older reader (`format=3|4`), if it takes all of them.
fn read_older<'n>(ctx: &Ctx, nodes: &'n [KdlNode]) -> Result<Vec<Read<'n>>, Vec<Problem>> {
    let mut problems = Vec::new();
    let mut all = Vec::new();
    for node in nodes {
        let name = match ctx.process_name(node) {
            Ok(name) => name,
            Err(e) => {
                problems.push(e);
                continue;
            }
        };
        let layout = match ctx.format(node) {
            Ok(Some(FORMAT)) => Layout {
                settings: SETTINGS_4,
                optional: &[],
                restart: RESTART,
            },
            Ok(Some(3)) => Layout {
                settings: SETTINGS_3,
                optional: &[],
                restart: RESTART_3,
            },
            Ok(_) => {
                problems.push(ctx.err(node, "not format=3 or format=4"));
                continue;
            }
            Err(e) => {
                problems.push(e);
                continue;
            }
        };
        if Ctx::property(node, "id").is_some() {
            problems.push(ctx.err(node, "id= in a project file"));
        }
        let b = ctx.block(node, name, &layout, &mut problems);
        all.push(Read {
            node,
            cfg: b.cfg,
            nodes: b.nodes,
            has_cwd: true,
        });
    }
    if problems.is_empty() {
        Ok(all)
    } else {
        Err(problems)
    }
}

/// Reads an env file (or its `--env` variant).
fn read_env(
    written: &Path,
    dir: &Path,
    env: Option<&str>,
) -> (PathBuf, Result<BTreeMap<String, String>, String>) {
    let base = normalize(&dir.join(written));
    let path = match env {
        Some(env) => variant(&base, env),
        None => base,
    };
    let vars = match std::fs::read_to_string(&path) {
        Ok(text) => {
            crate::envfile::parse(&text).map_err(|e| format!("env file {}: {e}", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let why = match env {
                Some(env) => format!(" (--env {env} of \"{}\")", written.display()),
                None => String::new(),
            };
            Err(format!("env file {} does not exist{why}", path.display()))
        }
        Err(e) => Err(format!("cannot read env file {}: {e}", path.display())),
    };
    (path, vars)
}

/// Reads a whole project file, or reports every problem there is, in the
/// order of the lines. Programs, directories and env files must exist.
pub fn parse(text: &str, source: &Source) -> Result<Parsed, Vec<Problem>> {
    let doc = parse_document(text).map_err(|e| vec![e])?;
    let ctx = Ctx { text };
    let mut problems = Vec::new();
    let (head, mut blocks) = read_current(&ctx, doc.nodes(), &mut problems);
    let mut reader = Reader::Current;
    if !problems.is_empty() {
        let looks_old = doc
            .nodes()
            .iter()
            .any(|n| Ctx::property(n, "format").is_some());
        match read_older(&ctx, doc.nodes()) {
            Ok(old) if looks_old => {
                problems.clear();
                blocks = old;
                reader = Reader::Older;
            }
            _ if looks_old => {
                problems.push(Problem {
                    line: 1,
                    message: "nor is it a project file of pm3 0.5 to 0.6.1 (every block format=3 or format=4, every setting of its version present)".into(),
                });
                problems.sort_by_key(|p| p.line);
                return Err(problems);
            }
            // The current format with mistakes: check the rest as well.
            _ => {}
        }
    }
    let head = if reader == Reader::Current {
        head
    } else {
        None
    };

    let dir = source.file.parent().unwrap_or(source.file).to_path_buf();
    let project = match head.as_ref().and_then(|h| h.name.clone()) {
        Some(name) => name,
        None => match default_project(source.file) {
            Some(name) => name,
            None => {
                problems.push(Problem {
                    line: 1,
                    message: format!(
                        "the directory's name is no project name; name the project at the top: project \"NAME\" ({})",
                        dir.display()
                    ),
                });
                "project".into()
            }
        },
    };
    // The project's env file comes first; an entity's own goes on top.
    let mut project_env = BTreeMap::new();
    let mut project_env_file = None;
    if let Some((written, node)) = head.as_ref().and_then(|h| h.env_file.as_ref()) {
        let (path, vars) = read_env(written, &dir, source.env);
        match vars {
            Ok(vars) => project_env = vars,
            Err(e) => problems.push(ctx.err(node, format!("project: {e}"))),
        }
        project_env_file = Some(path);
    }

    let mut lines: HashMap<String, usize> = HashMap::new();
    let mut log_dirs: HashMap<PathBuf, String> = HashMap::new();
    let mut all = Vec::new();
    let mut written = Vec::new();
    for b in &mut blocks {
        written.push(Written {
            exec: b.cfg.exec_name.clone(),
            cwd: b.has_cwd.then(|| b.cfg.exec_dir.clone()),
            env_file: b.cfg.env_file.clone(),
            log_dir: b.cfg.log_dir.clone(),
            database: b.cfg.database.clone(),
        });
        resolve(&ctx, b, source, &dir, &mut problems);
        let cfg = &mut b.cfg;
        cfg.project = Some(project.clone());
        let mut env = project_env.clone();
        env.extend(std::mem::take(&mut cfg.env));
        cfg.env = env;
        if cfg.env_file.is_none() {
            cfg.env_file = project_env_file.clone();
        }
        if let Some(d) = &cfg.log_dir
            && let Some(other) = log_dirs.insert(d.clone(), cfg.proc_name.clone())
            && other != cfg.proc_name
        {
            problems.push(ctx.err(
                b.node,
                format!(
                    "{}: log-dir {} is also the log-dir of \"{other}\"; each needs its own",
                    cfg.proc_name,
                    d.display()
                ),
            ));
        }
        let line = ctx.err(b.node, "").line;
        if let Some(first) = lines.insert(cfg.proc_name.clone(), line) {
            problems.push(ctx.err(
                b.node,
                format!("\"{}\" is already defined on line {first}", cfg.proc_name),
            ));
        }
        all.push(b.cfg.clone());
    }
    for b in &blocks {
        let block = crate::format::Block {
            cfg: b.cfg.clone(),
            nodes: b.nodes.clone(),
            has_cwd: b.has_cwd,
        };
        problems.extend(ctx.invalid(b.node, &block).into_iter().filter(|p| {
            !p.message.starts_with("exec_") && !p.message.contains("must be an absolute path")
        }));
    }
    problems.extend(cross_checks(&ctx, &blocks));
    if blocks.is_empty() {
        problems.push(Problem {
            line: 1,
            message: "no process, job, cluster or database in the file".into(),
        });
    }
    if problems.is_empty() {
        Ok(Parsed {
            project,
            env_file: project_env_file,
            processes: all,
            reader,
            written,
            written_env: head
                .as_ref()
                .and_then(|h| h.env_file.as_ref())
                .map(|(p, _)| p.clone()),
        })
    } else {
        problems.sort_by_key(|p| p.line);
        problems.dedup();
        Err(problems)
    }
}

/// What concerns several entities: dependencies and ports.
fn cross_checks(ctx: &Ctx, blocks: &[Read]) -> Vec<Problem> {
    let mut problems = Vec::new();
    let names: Vec<&str> = blocks.iter().map(|b| b.cfg.proc_name.as_str()).collect();
    for b in blocks {
        for d in &b.cfg.depends_on {
            if !names.contains(&d.as_str()) {
                let at = b.nodes.get("depends-on").copied().unwrap_or(b.node);
                let mut msg = format!(
                    "{}: depends-on \"{d}\", which is not in this file",
                    b.cfg.proc_name
                );
                if let Some(near) = crate::suggest::closest(d, names.iter().copied()) {
                    msg.push_str(&format!(" (did you mean \"{near}\"?)"));
                }
                problems.push(ctx.err(at, msg));
            }
        }
    }
    for b in blocks {
        let at = b.nodes.get("uses").copied().unwrap_or(b.node);
        let mut given: HashMap<String, String> = HashMap::new();
        for u in &b.cfg.uses {
            let Some(db) = blocks.iter().find(|o| o.cfg.proc_name == u.name) else {
                let mut msg = format!(
                    "{}: uses \"{}\", which is not in this file",
                    b.cfg.proc_name, u.name
                );
                let dbs = blocks
                    .iter()
                    .filter(|o| o.cfg.kind == Kind::Database)
                    .map(|o| o.cfg.proc_name.as_str());
                if let Some(near) = crate::suggest::closest(&u.name, dbs) {
                    msg.push_str(&format!(" (did you mean \"{near}\"?)"));
                }
                problems.push(ctx.err(at, msg));
                continue;
            };
            let Some(settings) = &db.cfg.database else {
                problems.push(ctx.err(
                    at,
                    format!(
                        "{}: uses \"{}\", which is a {}, not a database (to wait for it, write depends-on)",
                        b.cfg.proc_name, u.name, db.cfg.kind
                    ),
                ));
                continue;
            };
            for var in crate::database::var_names(settings.engine, u.env.as_deref()) {
                if let Some(other) = given.insert(var.clone(), u.name.clone()) {
                    problems.push(ctx.err(
                        at,
                        format!(
                            "{}: uses \"{other}\" and \"{}\" both set {var}; name one: uses \"{}\" env=\"ANALYTICS_URL\"",
                            b.cfg.proc_name, u.name, u.name
                        ),
                    ));
                }
            }
        }
    }
    // Two databases cannot share a data directory or a file.
    let mut stores: HashMap<PathBuf, &str> = HashMap::new();
    for b in blocks {
        let Some(db) = &b.cfg.database else { continue };
        for (key, path) in [("data", &db.data), ("file", &db.file)] {
            if let Some(path) = path
                && let Some(other) = stores.insert(path.clone(), &b.cfg.proc_name)
            {
                let at = b.nodes.get(key).copied().unwrap_or(b.node);
                problems.push(ctx.err(
                    at,
                    format!(
                        "{}: {key} {} is also that of \"{other}\"; each database needs its own",
                        b.cfg.proc_name,
                        path.display()
                    ),
                ));
            }
        }
    }
    let all_deps: Vec<(String, Vec<String>)> = blocks
        .iter()
        .map(|b| (b.cfg.proc_name.clone(), b.cfg.dependencies()))
        .collect();
    let deps: HashMap<&str, &[String]> = all_deps
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect();
    if let Some(cycle) = find_cycle(&deps)
        && let Some(b) = blocks.iter().find(|b| b.cfg.proc_name == cycle[0])
    {
        let at = b.nodes.get("depends-on").copied().unwrap_or(b.node);
        problems.push(ctx.err(
            at,
            format!("depends-on goes round in a circle: {}", cycle.join(" → ")),
        ));
    }
    // Ports: each entity has its own range.
    let ranges: Vec<(&Read, u32, u32)> = blocks
        .iter()
        .filter_map(|b| {
            let p = u32::from(b.cfg.listen_port()?);
            let n = if b.cfg.kind == Kind::Database {
                1
            } else {
                b.cfg.instances.max(1)
            };
            Some((b, p, p + n - 1))
        })
        .collect();
    // A database without `port` takes the next free one when its engine's
    // is taken (by another database too): only processes clash with it.
    let floating = |r: &Read| {
        r.cfg.kind == Kind::Database && r.cfg.database.as_ref().is_some_and(|d| d.port.is_none())
    };
    for (i, (a, a0, a1)) in ranges.iter().enumerate() {
        for (b, b0, b1) in &ranges[..i] {
            let both_db = a.cfg.kind == Kind::Database && b.cfg.kind == Kind::Database;
            if both_db && (floating(a) || floating(b)) {
                continue;
            }
            if a0 <= b1 && b0 <= a1 {
                let at = a.nodes.get("port").copied().unwrap_or(a.node);
                problems.push(ctx.err(
                    at,
                    format!(
                        "{}: ports {a0}-{a1} overlap those of \"{}\" ({b0}-{b1}); each instance needs its own port{}",
                        a.cfg.proc_name,
                        b.cfg.proc_name,
                        if a.cfg.kind == Kind::Database && a.cfg.database.as_ref().is_some_and(|d| d.port.is_none()) {
                            " (a database without 'port' takes its engine's; give it another)"
                        } else {
                            ""
                        }
                    ),
                ));
            }
        }
    }
    problems
}

/// A dependency cycle, as names from its start back to it.
pub fn find_cycle(deps: &HashMap<&str, &[String]>) -> Option<Vec<String>> {
    fn visit<'a>(
        n: &'a str,
        deps: &HashMap<&'a str, &'a [String]>,
        state: &mut HashMap<&'a str, u8>,
        path: &mut Vec<&'a str>,
    ) -> Option<Vec<String>> {
        match state.get(n) {
            Some(2) => return None,
            Some(1) => {
                let start = path.iter().position(|p| *p == n).unwrap_or(0);
                let mut cycle: Vec<String> = path[start..].iter().map(|s| s.to_string()).collect();
                cycle.push(n.to_string());
                return Some(cycle);
            }
            _ => {}
        }
        state.insert(n, 1);
        path.push(n);
        for d in deps.get(n).copied().unwrap_or_default() {
            if let Some((key, _)) = deps.get_key_value(d.as_str())
                && let Some(c) = visit(key, deps, state, path)
            {
                return Some(c);
            }
        }
        path.pop();
        state.insert(n, 2);
        None
    }
    let mut state = HashMap::new();
    let mut names: Vec<&&str> = deps.keys().collect();
    names.sort();
    for n in names {
        if let Some(c) = visit(n, deps, &mut state, &mut Vec::new()) {
            return Some(c);
        }
    }
    None
}

/// Resolves the paths of one block against the file's directory, and reads
/// its env file.
fn resolve(ctx: &Ctx, b: &mut Read, source: &Source, dir: &Path, problems: &mut Vec<Problem>) {
    let name = b.cfg.proc_name.clone();
    let nodes = &b.nodes;
    let node = b.node;
    let mut complain = |key: &str, e: String| {
        let at = nodes.get(key).copied().unwrap_or(node);
        problems.push(ctx.err(at, format!("{name}: {e}")));
    };
    let run_key = if nodes.contains_key("exec") {
        "exec"
    } else {
        "run"
    };
    let cfg = &mut b.cfg;
    if !cfg.exec_name.as_os_str().is_empty() {
        let written = cfg.exec_name.to_string_lossy().into_owned();
        if written.contains(['/', '\\']) {
            cfg.exec_name = normalize(&dir.join(&written));
            if !cfg.exec_name.is_file() {
                complain(
                    run_key,
                    format!("the program does not exist: {}", cfg.exec_name.display()),
                );
            }
        } else if let Some(found) = (source.which)(&written) {
            cfg.exec_name = found;
        } else {
            complain(
                run_key,
                format!(
                    "'{written}' is not a command in PATH (a file next to the project file is written \"./{written}\")"
                ),
            );
            cfg.exec_name = dir.join(&written);
        }
    }
    let cwd = if b.has_cwd {
        cfg.exec_dir.clone()
    } else {
        PathBuf::from(".")
    };
    if cwd.as_os_str().is_empty() {
        complain(
            "cwd",
            "'cwd' is empty (\".\" is the project file's directory)".into(),
        );
    } else {
        cfg.exec_dir = normalize(&dir.join(&cwd));
        if !cfg.exec_dir.is_dir() {
            complain(
                "cwd",
                format!("'cwd' is not a directory: {}", cfg.exec_dir.display()),
            );
        }
    }
    if let Some(written) = cfg.env_file.take() {
        let (path, vars) = read_env(&written, dir, source.env);
        match vars {
            Ok(vars) => cfg.env = vars,
            Err(e) => complain("env-file", e),
        }
        cfg.env_file = Some(path);
    }
    if let Some(written) = cfg.log_dir.take() {
        let path = normalize(&dir.join(&written));
        if path.exists() && !path.is_dir() {
            complain(
                "log-dir",
                format!("'log-dir' is not a directory: {}", path.display()),
            );
        } else if !path.exists() && !path.parent().is_some_and(Path::is_dir) {
            complain(
                "log-dir",
                format!(
                    "'log-dir' {} does not exist, and neither does its parent directory",
                    path.display()
                ),
            );
        }
        cfg.log_dir = Some(path);
    }
    if let Some(db) = &mut cfg.database {
        let mut wrong: Vec<(&str, String)> = Vec::new();
        if let Some(p) = db.data.take() {
            db.data = Some(normalize(&dir.join(p)));
        }
        if let Some(p) = db.file.take() {
            let path = normalize(&dir.join(p));
            // Its directory is made at the start; a directory is no file.
            if path.is_dir() {
                wrong.push(("file", format!("'file' is a directory: {}", path.display())));
            }
            db.file = Some(path);
        }
        if let Some(crate::database::Tls::Files { cert, key }) = &mut db.tls {
            for p in [&mut *cert, &mut *key] {
                *p = normalize(&dir.join(&*p));
                if !p.is_file() {
                    wrong.push(("tls", format!("no such file: {}", p.display())));
                }
            }
        }
        if let Some(b) = &mut db.build {
            for p in &mut b.patches {
                *p = normalize(&dir.join(&*p));
                if !p.is_file() {
                    wrong.push(("build", format!("no such patch: {}", p.display())));
                }
            }
        }
        if let Some(image) = &mut db.image
            && !image.source.contains("://")
        {
            let p = normalize(&dir.join(&image.source));
            if !p.is_dir() {
                wrong.push((
                    "image",
                    format!("'image' is not a directory: {}", p.display()),
                ));
            }
            image.source = p.to_string_lossy().into_owned();
        }
        for (key, e) in wrong {
            complain(key, e);
        }
    }
    cfg.infra_file = Some(source.file.to_path_buf());
}

/// Writes a project file. Paths of the entities are written as they are, so
/// make them relative first (see [`relative_to`]); so is `env_file`.
pub fn render(
    project: Option<&str>,
    env_file: Option<&Path>,
    entities: &[ProcessConfig],
) -> String {
    render_with(project, env_file, entities, false)
}

/// [`render`], with every setting written when `full`.
pub fn render_with(
    project: Option<&str>,
    env_file: Option<&Path>,
    entities: &[ProcessConfig],
    full: bool,
) -> String {
    let mut out = String::from(
        "// Start or update this project with: pm3 up\n\
         // Settings left out take their defaults; pm3 check --effective shows them all.\n",
    );
    match (project, env_file) {
        (Some(name), None) => out.push_str(&format!("project {}\n", quote(name))),
        (Some(name), Some(env)) => out.push_str(&format!(
            "project {} {{\n    env-file {}\n}}\n",
            quote(name),
            quote(&env.to_string_lossy())
        )),
        (None, Some(env)) => out.push_str(&format!(
            "project {{\n    env-file {}\n}}\n",
            quote(&env.to_string_lossy())
        )),
        (None, None) => {}
    }
    for cfg in entities {
        out.push('\n');
        out.push_str(&if full {
            crate::format::to_project_block_full(cfg)
        } else {
            to_project_block(cfg)
        });
    }
    out
}

/// One block of a project file (see [`render`]), with a newline.
pub fn render_block(cfg: &ProcessConfig) -> String {
    to_project_block(cfg)
}

/// Where the block of entity `name` is in `text` (from its first word to its
/// closing `}`), to replace it and keep the rest of the file as it is.
pub fn block_span(text: &str, name: &str) -> Option<std::ops::Range<usize>> {
    let doc = parse_document(text).ok()?;
    let node = doc.nodes().iter().find(|n| {
        Kind::from_name(n.name().value()).is_some()
            && n.entries()
                .iter()
                .find(|e| e.name().is_none())
                .and_then(|e| e.value().as_string())
                == Some(name)
    })?;
    let word = node.name().value();
    let span = node.span();
    let raw = text.get(span.offset()..span.offset() + span.len())?;
    let start = span.offset() + raw.find(word)?;
    let end = span.offset() + raw.rfind('}')? + 1;
    Some(start..end)
}

/// `path` as a project file in `dir` writes it: `.`, `./x/y`, or unchanged
/// when it is not inside `dir`.
pub fn relative_to(dir: &Path, path: &Path) -> PathBuf {
    match path.strip_prefix(dir) {
        Ok(rest) if rest.as_os_str().is_empty() => PathBuf::from("."),
        Ok(rest) => {
            let parts: Vec<_> = rest
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            PathBuf::from(format!("./{}", parts.join("/")))
        }
        Err(_) => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project directory with `bin/run`, `.env` and `.env.production`.
    struct Project(PathBuf);

    impl Project {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("pm3-infra-{}-{name}", std::process::id()))
                .join("shop");
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("bin")).unwrap();
            std::fs::write(dir.join("bin/run"), "").unwrap();
            std::fs::write(dir.join(".env"), "A=1\n").unwrap();
            std::fs::write(dir.join(".env.production"), "A=2\nB=3\n").unwrap();
            std::fs::write(dir.join(".env.common"), "A=0\nC=4\n").unwrap();
            Self(dir)
        }

        fn read(&self, text: &str, env: Option<&str>) -> Result<Parsed, Vec<String>> {
            let node = self.0.join("bin/run");
            parse(
                text,
                &Source {
                    file: &self.0.join(FILE_NAME),
                    env,
                    which: &|c| (c == "node").then(|| node.clone()),
                },
            )
            .map_err(|all| all.iter().map(Problem::to_string).collect())
        }

        fn parse(&self, text: &str, env: Option<&str>) -> Result<Vec<ProcessConfig>, Vec<String>> {
            self.read(text, env).map(|p| p.processes)
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    /// The same block as pm3 0.6 wrote it.
    fn block_4(name: &str) -> String {
        format!(
            "process \"{name}\" format=4 {{\n    exec \"node\"\n    args \"app.js\"\n    cwd \".\"\n    active #true\n    restart autorestart=#true max-restarts=15 min-uptime-ms=1000 delay-ms=0\n    stop-exit-codes #null\n    kill-timeout-ms 5000\n    max-memory #null\n    cron #null\n    max-log-size-mb 10\n    log-timestamps #false\n    log-dir #null\n    env-file \".env\"\n}}\n"
        )
    }

    /// The same block as pm3 0.5 wrote it.
    fn block_3(name: &str) -> String {
        format!(
            "process \"{name}\" format=3 {{\n    exec \"node\"\n    args \"app.js\"\n    cwd \".\"\n    active #true\n    restart autorestart=#true max-restarts=15 min-uptime-ms=1000\n    kill-timeout-ms 5000\n    max-log-size-mb 10\n    env-file \".env\"\n}}\n"
        )
    }

    #[test]
    fn minimal_files_take_defaults_and_resolve_paths() {
        let p = Project::new("minimal");
        let parsed = p
            .read(
                "process \"api\" {\n    run \"node app.js\"\n    env-file \".env\"\n}\n\njob \"backup\" {\n    run \"./sub/../bin/run --all\"\n    cwd \"bin\"\n    schedule \"0 3 * * *\"\n}\n",
                None,
            )
            .unwrap();
        assert_eq!(parsed.project, "shop");
        assert!(!parsed.older());
        let all = parsed.processes;
        assert_eq!(all[0].exec_name, p.0.join("bin/run"));
        assert_eq!(all[0].exec_dir, p.0);
        assert_eq!(all[0].exec_args, ["app.js"]);
        assert_eq!(all[0].infra_file, Some(p.0.join(FILE_NAME)));
        assert_eq!(all[0].project.as_deref(), Some("shop"));
        assert_eq!(all[0].env["A"], "1");
        assert_eq!(all[1].kind, Kind::Job);
        assert_eq!(all[1].exec_dir, p.0.join("bin"));
        assert_eq!(all[1].exec_args, ["--all"]);
        assert!(all.iter().all(|c| c.validate().is_ok() && c.id.is_none()));
    }

    #[test]
    fn project_env_file_is_under_the_entitys_own() {
        let p = Project::new("penv");
        let text = "project \"web-shop\" {\n    env-file \".env.common\"\n}\nprocess \"a\" {\n    run \"node\"\n    env-file \".env\"\n}\nprocess \"b\" {\n    run \"node\"\n}\n";
        let parsed = p.read(text, None).unwrap();
        assert_eq!(parsed.project, "web-shop");
        let a = &parsed.processes[0];
        assert_eq!((a.env["A"].as_str(), a.env["C"].as_str()), ("1", "4"));
        assert_eq!(a.env_file, Some(p.0.join(".env")));
        let b = &parsed.processes[1];
        assert_eq!(b.env["A"], "0");
        assert_eq!(b.env_file, Some(p.0.join(".env.common")));
    }

    #[test]
    fn env_picks_the_variant_and_never_falls_back() {
        let p = Project::new("env");
        let text = "process \"api\" {\n    run \"node\"\n    env-file \".env\"\n}\n";
        let all = p.parse(text, Some("production")).unwrap();
        assert_eq!(all[0].env_file, Some(p.0.join(".env.production")));
        assert_eq!(all[0].env["A"], "2");
        let err = p.parse(text, Some("staging")).unwrap_err();
        assert_eq!(err.len(), 1, "{err:?}");
        assert!(err[0].starts_with("line 3: api: env file "), "{err:?}");
        assert!(err[0].contains(".env.staging does not exist"), "{err:?}");
        assert!(validate_env_name("../x").is_err() && validate_env_name("").is_err());
    }

    #[test]
    fn files_of_0_5_and_0_6_are_read_by_the_older_reader() {
        let p = Project::new("older");
        let parsed = p
            .read(&format!("{}{}", block_4("a"), block_3("b")), None)
            .unwrap();
        assert!(parsed.older());
        // Written anew as it was written: "node" stays a command.
        let new = parsed.render();
        assert!(
            new.contains("process \"a\" {\n    run \"node app.js\"\n    env-file \".env\"\n}"),
            "{new}"
        );
        let again = p.read(&new, None).unwrap();
        assert!(!again.older());
        // The same settings (an unwritten default is the default).
        let lines = |v: &[ProcessConfig]| v.iter().map(crate::format::lines).collect::<Vec<_>>();
        assert_eq!(lines(&again.processes), lines(&parsed.processes));
        assert_eq!(parsed.project, "shop");
        assert_eq!(parsed.processes[0].restart, parsed.processes[1].restart);
        assert_eq!(parsed.processes[0].env["A"], "1");
        // Still strict about its own settings; the newest reader speaks first.
        let lost = block_4("a").replace("    active #true\n", "");
        let err = p.parse(&lost, None).unwrap_err();
        assert!(err[0].contains("has no property 'format'"), "{err:?}");
        assert!(
            err.iter()
                .any(|e| e.contains("nor is it a project file of pm3 0.5")),
            "{err:?}"
        );
        // The same settings without format= are the current format.
        let current = block_4("a").replace(" format=4", "");
        let parsed = p.read(&current, None).unwrap();
        assert!(!parsed.older());
        assert_eq!(parsed.processes[0].kill_timeout_ms, 5000);
    }

    #[test]
    fn all_problems_are_reported_at_once() {
        let p = Project::new("all");
        let text = "process \"a\" {\n    run \"nod\"\n    kill-timeout \"2h\"\n}\nprocess \"b\" {\n    run \"node\"\n    cwd \"nowhere\"\n    active yes\n    colour 1\n}\nprocess \"a\" {\n    run \"node\"\n}\n";
        let err = p.parse(text, None).unwrap_err();
        let want = [
            "line 2: a: 'nod' is not a command in PATH",
            "line 3: kill-timeout must be at most",
            "line 7: b: 'cwd' is not a directory",
            "line 8: active must be #true or #false",
            "line 9: unknown setting 'colour'",
            "line 11: \"a\" is already defined on line 1",
        ];
        assert_eq!(err.len(), want.len(), "{err:#?}");
        for (e, w) in err.iter().zip(want) {
            assert!(e.starts_with(w), "{e} / {w}");
        }
    }

    #[test]
    fn dependencies_and_ports_are_checked_across_entities() {
        let p = Project::new("deps");
        let text = "process \"a\" {\n    run \"node\"\n    depends-on \"b\"\n}\nprocess \"b\" {\n    run \"node\"\n    depends-on \"a\"\n}\nprocess \"c\" {\n    run \"node\"\n    depends-on \"x\"\n}\n";
        let err = p.parse(text, None).unwrap_err();
        assert!(
            err.iter()
                .any(|e| e.contains("goes round in a circle: a → b → a")),
            "{err:?}"
        );
        assert!(
            err.iter()
                .any(|e| e.contains("depends-on \"x\", which is not in this file")),
            "{err:?}"
        );
        let ports = "cluster \"w\" {\n    run \"node\"\n    instances 4\n    port 3000\n}\nprocess \"api\" {\n    run \"node\"\n    port 3003\n}\n";
        let err = p.parse(ports, None).unwrap_err();
        assert!(
            err[0].contains("ports 3003-3003 overlap those of \"w\" (3000-3003)"),
            "{err:?}"
        );
    }

    #[test]
    fn rendered_files_read_back() {
        let p = Project::new("render");
        let parsed = p
            .read(
                "project \"shop\"\nprocess \"a\" {\n    run \"node app.js\"\n    kill-timeout \"30s\"\n    env-file \".env\"\n}\ncluster \"w\" {\n    run \"node 'x y.js'\"\n    instances 2\n    port 4000\n}\n",
                None,
            )
            .unwrap();
        let written: Vec<ProcessConfig> = parsed
            .processes
            .iter()
            .cloned()
            .map(|mut c| {
                c.exec_name = relative_to(&p.0, &c.exec_name);
                c.exec_dir = relative_to(&p.0, &c.exec_dir);
                c.env_file = c.env_file.map(|f| relative_to(&p.0, &f));
                c
            })
            .collect();
        let text = render(Some("shop"), None, &written);
        assert!(text.contains("    run \"./bin/run app.js\"\n"), "{text}");
        assert!(!text.contains("cwd"), "{text}");
        assert_eq!(p.parse(&text, None).unwrap(), parsed.processes, "{text}");
        let span = block_span(&text, "w").unwrap();
        assert!(text[span].starts_with("cluster \"w\""));
    }
}
