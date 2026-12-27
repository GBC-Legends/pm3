//! The KDL format of saved process definitions (`~/.pm3/configs/NAME.kdl`):
//!
//! ```kdl
//! process "api" id=3 {
//!     exec "/usr/bin/node"
//!     args "server.js" "--motd" "hello world"
//!     cwd "/srv/api"
//!     active #true
//!     restart autorestart=#true max-restarts=15 min-uptime-ms=1000
//!     kill-timeout-ms 5000
//!     max-log-size-mb 10
//! }
//! ```
//!
//! Files carry `format=2` on the `process` line. In them every setting is
//! required, each exactly once, and `restart` needs all
//! three properties: a file that lost a line (a bad edit, a cut-off copy) is
//! an error naming what is missing, never a silently different process. An
//! unclosed `{` or a cut-off string fails to parse. `args` may be empty
//! (`args` alone). Environment variables are not part of the definition: they
//! live in the process's own `.env` file. A document may hold several
//! `process` nodes (see [`parse_processes`]).
//!
//! Files without `format` were written by pm3 0.3, which left out `args` when
//! empty and `max-log-size-mb` when default: those two fall back to their
//! defaults there, everything else is still required, and the daemon rewrites
//! such files as format 2 when it loads them.

use crate::config::{ProcessConfig, RestartPolicy};
use kdl::{KdlDocument, KdlNode, KdlValue};
use std::path::PathBuf;

/// KDL v2 string literal.
fn quote(s: &str) -> String {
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

fn path_str(p: &std::path::Path) -> String {
    quote(&p.to_string_lossy())
}

fn bool_lit(b: bool) -> &'static str {
    if b { "#true" } else { "#false" }
}

/// Serializes one definition. The output parses back to an equal config
/// (environment variables excluded).
pub fn to_kdl(cfg: &ProcessConfig) -> String {
    let mut out = String::new();
    out.push_str("// pm3 process definition. Edit it, then run `pm3 revive`.\n");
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
    out.push_str(&format!("    exec {}\n", path_str(&cfg.exec_name)));
    let args: Vec<String> = cfg.exec_args.iter().map(|a| quote(a)).collect();
    if args.is_empty() {
        out.push_str("    args\n");
    } else {
        out.push_str(&format!("    args {}\n", args.join(" ")));
    }
    out.push_str(&format!("    cwd {}\n", path_str(&cfg.exec_dir)));
    out.push_str(&format!("    active {}\n", bool_lit(cfg.active)));
    out.push_str(&format!(
        "    restart autorestart={} max-restarts={} min-uptime-ms={}\n",
        bool_lit(cfg.restart.autorestart),
        cfg.restart.max_restarts,
        cfg.restart.min_uptime_ms
    ));
    out.push_str(&format!("    kill-timeout-ms {}\n", cfg.kill_timeout_ms));
    // Every setting is written out, so the file says exactly how the process runs.
    out.push_str(&format!(
        "    max-log-size-mb {}\n",
        cfg.max_log_size
            .unwrap_or(crate::config::DEFAULT_MAX_LOG_SIZE_MB)
    ));
    out.push_str("}\n");
    out
}

/// Line (1-based) of a byte offset, for error messages.
fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count() + 1
}

struct Ctx<'a> {
    text: &'a str,
}

impl Ctx<'_> {
    fn err(&self, node: &KdlNode, msg: impl std::fmt::Display) -> String {
        format!("line {}: {msg}", line_of(self.text, node.span().offset()))
    }

    /// The node's positional arguments; properties are rejected unless
    /// allowed, and so is a `{ ... }` block.
    fn args<'n>(&self, node: &'n KdlNode, props: &[&str]) -> Result<Vec<&'n KdlValue>, String> {
        if node.children().is_some_and(|c| !c.nodes().is_empty()) {
            return Err(self.err(node, format!("'{}' takes no block", node.name().value())));
        }
        self.entries(node, props)
    }

    fn entries<'n>(&self, node: &'n KdlNode, props: &[&str]) -> Result<Vec<&'n KdlValue>, String> {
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

    fn one<'n>(&self, node: &'n KdlNode) -> Result<&'n KdlValue, String> {
        match self.args(node, &[])?.as_slice() {
            [v] => Ok(v),
            _ => Err(self.err(node, format!("'{}' takes one value", node.name().value()))),
        }
    }

    fn string(&self, node: &KdlNode) -> Result<String, String> {
        self.one(node)?
            .as_string()
            .map(str::to_string)
            .ok_or_else(|| self.err(node, format!("'{}' must be a string", node.name().value())))
    }

    fn boolean(&self, node: &KdlNode, v: &KdlValue, what: &str) -> Result<bool, String> {
        v.as_bool()
            .ok_or_else(|| self.err(node, format!("{what} must be #true or #false")))
    }

    fn number<T: TryFrom<i128>>(
        &self,
        node: &KdlNode,
        v: &KdlValue,
        what: &str,
    ) -> Result<T, String> {
        v.as_integer()
            .and_then(|n| T::try_from(n).ok())
            .ok_or_else(|| self.err(node, format!("{what} must be a non-negative whole number")))
    }

    fn property<'n>(node: &'n KdlNode, key: &str) -> Option<&'n KdlValue> {
        node.entries()
            .iter()
            .rev()
            .find(|e| e.name().is_some_and(|n| n.value() == key))
            .map(|e| e.value())
    }

    /// The definition and whether it is in the 0.3 format (no `format=`).
    fn process(&self, node: &KdlNode) -> Result<(ProcessConfig, bool), String> {
        if node.name().value() != "process" {
            return Err(self.err(
                node,
                format!("expected 'process', found '{}'", node.name().value()),
            ));
        }
        let name = match self.entries(node, &["id", "format"])?.as_slice() {
            [v] => v
                .as_string()
                .ok_or_else(|| self.err(node, "the process name must be a string"))?
                .to_string(),
            _ => return Err(self.err(node, "'process' takes one name: process \"api\" { ... }")),
        };
        let id = match Self::property(node, "id") {
            Some(v) => Some(self.number::<u64>(node, v, "id")?),
            None => None,
        };
        let legacy = match Self::property(node, "format") {
            None => true,
            Some(v) => match self.number::<u64>(node, v, "format")? {
                FORMAT => false,
                n => {
                    return Err(self.err(
                        node,
                        format!("format={n} was written by a newer pm3 (this one reads format={FORMAT}); update pm3"),
                    ));
                }
            },
        };

        let mut exec = None;
        let mut cwd = None;
        let mut cfg = ProcessConfig::new(name, PathBuf::new(), PathBuf::new(), Vec::new());
        cfg.id = id;
        let mut seen = std::collections::HashSet::new();
        for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
            let key = child.name().value();
            if !seen.insert(key.to_string()) {
                return Err(self.err(child, format!("'{key}' is given twice")));
            }
            match key {
                "exec" => exec = Some(PathBuf::from(self.string(child)?)),
                "cwd" => cwd = Some(PathBuf::from(self.string(child)?)),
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
                    cfg.kill_timeout_ms =
                        self.number(child, self.one(child)?, "kill-timeout-ms")?;
                }
                "max-log-size-mb" => {
                    cfg.max_log_size =
                        Some(self.number(child, self.one(child)?, "max-log-size-mb")?);
                }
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
                        min_uptime_ms: self.number(
                            child,
                            need("min-uptime-ms")?,
                            "min-uptime-ms",
                        )?,
                    };
                }
                other => {
                    let mut msg = format!("unknown setting '{other}'");
                    if let Some(near) = crate::suggest::closest(other, SETTINGS.iter().copied()) {
                        msg.push_str(&format!(" (did you mean '{near}'?)"));
                    }
                    msg.push_str(&format!("; settings: {}", SETTINGS.join(", ")));
                    return Err(self.err(child, msg));
                }
            }
        }
        let missing: Vec<&str> = SETTINGS
            .iter()
            .copied()
            .filter(|k| !seen.contains(*k))
            .filter(|k| !(legacy && OPTIONAL_IN_0_3.contains(k)))
            .collect();
        if !missing.is_empty() {
            return Err(self.err(
                node,
                format!(
                    "process \"{}\" is missing {}: every setting must be present (a lost line is not filled in with a default)",
                    cfg.proc_name,
                    missing.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(", ")
                ),
            ));
        }
        cfg.exec_name = exec.ok_or_else(|| self.err(node, "'exec' is required"))?;
        cfg.exec_dir = cwd.ok_or_else(|| self.err(node, "'cwd' is required"))?;
        cfg.validate().map_err(|e| {
            // Point at the setting the message names, else at `process`.
            let at = node
                .children()
                .map(|c| c.nodes())
                .unwrap_or_default()
                .iter()
                .find(|c| {
                    let key = c.name().value();
                    e.starts_with(key)
                        || (key == "restart"
                            && (e.starts_with("max-restarts") || e.starts_with("min-uptime-ms")))
                })
                .unwrap_or(node);
            self.err(at, e)
        })?;
        Ok((cfg, legacy))
    }
}

fn parse_document(text: &str) -> Result<KdlDocument, String> {
    KdlDocument::parse(text).map_err(|e| {
        let first = e.diagnostics.first();
        let line = first.map(|d| line_of(text, d.span.offset())).unwrap_or(1);
        let msg = first
            .and_then(|d| d.message.clone().or_else(|| d.help.clone()))
            .unwrap_or_else(|| "invalid KDL".to_string());
        format!("line {line}: {msg}")
    })
}

/// Every `process` node of a document.
pub fn parse_processes(text: &str) -> Result<Vec<ProcessConfig>, String> {
    let doc = parse_document(text)?;
    let ctx = Ctx { text };
    doc.nodes()
        .iter()
        .map(|n| ctx.process(n).map(|(cfg, _)| cfg))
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
    let doc = parse_document(text)?;
    let ctx = Ctx { text };
    let (cfg, legacy) = match doc.nodes() {
        [node] => ctx.process(node)?,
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
pub const FORMAT: u64 = 2;

/// Settings pm3 0.3 left out at their defaults.
const OPTIONAL_IN_0_3: &[&str] = &["args", "max-log-size-mb"];

/// Settings a `process` block accepts.
pub const SETTINGS: &[&str] = &[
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
        ];
        let mut out = format!("process \"{name}\" format=2 {{\n");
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
        // Rewritten files are format 2 and strict.
        let new = to_kdl(&cfg);
        assert!(new.contains("process \"web\" format=2 id=4 {"), "{new}");
        assert!(!read_file(&new, "web").unwrap().1);
        let err = from_kdl(&file("web", Some(("args", None)))).unwrap_err();
        assert!(err.contains("missing 'args'"), "{err}");
        let err = from_kdl(&file("web", None).replace("format=2", "format=3")).unwrap_err();
        assert!(err.contains("newer pm3"), "{err}");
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
