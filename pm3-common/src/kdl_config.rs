//! Saved definitions (`~/.pm3/configs/NAME.kdl`) and the reader of older
//! files.
//!
//! The current format is in [`crate::format`]. Files are read by a list of
//! readers, newest first, until one takes them ([`read_file`]):
//!
//! 1. the current format (also takes files that only use older spellings,
//!    such as `exec`/`args` or `kill-timeout-ms`, and files that leave
//!    settings out);
//! 2. the strict format of pm3 0.3 to 0.6.1, with or without `format=2|3|4`
//!    on the `process` line: every setting of its version present, each once.
//!
//! A file the newest reader does not take but the older one does is written
//! anew in the current form. One that neither takes gets the newest
//! reader's error, with a note that it is no older file either.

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

/// Serializes one definition in the current format, every setting spelled
/// out. The output parses back to an equal config (environment variables
/// excluded).
pub fn to_kdl(cfg: &ProcessConfig) -> String {
    crate::format::to_saved(cfg)
}

/// Line (1-based) of a byte offset, for error messages.
pub(crate) fn line_of(text: &str, offset: usize) -> usize {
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
    /// The properties of `restart`, all required.
    pub restart: &'static [&'static str],
}

/// `restart` up to format 3, and from format 4 on.
pub(crate) const RESTART_3: &[&str] = &["autorestart", "max-restarts", "min-uptime-ms"];
pub(crate) const RESTART: &[&str] = &["autorestart", "max-restarts", "min-uptime-ms", "delay-ms"];

impl Layout {
    /// The layout of saved files and infra blocks in `format`.
    pub(crate) fn of(format: u64) -> Option<Self> {
        Some(match format {
            2 => Layout {
                settings: SETTINGS_2,
                optional: &[],
                restart: RESTART_3,
            },
            3 => Layout {
                settings: SETTINGS_3,
                optional: &[],
                restart: RESTART_3,
            },
            FORMAT => Layout {
                settings: SETTINGS,
                optional: &[],
                restart: RESTART,
            },
            _ => return None,
        })
    }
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
    pub(crate) fn args<'n>(&self, node: &'n KdlNode, props: &[&str]) -> Res<Vec<&'n KdlValue>> {
        if node.children().is_some_and(|c| !c.nodes().is_empty()) {
            return Err(self.err(node, format!("'{}' takes no block", node.name().value())));
        }
        self.entries(node, props)
    }

    pub(crate) fn entries<'n>(&self, node: &'n KdlNode, props: &[&str]) -> Res<Vec<&'n KdlValue>> {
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

    pub(crate) fn one<'n>(&self, node: &'n KdlNode) -> Res<&'n KdlValue> {
        match self.args(node, &[])?.as_slice() {
            [v] => Ok(v),
            _ => Err(self.err(node, format!("'{}' takes one value", node.name().value()))),
        }
    }

    pub(crate) fn string(&self, node: &KdlNode) -> Res<String> {
        self.one(node)?
            .as_string()
            .map(str::to_string)
            .ok_or_else(|| self.err(node, format!("'{}' must be a string", node.name().value())))
    }

    pub(crate) fn boolean(&self, node: &KdlNode, v: &KdlValue, what: &str) -> Res<bool> {
        v.as_bool()
            .ok_or_else(|| self.err(node, format!("{what} must be #true or #false")))
    }

    pub(crate) fn number<T: TryFrom<i128>>(
        &self,
        node: &KdlNode,
        v: &KdlValue,
        what: &str,
    ) -> Res<T> {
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
    pub(crate) fn optional_path(&self, node: &KdlNode) -> Res<Option<PathBuf>> {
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
    fn setting(&self, child: &KdlNode, cfg: &mut ProcessConfig, layout: &Layout) -> Res<()> {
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
            "log-dir" => cfg.log_dir = self.optional_path(child)?,
            "log-timestamps" => {
                cfg.log_timestamps = self.boolean(child, self.one(child)?, "log-timestamps")?;
            }
            "cron" => {
                let v = self.one(child)?;
                cfg.cron = if v.is_null() {
                    None
                } else {
                    Some(v.as_string().map(str::to_string).ok_or_else(|| {
                        self.err(
                            child,
                            "'cron' must be a string like \"0 3 * * *\", or #null for none",
                        )
                    })?)
                };
            }
            "max-memory" => {
                let v = self.one(child)?;
                cfg.max_memory = if v.is_null() {
                    None
                } else if let Some(text) = v.as_string() {
                    Some(
                        crate::config::parse_size(text)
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
            "restart" => {
                let keys = layout.restart;
                let example = |keys: &[&str]| {
                    let mut out = String::from(
                        "restart autorestart=#true max-restarts=15 min-uptime-ms=1000",
                    );
                    if keys.contains(&"delay-ms") {
                        out.push_str(" delay-ms=0");
                    }
                    out
                };
                if !self.args(child, keys)?.is_empty() {
                    return Err(self.err(
                        child,
                        format!("'restart' takes properties: {}", example(keys)),
                    ));
                }
                let need = |key: &str| {
                    Self::property(child, key).ok_or_else(|| {
                        self.err(
                            child,
                            format!(
                                "'restart' is missing {key}=...; it needs all of: {}",
                                example(keys).trim_start_matches("restart ")
                            ),
                        )
                    })
                };
                cfg.restart = RestartPolicy {
                    autorestart: self.boolean(child, need("autorestart")?, "autorestart")?,
                    max_restarts: self.number(child, need("max-restarts")?, "max-restarts")?,
                    min_uptime_ms: self.number(child, need("min-uptime-ms")?, "min-uptime-ms")?,
                    delay_ms: if keys.contains(&"delay-ms") {
                        self.number(child, need("delay-ms")?, "delay-ms")?
                    } else {
                        0
                    },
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
            if let Err(e) = self.setting(child, &mut cfg, layout) {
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
                                    || e.starts_with("min-uptime-ms")
                                    || e.starts_with("delay-ms")))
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
                restart: RESTART_3,
            },
            Some(n) => {
                Layout::of(n).ok_or_else(|| self.err(node, format!("format={n} does not exist")))?
            }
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

/// A saved definition file `NAME.kdl`: one block whose name is the file's.
pub fn from_kdl_file(text: &str, file_stem: &str) -> Result<ProcessConfig, String> {
    read_file(text, file_stem).map(|(cfg, _)| cfg)
}

/// Which reader took a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    Current,
    /// pm3 0.3 to 0.6.1.
    Older,
}

/// Reads a saved definition with the newest reader that takes it. The flag
/// says whether the file should be written anew: it was read by the older
/// reader, or does not spell out every setting as pm3 writes them.
pub fn read_file(text: &str, file_stem: &str) -> Result<(ProcessConfig, bool), String> {
    read_versioned(text, file_stem).map(|(cfg, _, rewrite)| (cfg, rewrite))
}

/// [`read_file`], also telling which reader took it.
pub fn read_versioned(
    text: &str,
    file_stem: &str,
) -> Result<(ProcessConfig, Reader, bool), String> {
    match crate::format::read_saved(text, file_stem) {
        Ok(cfg) => {
            let rewrite = text != crate::format::to_saved(&cfg);
            Ok((cfg, Reader::Current, rewrite))
        }
        Err(newest) => match read_older(text, file_stem) {
            Ok(cfg) => Ok((cfg, Reader::Older, true)),
            Err(older) => Err(format!(
                "{newest} (nor is it a file of pm3 0.3 to 0.6.1: {older})"
            )),
        },
    }
}

/// The older strict reader, for one saved file.
fn read_older(text: &str, file_stem: &str) -> Result<ProcessConfig, String> {
    let doc = parse_document(text).map_err(|e| e.to_string())?;
    let ctx = Ctx { text };
    let (mut cfg, _) = match doc.nodes() {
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
    cfg.project = project_of(cfg.infra_file.as_deref());
    Ok(cfg)
}

/// The project of a process `pm3 apply` made before projects existed: the
/// name of its infra file's directory.
pub fn project_of(infra_file: Option<&std::path::Path>) -> Option<String> {
    let dir = infra_file?.parent()?.file_name()?.to_str()?;
    crate::config::validate_proc_name(dir).ok()?;
    Some(dir.to_string())
}

/// The newest `format=` the older reader knows.
pub(crate) const FORMAT: u64 = 4;

/// Settings pm3 0.3 left out at their defaults.
const OPTIONAL_IN_0_3: &[&str] = &["args", "max-log-size-mb"];

/// Settings of a saved `process` block.
pub(crate) const SETTINGS: &[&str] = &[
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
    "infra-file",
];

/// Settings of `format=3` files (pm3 0.5).
const SETTINGS_3: &[&str] = &[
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

    /// A complete file of pm3 0.6 (`format=4`), with `replace` swapping one
    /// setting line (`None` drops it).
    fn file(name: &str, replace: Option<(&str, Option<&str>)>) -> String {
        file_in(FORMAT, name, replace)
    }

    /// The same in an older format, with only the settings it had.
    fn file_in(format: u64, name: &str, replace: Option<(&str, Option<&str>)>) -> String {
        let exec = quote(&abs("bin/x").to_string_lossy());
        let cwd = quote(&abs("w").to_string_lossy());
        let restart = if format >= 4 {
            "restart autorestart=#true max-restarts=15 min-uptime-ms=1000 delay-ms=0"
        } else {
            "restart autorestart=#true max-restarts=15 min-uptime-ms=1000"
        };
        let infra = quote(&abs("files/shop/infra.pm3.kdl").to_string_lossy());
        let lines = [
            ("exec", format!("exec {exec}")),
            ("args", "args \"a b\"".to_string()),
            ("cwd", format!("cwd {cwd}")),
            ("active", "active #true".to_string()),
            ("restart", restart.to_string()),
            ("stop-exit-codes", "stop-exit-codes #null".to_string()),
            ("kill-timeout-ms", "kill-timeout-ms 5000".to_string()),
            ("max-memory", "max-memory #null".to_string()),
            ("cron", "cron #null".to_string()),
            ("max-log-size-mb", "max-log-size-mb 10".to_string()),
            ("log-timestamps", "log-timestamps #false".to_string()),
            ("log-dir", "log-dir #null".to_string()),
            ("env-file", "env-file #null".to_string()),
            ("infra-file", format!("infra-file {infra}")),
        ];
        let layout = Layout::of(format).unwrap();
        let mut out = format!("process \"{name}\" format={format} id=7 {{\n");
        for (key, line) in lines {
            if !layout.settings.contains(&key) {
                continue;
            }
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
    fn files_of_0_6_are_read_by_the_older_reader_and_rewritten() {
        let (cfg, reader, rewrite) = read_versioned(&file("web", None), "web").unwrap();
        assert_eq!((reader, rewrite), (Reader::Older, true));
        assert_eq!(cfg.exec_args, ["a b"]);
        assert_eq!(cfg.id, Some(7));
        assert_eq!(cfg.project.as_deref(), Some("shop"));
        // Written anew, the newest reader takes it and nothing is lost.
        let new = to_kdl(&cfg);
        assert!(!new.contains("format="), "{new}");
        let (back, reader, rewrite) = read_versioned(&new, "web").unwrap();
        assert_eq!((reader, rewrite), (Reader::Current, false));
        let mut want = cfg.clone();
        want.max_log_size = Some(10);
        assert_eq!(back, want);
    }

    #[test]
    fn the_older_reader_stays_strict() {
        for key in SETTINGS {
            let err = read_file(&file("web", Some((key, None))), "web").unwrap_err();
            assert!(err.contains(&format!("missing '{key}'")), "{key}: {err}");
            assert!(
                err.contains("nor is it a file of pm3 0.3 to 0.6.1"),
                "{err}"
            );
        }
        let err = read_file(&file("web", None).replace("format=4", "format=5"), "web").unwrap_err();
        assert!(err.contains("newer pm3"), "{err}");
        // The newest reader's own error comes first.
        let err = read_file(&file("web", Some(("active", Some("active 1")))), "web").unwrap_err();
        assert!(
            err.starts_with("line 1: 'process' has no property 'format'"),
            "{err}"
        );
    }

    #[test]
    fn older_versions_keep_their_own_rules() {
        let (cfg, reader, _) = read_versioned(&file_in(3, "web", None), "web").unwrap();
        assert_eq!(reader, Reader::Older);
        assert!(cfg.stop_exit_codes.is_empty() && cfg.cron.is_none() && cfg.restart.delay_ms == 0);
        let (cfg, _, _) = read_versioned(&file_in(2, "web", None), "web").unwrap();
        assert!(cfg.infra_file.is_none() && cfg.project.is_none());
        let err = read_file(
            &file_in(3, "web", None).replace("format=3", "format=2"),
            "web",
        )
        .unwrap_err();
        assert!(err.contains("unknown setting 'env-file'"), "{err}");
    }

    #[test]
    fn files_of_0_3_are_taken_by_the_newest_reader() {
        let exec = quote(&abs("bin/x").to_string_lossy());
        let old = format!(
            "process \"web\" id=4 {{\n    exec {exec}\n    cwd {exec}\n    active #true\n    restart autorestart=#true max-restarts=15 min-uptime-ms=1000\n    kill-timeout-ms 5000\n}}\n"
        );
        let (cfg, reader, rewrite) = read_versioned(&old, "web").unwrap();
        assert_eq!((reader, rewrite), (Reader::Current, true));
        assert!(cfg.exec_args.is_empty() && cfg.max_log_size.is_none());
        assert_eq!(cfg.id, Some(4));
    }

    #[test]
    fn file_names_must_match() {
        let err = read_file(&file("api", None), "web").unwrap_err();
        assert!(err.contains("file is web.kdl"), "{err}");
        let cfg = read_file(&file("api", None), "api").unwrap().0;
        let err = read_file(&to_kdl(&cfg), "web").unwrap_err();
        assert!(err.contains("file is web.kdl"), "{err}");
    }
}
