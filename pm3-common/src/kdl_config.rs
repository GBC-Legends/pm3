//! The KDL format of saved process definitions (`~/.pm3/configs/NAME.kdl`):
//!
//! ```kdl
//! process "api" format=3 id=3 {
//!     exec "/usr/bin/node"
//!     args "server.js" "--motd" "hello world"
//!     cwd "/srv/api"
//!     active #true
//!     restart autorestart=#true max-restarts=15 min-uptime-ms=1000
//!     kill-timeout-ms 5000
//!     max-log-size-mb 10
//!     env-file "/srv/api/.env.production"
//!     infra-file "/srv/api/infra.pm3.kdl"
//! }
//! ```
//!
//! Every setting is required, each exactly once, and `restart` needs all
//! three properties: a file that lost a line (a bad edit, a cut-off copy) is
//! an error naming what is missing, never a silently different process. An
//! unclosed `{` or a cut-off string fails to parse. `args` may be empty
//! (`args` alone); `env-file` and `infra-file` say "none" as `#null`.
//!
//! `infra-file` is the project file `pm3 apply` created the process from (its
//! owner) and `env-file` where apply took its variables. The variables are
//! not part of the definition: they live in the process's own `.env` file.
//!
//! Older files are read by the rules of the format they were written in:
//! - `format=2` (pm3 0.4) has no `env-file` and `infra-file`: there was no
//!   `pm3 apply`, so its processes have neither. The rest is required. These
//!   files stay as they are until the next `pm3 save` or `pm3 apply`, so that
//!   an update the installer rolls back leaves files 0.4 can read.
//! - no `format` (pm3 0.3) also left out `args` when empty and
//!   `max-log-size-mb` when default. The daemon rewrites these when it loads
//!   them.
//!
//! The project file itself (`infra.pm3.kdl`) is read by [`crate::infra`].

use crate::config::{ProcessConfig, RestartPolicy};
use kdl::{KdlDocument, KdlNode, KdlValue};
use std::collections::HashMap;
use std::path::PathBuf;

/// KDL v2 string literal.
pub(crate) fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if c.is_control() || matches!(c, '\u{200E}' | '\u{200F}' | '\u{FEFF}') => {
                out.push_str(&format!("\\u{{{:x}}}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(crate) fn path_str(p: &std::path::Path) -> String {
    quote(&p.to_string_lossy())
}

fn bool_lit(b: bool) -> &'static str {
    if b { "#true" } else { "#false" }
}

/// Serializes one definition. The output parses back to an equal config
/// (environment variables excluded).
pub fn to_kdl(cfg: &ProcessConfig) -> String {
    let mut out = String::new();
    match &cfg.infra_file {
        None => out.push_str("// pm3 process definition. Edit it, then run `pm3 revive`.\n"),
        Some(file) => out.push_str(&format!(
            "// Written by `pm3 apply`; edit the infra file, not this one: {}\n",
            path_str(file)
        )),
    }
    out.push_str(&format!(
        "// Environment variables: ~/.pm3/processes/{}/.env\n",
        cfg.proc_name
    ));
    out.push_str(&format!(
        "process {} format={FORMAT}",
        quote(&cfg.proc_name)
    ));
    if let Some(id) = cfg.id {
        out.push_str(&format!(" id={id}"));
    }
    out.push_str(" {\n");
    for (key, value) in settings_of(cfg) {
        out.push_str("    ");
        out.push_str(key);
        if !value.is_empty() {
            out.push(' ');
            out.push_str(&value);
        }
        out.push('\n');
    }
    out.push_str("}\n");
    out
}

/// Every setting of a definition as it is written in KDL, in file order.
/// `pm3 apply` compares definitions with it.
pub fn settings_of(cfg: &ProcessConfig) -> Vec<(&'static str, String)> {
    let args: Vec<String> = cfg.exec_args.iter().map(|a| quote(a)).collect();
    let optional = |p: &Option<PathBuf>| p.as_deref().map_or("#null".to_string(), path_str);
    vec![
        ("exec", path_str(&cfg.exec_name)),
        ("args", args.join(" ")),
        ("cwd", path_str(&cfg.exec_dir)),
        ("active", bool_lit(cfg.active).to_string()),
        (
            "restart",
            format!(
                "autorestart={} max-restarts={} min-uptime-ms={}",
                bool_lit(cfg.restart.autorestart),
                cfg.restart.max_restarts,
                cfg.restart.min_uptime_ms
            ),
        ),
        ("kill-timeout-ms", cfg.kill_timeout_ms.to_string()),
        (
            "max-log-size-mb",
            cfg.max_log_size
                .unwrap_or(crate::config::DEFAULT_MAX_LOG_SIZE_MB)
                .to_string(),
        ),
        ("env-file", optional(&cfg.env_file)),
        ("infra-file", optional(&cfg.infra_file)),
    ]
}

/// Line (1-based) of a byte offset, for error messages.
fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count() + 1
}

/// What is wrong in a file, and on which line.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

/// The settings a kind of `process` block has.
pub(crate) struct Layout {
    pub settings: &'static [&'static str],
    /// Those that may be missing (only in files of pm3 0.3).
    pub optional: &'static [&'static str],
}

/// A `process` block as written: paths are not resolved or checked.
pub(crate) struct Block<'n> {
    pub cfg: ProcessConfig,
    /// The settings that were given, by name.
    pub nodes: HashMap<&'n str, &'n KdlNode>,
}

pub(crate) struct Ctx<'a> {
    pub text: &'a str,
}

type Res<T> = Result<T, Problem>;

impl Ctx<'_> {
    pub(crate) fn err(&self, node: &KdlNode, msg: impl std::fmt::Display) -> Problem {
        Problem {
            line: line_of(self.text, node.span().offset()),
            message: msg.to_string(),
        }
    }

    /// The node's positional arguments; properties are rejected unless
    /// allowed, and so is a `{ ... }` block.
    fn args<'n>(&self, node: &'n KdlNode, props: &[&str]) -> Res<Vec<&'n KdlValue>> {
        if node.children().is_some_and(|c| !c.nodes().is_empty()) {
            return Err(self.err(node, format!("'{}' takes no block", node.name().value())));
        }
        self.entries(node, props)
    }

    fn entries<'n>(&self, node: &'n KdlNode, props: &[&str]) -> Res<Vec<&'n KdlValue>> {
        let mut args = Vec::new();
        for entry in node.entries() {
            match entry.name() {
                None => args.push(entry.value()),
                Some(name) if props.contains(&name.value()) => {}
                Some(name) => {
                    return Err(self.err(
                        node,
                        format!(
                            "'{}' has no property '{}'",
                            node.name().value(),
                            name.value()
                        ),
                    ));
                }
            }
        }
        Ok(args)
    }

    fn one<'n>(&self, node: &'n KdlNode) -> Res<&'n KdlValue> {
        match self.args(node, &[])?.as_slice() {
            [v] => Ok(v),
            _ => Err(self.err(node, format!("'{}' takes one value", node.name().value()))),
        }
    }

    fn string(&self, node: &KdlNode) -> Res<String> {
        self.one(node)?
            .as_string()
            .map(str::to_string)
            .ok_or_else(|| self.err(node, format!("'{}' must be a string", node.name().value())))
    }

    fn boolean(&self, node: &KdlNode, v: &KdlValue, what: &str) -> Res<bool> {
        v.as_bool()
            .ok_or_else(|| self.err(node, format!("{what} must be #true or #false")))
    }

    fn number<T: TryFrom<i128>>(&self, node: &KdlNode, v: &KdlValue, what: &str) -> Res<T> {
        v.as_integer()
            .and_then(|n| T::try_from(n).ok())
            .ok_or_else(|| self.err(node, format!("{what} must be a non-negative whole number")))
    }

    pub(crate) fn property<'n>(node: &'n KdlNode, key: &str) -> Option<&'n KdlValue> {
        node.entries()
            .iter()
            .rev()
            .find(|e| e.name().is_some_and(|n| n.value() == key))
            .map(|e| e.value())
    }

    /// A path, or `#null` for none.
    fn optional_path(&self, node: &KdlNode) -> Res<Option<PathBuf>> {
        let v = self.one(node)?;
        if v.is_null() {
            return Ok(None);
        }
        match v.as_string() {
            Some("") => Err(self.err(
                node,
                format!("'{}' is empty; write #null for none", node.name().value()),
            )),
            Some(s) => Ok(Some(PathBuf::from(s))),
            None => Err(self.err(
                node,
                format!(
                    "'{}' must be a string, or #null for none",
                    node.name().value()
                ),
            )),
        }
    }

    /// The name on a `process` line.
    pub(crate) fn process_name(&self, node: &KdlNode) -> Res<String> {
        if node.name().value() != "process" {
            return Err(self.err(
                node,
                format!("expected 'process', found '{}'", node.name().value()),
            ));
        }
        match self.entries(node, &["id", "format"])?.as_slice() {
            [v] => v
                .as_string()
                .map(str::to_string)
                .ok_or_else(|| self.err(node, "the process name must be a string")),
            _ => Err(self.err(node, "'process' takes one name: process \"api\" { ... }")),
        }
    }

    /// The `format=` of a `process` line, if it has one.
    pub(crate) fn format(&self, node: &KdlNode) -> Res<Option<u64>> {
        let Some(v) = Self::property(node, "format") else {
            return Ok(None);
        };
        let n = self.number::<u64>(node, v, "format")?;
        if n > FORMAT {
            return Err(self.err(
                node,
                format!("format={n} was written by a newer pm3 (this one reads up to format={FORMAT}); update pm3"),
            ));
        }
        Ok(Some(n))
    }

    /// One setting line, stored into `cfg`.
    fn setting(&self, child: &KdlNode, cfg: &mut ProcessConfig) -> Res<()> {
        match child.name().value() {
            "exec" => cfg.exec_name = PathBuf::from(self.string(child)?),
            "cwd" => cfg.exec_dir = PathBuf::from(self.string(child)?),
            "args" => {
                cfg.exec_args = self
                    .args(child, &[])?
                    .into_iter()
                    .map(|v| {
                        v.as_string()
                            .map(str::to_string)
                            .ok_or_else(|| self.err(child, "every argument must be a string"))
                    })
                    .collect::<Result<_, _>>()?;
            }
            "active" => cfg.active = self.boolean(child, self.one(child)?, "active")?,
            "kill-timeout-ms" => {
                cfg.kill_timeout_ms = self.number(child, self.one(child)?, "kill-timeout-ms")?;
            }
            "max-log-size-mb" => {
                cfg.max_log_size = Some(self.number(child, self.one(child)?, "max-log-size-mb")?);
            }
            "env-file" => cfg.env_file = self.optional_path(child)?,
            "infra-file" => cfg.infra_file = self.optional_path(child)?,
            "restart" => {
                let keys = ["autorestart", "max-restarts", "min-uptime-ms"];
                if !self.args(child, &keys)?.is_empty() {
                    return Err(self.err(
                        child,
                        "'restart' takes properties: restart autorestart=#true max-restarts=15 min-uptime-ms=1000",
                    ));
                }
                let need = |key: &str| {
                    Self::property(child, key).ok_or_else(|| {
                        self.err(child, format!(
                            "'restart' is missing {key}=...; it needs all of: autorestart=#true max-restarts=15 min-uptime-ms=1000"
                        ))
                    })
                };
                cfg.restart = RestartPolicy {
                    autorestart: self.boolean(child, need("autorestart")?, "autorestart")?,
                    max_restarts: self.number(child, need("max-restarts")?, "max-restarts")?,
                    min_uptime_ms: self.number(child, need("min-uptime-ms")?, "min-uptime-ms")?,
                };
            }
            other => unreachable!("'{other}' is not in the layout"),
        }
        Ok(())
    }

    /// The settings of a `process` block, checked against `layout`. Every
    /// problem is added to `problems`; the block is as good as it could be read.
    pub(crate) fn block<'n>(
        &self,
        node: &'n KdlNode,
        name: String,
        layout: &Layout,
        problems: &mut Vec<Problem>,
    ) -> Block<'n> {
        let mut cfg = ProcessConfig::new(name, PathBuf::new(), PathBuf::new(), Vec::new());
        let mut nodes = HashMap::new();
        for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
            let key = child.name().value();
            if !layout.settings.contains(&key) {
                let mut msg = format!("unknown setting '{key}'");
                if let Some(near) = crate::suggest::closest(key, layout.settings.iter().copied()) {
                    msg.push_str(&format!(" (did you mean '{near}'?)"));
                }
                msg.push_str(&format!("; settings: {}", layout.settings.join(", ")));
                problems.push(self.err(child, msg));
                continue;
            }
            if nodes.insert(key, child).is_some() {
                problems.push(self.err(child, format!("'{key}' is given twice")));
                continue;
            }
            if let Err(e) = self.setting(child, &mut cfg) {
                problems.push(e);
            }
        }
        let missing: Vec<String> = layout
            .settings
            .iter()
            .filter(|k| !nodes.contains_key(*k) && !layout.optional.contains(k))
            .map(|k| format!("'{k}'"))
            .collect();
        if !missing.is_empty() {
            problems.push(self.err(
                node,
                format!(
                    "process \"{}\" is missing {}: every setting must be present (a lost line is not filled in with a default)",
                    cfg.proc_name,
                    missing.join(", ")
                ),
            ));
        }
        Block { cfg, nodes }
    }

    /// What [`ProcessConfig::problems`] finds, each on the line it is about.
    pub(crate) fn invalid_values(&self, node: &KdlNode, block: &Block) -> Vec<Problem> {
        block
            .cfg
            .problems()
            .into_iter()
            .map(|e| {
                let at = block
                    .nodes
                    .iter()
                    .find(|(key, _)| {
                        e.starts_with(**key)
                            || (**key == "restart"
                                && (e.starts_with("max-restarts")
                                    || e.starts_with("min-uptime-ms")))
                    })
                    .map_or(node, |(_, n)| n);
                self.err(at, e)
            })
            .collect()
    }

    /// A saved definition and whether it is in the 0.3 format (no `format=`).
    fn process(&self, node: &KdlNode) -> Res<(ProcessConfig, bool)> {
        let name = self.process_name(node)?;
        let id = match Self::property(node, "id") {
            Some(v) => Some(self.number::<u64>(node, v, "id")?),
            None => None,
        };
        let format = self.format(node)?;
        let layout = match format {
            None => Layout {
                settings: SETTINGS_2,
                optional: OPTIONAL_IN_0_3,
            },
            Some(2) => Layout {
                settings: SETTINGS_2,
                optional: &[],
            },
            Some(FORMAT) => Layout {
                settings: SETTINGS,
                optional: &[],
            },
            Some(n) => return Err(self.err(node, format!("format={n} does not exist"))),
        };
        let mut problems = Vec::new();
        let mut block = self.block(node, name, &layout, &mut problems);
        block.cfg.id = id;
        if problems.is_empty() {
            problems = self.invalid_values(node, &block);
        }
        match problems.into_iter().next() {
            Some(first) => Err(first),
            None => Ok((block.cfg, format.is_none())),
        }
    }
}

pub(crate) fn parse_document(text: &str) -> Result<KdlDocument, Problem> {
    KdlDocument::parse(text).map_err(|e| {
        let first = e.diagnostics.first();
        let line = first.map(|d| line_of(text, d.span.offset())).unwrap_or(1);
        let msg = first
            .and_then(|d| d.message.clone().or_else(|| d.help.clone()))
            .unwrap_or_else(|| "invalid KDL".to_string());
        Problem { line, message: msg }
    })
}

/// Every `process` node of a document.
pub fn parse_processes(text: &str) -> Result<Vec<ProcessConfig>, String> {
    let doc = parse_document(text).map_err(|e| e.to_string())?;
    let ctx = Ctx { text };
    doc.nodes()
        .iter()
        .map(|n| {
            ctx.process(n)
                .map(|(cfg, _)| cfg)
                .map_err(|e| e.to_string())
        })
        .collect()
}

/// A saved definition file `NAME.kdl`: one `process` node whose name is the
/// file's name.
pub fn from_kdl_file(text: &str, file_stem: &str) -> Result<ProcessConfig, String> {
    read_file(text, file_stem).map(|(cfg, _)| cfg)
}

/// Like [`from_kdl_file`], also telling whether the file is in the 0.3 format
/// and should be rewritten.
pub fn read_file(text: &str, file_stem: &str) -> Result<(ProcessConfig, bool), String> {
    let doc = parse_document(text).map_err(|e| e.to_string())?;
    let ctx = Ctx { text };
    let (cfg, legacy) = match doc.nodes() {
        [node] => ctx.process(node).map_err(|e| e.to_string())?,
        [] => return Err("no 'process' node".into()),
        nodes => {
            return Err(format!(
                "{} 'process' nodes; a saved definition holds one",
                nodes.len()
            ));
        }
    };
    if cfg.proc_name != file_stem {
        return Err(format!(
            "the process is named '{}' but the file is {file_stem}.kdl; each process lives in its own file named after it (rename the file to {}.kdl or the process to \"{file_stem}\")",
            cfg.proc_name, cfg.proc_name
        ));
    }
    Ok((cfg, legacy))
}

/// The version of the file format [`to_kdl`] writes.
pub const FORMAT: u64 = 3;

/// Settings pm3 0.3 left out at their defaults.
const OPTIONAL_IN_0_3: &[&str] = &["args", "max-log-size-mb"];

/// Settings of a saved `process` block.
pub const SETTINGS: &[&str] = &[
    "exec",
    "args",
    "cwd",
    "active",
    "restart",
    "kill-timeout-ms",
    "max-log-size-mb",
    "env-file",
    "infra-file",
];

/// Settings of `format=2` files (pm3 0.4), and of those without a format (0.3).
const SETTINGS_2: &[&str] = &[
    "exec",
    "args",
    "cwd",
    "active",
    "restart",
    "kill-timeout-ms",
    "max-log-size-mb",
];

pub fn from_kdl(text: &str) -> Result<ProcessConfig, String> {
    let mut all = parse_processes(text)?;
    match all.len() {
        1 => Ok(all.remove(0)),
        0 => Err("no 'process' node".into()),
        n => Err(format!("{n} 'process' nodes; a saved definition holds one")),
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

    /// A complete definition, with `replace` swapping one setting line
    /// (`None` drops it).
    fn file(name: &str, replace: Option<(&str, Option<&str>)>) -> String {
        let exec = quote(&abs("bin/x").to_string_lossy());
        let cwd = quote(&abs("w").to_string_lossy());
        let lines = [
            ("exec", format!("exec {exec}")),
            ("args", "args \"a b\"".to_string()),
            ("cwd", format!("cwd {cwd}")),
            ("active", "active #true".to_string()),
            (
                "restart",
                "restart autorestart=#true max-restarts=15 min-uptime-ms=1000".to_string(),
            ),
            ("kill-timeout-ms", "kill-timeout-ms 5000".to_string()),
            ("max-log-size-mb", "max-log-size-mb 10".to_string()),
            ("env-file", "env-file #null".to_string()),
            ("infra-file", "infra-file #null".to_string()),
        ];
        let mut out = format!("process \"{name}\" format=3 {{\n");
        for (key, line) in lines {
            match replace {
                Some((k, None)) if k == key => continue,
                Some((k, Some(new))) if k == key => out.push_str(&format!("    {new}\n")),
                _ => out.push_str(&format!("    {line}\n")),
            }
        }
        out.push_str("}\n");
        out
    }

    #[test]
    fn round_trips_tricky_values() {
        let mut cfg = ProcessConfig::new(
            "api-1.v2".into(),
            abs("srv dir/\"q\""),
            abs("bin/node"),
            vec![
                "hello world".into(),
                "".into(),
                "a\\b\n\"c\"\t".into(),
                "#true".into(),
            ],
        );
        cfg.id = Some(42);
        cfg.active = false;
        cfg.max_log_size = Some(3);
        cfg.kill_timeout_ms = 1234;
        cfg.restart.autorestart = false;
        cfg.restart.max_restarts = 2;
        cfg.env_file = Some(abs("srv dir/.env.production"));
        cfg.infra_file = Some(abs("srv\n dir/infra.pm3.kdl"));
        let text = to_kdl(&cfg);
        assert_eq!(from_kdl(&text).unwrap(), cfg, "{text}");
        cfg.exec_args.clear();
        cfg.id = None;
        cfg.max_log_size = None;
        let back = from_kdl(&to_kdl(&cfg)).unwrap();
        // The default is written out explicitly.
        cfg.max_log_size = Some(crate::config::DEFAULT_MAX_LOG_SIZE_MB);
        assert_eq!(back, cfg);
    }

    #[test]
    fn a_complete_file_parses() {
        let cfg = from_kdl_file(&file("web", None), "web").unwrap();
        assert_eq!(cfg.exec_args, ["a b"]);
        assert!(cfg.active && cfg.restart.autorestart);
        assert_eq!(cfg.id, None);
        let empty = from_kdl(&file("web", Some(("args", Some("args"))))).unwrap();
        assert!(empty.exec_args.is_empty());
    }

    #[test]
    fn every_lost_line_is_an_error() {
        for key in SETTINGS {
            let err = from_kdl(&file("web", Some((key, None)))).unwrap_err();
            assert!(err.contains(&format!("missing '{key}'")), "{key}: {err}");
            assert!(err.starts_with("line 1:"), "{key}: {err}");
        }
        let partial = file(
            "web",
            Some(("restart", Some("restart autorestart=#true max-restarts=15"))),
        );
        let err = from_kdl(&partial).unwrap_err();
        assert!(err.contains("'restart' is missing min-uptime-ms"), "{err}");
        // Cut off mid-file: unclosed block.
        let full = file("web", None);
        let cut = &full[..full.len() / 2];
        assert!(from_kdl(cut).is_err());
    }

    #[test]
    fn files_from_0_3_are_read_and_marked_for_rewrite() {
        let exec = quote(&abs("bin/x").to_string_lossy());
        let old = format!(
            "process \"web\" id=4 {{\n    exec {exec}\n    cwd {exec}\n    active #true\n    restart autorestart=#true max-restarts=15 min-uptime-ms=1000\n    kill-timeout-ms 5000\n}}\n"
        );
        let (cfg, legacy) = read_file(&old, "web").unwrap();
        assert!(legacy && cfg.exec_args.is_empty() && cfg.max_log_size.is_none());
        assert_eq!(cfg.id, Some(4));
        // Still strict about everything 0.3 always wrote.
        let err = from_kdl(&old.replace("    active #true\n", "")).unwrap_err();
        assert!(err.contains("missing 'active'"), "{err}");
        // Rewritten files are in the current format and strict.
        let new = to_kdl(&cfg);
        assert!(new.contains("process \"web\" format=3 id=4 {"), "{new}");
        assert!(!read_file(&new, "web").unwrap().1);
        let err = from_kdl(&file("web", Some(("args", None)))).unwrap_err();
        assert!(err.contains("missing 'args'"), "{err}");
        let err = from_kdl(&file("web", None).replace("format=3", "format=4")).unwrap_err();
        assert!(err.contains("newer pm3"), "{err}");
    }

    #[test]
    fn format_2_files_are_read_by_their_own_strict_rules() {
        let v2 = file("web", None)
            .replace("format=3", "format=2")
            .replace("    env-file #null\n    infra-file #null\n", "");
        let (cfg, rewrite) = read_file(&v2, "web").unwrap();
        assert!(!rewrite && cfg.env_file.is_none() && cfg.infra_file.is_none());
        let new = to_kdl(&cfg);
        assert!(new.contains("infra-file #null"), "{new}");
        assert_eq!(read_file(&new, "web").unwrap(), (cfg, false));
        // Still strict, and without the settings it never had.
        let err = from_kdl(&v2.replace("    args \"a b\"\n", "")).unwrap_err();
        assert!(err.contains("missing 'args'"), "{err}");
        let err = from_kdl(&file("web", None).replace("format=3", "format=2")).unwrap_err();
        assert!(err.contains("unknown setting 'env-file'"), "{err}");
        // The same two lines missing from a format 3 file are an error.
        let err = from_kdl(&v2.replace("format=2", "format=3")).unwrap_err();
        assert!(err.contains("missing 'env-file', 'infra-file'"), "{err}");
        assert!(from_kdl(&v2.replace("format=2", "format=1")).is_err());
    }

    #[test]
    fn errors_name_the_line() {
        let cases = [
            (
                file("a", Some(("active", Some("colour 1")))),
                "line 5: unknown setting 'colour'",
            ),
            (
                file("a", Some(("active", Some("active 1")))),
                "line 5: active must be",
            ),
            (
                file("a", Some(("args", Some("exec \"/x\"")))),
                "line 3: 'exec' is given twice",
            ),
            (file("a/b", None), "contains '/'"),
            (
                "process \"a\" {\n exec \"unterminated\n}".to_string(),
                "line ",
            ),
        ];
        for (text, want) in cases {
            let err = from_kdl(&text).unwrap_err();
            assert!(err.contains(want), "{text:?}: {err}");
        }
    }

    #[test]
    fn strict_files_and_ranges() {
        assert!(from_kdl_file(&file("api", None), "api").is_ok());
        let err = from_kdl_file(&file("api", None), "web").unwrap_err();
        assert!(err.contains("file is web.kdl"), "{err}");
        let cases = [
            (
                ("kill-timeout-ms", "kill-timeout-ms 99999999"),
                "line 7: kill-timeout-ms must be at most",
            ),
            (
                ("max-log-size-mb", "max-log-size-mb 0"),
                "line 8: max-log-size-mb must be 1 to",
            ),
            (
                (
                    "restart",
                    "restart autorestart=#true max-restarts=20000 min-uptime-ms=1",
                ),
                "line 6: max-restarts must be at most",
            ),
            (
                ("kill-timeout-ms", "kill-timout-ms 1"),
                "did you mean 'kill-timeout-ms'?",
            ),
        ];
        for ((key, line), want) in cases {
            let err = from_kdl(&file("api", Some((key, Some(line))))).unwrap_err();
            assert!(err.contains(want), "{line}: {err}");
        }
        // Saved files spell out every setting.
        let cfg = from_kdl(&file("api", None)).unwrap();
        let text = to_kdl(&cfg);
        for key in SETTINGS {
            assert!(text.contains(&format!("    {key}")), "{key} in {text}");
        }
    }

    #[test]
    fn documents_can_hold_several_processes() {
        let text = format!("// two apps\n{}{}", file("a", None), file("b", None));
        let all = parse_processes(&text).unwrap();
        assert_eq!(all.len(), 2);
        assert!(from_kdl(&text).is_err());
    }
}
