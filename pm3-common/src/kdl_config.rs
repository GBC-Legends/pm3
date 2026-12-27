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
//! Only `exec` and `cwd` are required. Environment variables are not part of
//! the definition: they live in the process's own `.env` file. A document may
//! hold several `process` nodes (see [`parse_processes`]).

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
    out.push_str(&format!("process {}", quote(&cfg.proc_name)));
    if let Some(id) = cfg.id {
        out.push_str(&format!(" id={id}"));
    }
    out.push_str(" {\n");
    out.push_str(&format!("    exec {}\n", path_str(&cfg.exec_name)));
    if !cfg.exec_args.is_empty() {
        let args: Vec<String> = cfg.exec_args.iter().map(|a| quote(a)).collect();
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
    if let Some(mb) = cfg.max_log_size {
        out.push_str(&format!("    max-log-size-mb {mb}\n"));
    }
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

    fn process(&self, node: &KdlNode) -> Result<ProcessConfig, String> {
        if node.name().value() != "process" {
            return Err(self.err(
                node,
                format!("expected 'process', found '{}'", node.name().value()),
            ));
        }
        let name = match self.entries(node, &["id"])?.as_slice() {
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
                    let mut policy = RestartPolicy::default();
                    if let Some(v) = Self::property(child, "autorestart") {
                        policy.autorestart = self.boolean(child, v, "autorestart")?;
                    }
                    if let Some(v) = Self::property(child, "max-restarts") {
                        policy.max_restarts = self.number(child, v, "max-restarts")?;
                    }
                    if let Some(v) = Self::property(child, "min-uptime-ms") {
                        policy.min_uptime_ms = self.number(child, v, "min-uptime-ms")?;
                    }
                    cfg.restart = policy;
                }
                other => return Err(self.err(child, format!("unknown setting '{other}'"))),
            }
        }
        cfg.exec_name = exec.ok_or_else(|| self.err(node, "'exec' is required"))?;
        cfg.exec_dir = cwd.ok_or_else(|| self.err(node, "'cwd' is required"))?;
        cfg.validate().map_err(|e| self.err(node, e))?;
        Ok(cfg)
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
    doc.nodes().iter().map(|n| ctx.process(n)).collect()
}

/// A saved definition: exactly one `process` node.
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
        assert_eq!(from_kdl(&to_kdl(&cfg)).unwrap(), cfg);
    }

    #[test]
    fn minimal_files_take_defaults() {
        let text = format!(
            "process \"web\" {{\n    exec {}\n    cwd {}\n}}\n",
            quote(&abs("bin/x").to_string_lossy()),
            quote(&abs("w").to_string_lossy())
        );
        let cfg = from_kdl(&text).unwrap();
        assert!(cfg.active && cfg.restart.autorestart && cfg.exec_args.is_empty());
        assert_eq!(cfg.id, None);
    }

    #[test]
    fn errors_name_the_line() {
        let exec = quote(&abs("x").to_string_lossy());
        let cases = [
            (
                format!("process \"a\" {{\n exec {exec}\n cwd {exec}\n colour 1\n}}"),
                "line 4: unknown setting 'colour'",
            ),
            (
                format!("process \"a\" {{\n exec {exec}\n}}"),
                "'cwd' is required",
            ),
            (
                format!("process \"a\" {{\n exec {exec}\n cwd {exec}\n active 1\n}}"),
                "line 4: active must be",
            ),
            (
                format!("process \"a\" {{\n exec {exec}\n exec {exec}\n cwd {exec}\n}}"),
                "line 3: 'exec' is given twice",
            ),
            (
                format!("process \"a/b\" {{\n exec {exec}\n cwd {exec}\n}}"),
                "contains '/'",
            ),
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
    fn documents_can_hold_several_processes() {
        let one = |n: &str| {
            format!(
                "process \"{n}\" {{ exec {}; cwd {}; }}\n",
                quote(&abs("x").to_string_lossy()),
                quote(&abs("y").to_string_lossy())
            )
        };
        let text = format!("// two apps\n{}{}", one("a"), one("b"));
        let all = parse_processes(&text).unwrap();
        assert_eq!(all.len(), 2);
        assert!(from_kdl(&text).is_err());
    }
}
