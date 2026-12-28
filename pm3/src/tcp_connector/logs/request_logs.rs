//! `pm3 logs`: `HH:MM:SS name │ line`, one stable colour per process,
//! stderr in red; past lines first, then live output unless `--nostream`.

use crate::tcp_connector::{
    Result, decode_reply_line, open_command_stream, read_error, send_command,
};
use crate::ui;
use crossterm::style::Color;
use pm3_common::protocol::{Command, ErrorReport, parse_log_line};
use std::collections::HashMap;
use std::io::{BufRead, ErrorKind, Write};

pub struct LogsOptions {
    pub targets: Vec<String>,
    pub lines: Option<u64>,
    /// `Some(true)`: stderr only; `Some(false)`: stdout only.
    pub stderr_only: Option<bool>,
    pub timestamp: bool,
    pub follow: bool,
    pub raw: bool,
}

/// `HH:MM:SS` in UTC (no time zone database needed).
fn clock(ts_ms: u64) -> String {
    let secs = ts_ms / 1000;
    let day = secs % 86_400;
    format!("{:02}:{:02}:{:02}", day / 3600, day / 60 % 60, day % 60)
}

pub struct Printer {
    pub(crate) names: HashMap<u64, String>,
    pub(crate) name_width: usize,
    pub(crate) opts_timestamp: bool,
    pub(crate) raw: bool,
    pub(crate) stderr_only: Option<bool>,
}

impl Printer {
    pub(crate) fn line(
        &self,
        id: u64,
        stderr: bool,
        ts_ms: Option<u64>,
        text: &str,
    ) -> Option<String> {
        if self.stderr_only.is_some_and(|only_err| only_err != stderr) {
            return None;
        }
        let body = if stderr {
            ui::paint(text, Color::Red)
        } else {
            text.to_string()
        };
        if self.raw {
            return Some(body);
        }
        let name = self
            .names
            .get(&id)
            .cloned()
            .unwrap_or_else(|| id.to_string());
        let mut prefix = String::new();
        if self.opts_timestamp {
            let t = ts_ms.map(clock).unwrap_or_else(|| "--:--:--".into());
            prefix.push_str(&ui::dim(t));
            prefix.push(' ');
        }
        prefix.push_str(&ui::paint(
            ui::fit(&name, self.name_width),
            ui::id_color(id),
        ));
        let bar = if stderr {
            ui::paint(ui::glyphs().err_bar, Color::Red)
        } else {
            ui::dim(ui::glyphs().out_bar)
        };
        Some(format!("{prefix} {bar} {body}"))
    }
}

pub fn run(opts: LogsOptions) -> Result<()> {
    let mut targets = opts.targets;
    if targets.iter().any(|p| p == "all") {
        targets.clear();
    }
    let names = process_names().unwrap_or_default();
    if names.is_empty() {
        return Err(
            ErrorReport::new("there are no processes, so there are no logs")
                .hint("start one: pm3 start app.js")
                .hint("bring back saved ones: pm3 revive"),
        );
    }
    // The names shown: those named, a cluster's instances (`web:1`), or
    // every name for `@project` and the like.
    let named: Vec<&String> = names
        .iter()
        .filter(|(id, n)| {
            targets.iter().any(|t| {
                *t == **n
                    || *t == id.to_string()
                    || n.split_once(':').is_some_and(|(base, _)| base == t)
            })
        })
        .map(|(_, n)| n)
        .collect();
    let shown: Vec<&String> = if named.is_empty() {
        names.values().collect()
    } else {
        named
    };
    let printer = Printer {
        name_width: shown
            .iter()
            .map(|n| n.chars().count())
            .max()
            .unwrap_or(4)
            .clamp(4, 24),
        names,
        opts_timestamp: opts.timestamp,
        raw: opts.raw,
        stderr_only: opts.stderr_only,
    };

    let (mut reader, key) = open_command_stream(Command::Logs {
        targets,
        lines: opts.lines.unwrap_or(25),
        follow: opts.follow,
    })?;
    let stdout = std::io::stdout();
    let mut buf = String::new();
    loop {
        buf.clear();
        match reader.read_line(&mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            // The stream uses a short read timeout; it just means no output yet.
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => continue,
            Err(e) => return Err(read_error(e, "logs")),
        }
        let msg = decode_reply_line(&key, &buf)?;
        let msg = msg.strip_prefix("OK ").unwrap_or(&msg);
        if msg == "EOF" {
            break;
        }
        if msg == "LOGS" {
            continue;
        }
        if let Some(err) = msg.strip_prefix("ERR ") {
            return Err(ErrorReport::from_reply(err));
        }
        let Some(log) = msg.strip_prefix("LOG ").and_then(parse_log_line) else {
            continue;
        };
        let mut out = stdout.lock();
        for text in log.text.lines() {
            let text = text.trim_end();
            if text.is_empty() {
                continue;
            }
            if let Some(line) = printer.line(log.id, log.stderr, log.ts_ms, text) {
                // A closed pipe (`| head`) ends the command quietly.
                if writeln!(out, "{line}").is_err() {
                    return Ok(());
                }
            }
        }
        let _ = out.flush();
    }
    Ok(())
}

/// id → name of every process.
pub(crate) fn process_names() -> Result<HashMap<u64, String>> {
    let reply = send_command(Command::ListPrograms)?;
    let mut names = HashMap::new();
    let mut parts = reply.split_whitespace();
    while let (Some(id), Some(name)) = (parts.next(), parts.next()) {
        if let Ok(id) = id.parse() {
            names.insert(id, name.to_string());
        }
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printer() -> Printer {
        Printer {
            names: HashMap::from([(1, "api".to_string())]),
            name_width: 6,
            opts_timestamp: true,
            raw: false,
            stderr_only: None,
        }
    }

    #[test]
    fn prefixes_and_filters() {
        let p = printer();
        assert_eq!(
            p.line(1, false, Some(3_723_000), "hello").unwrap(),
            "01:02:03 api    │ hello"
        );
        assert_eq!(
            p.line(1, true, None, "boom").unwrap(),
            "--:--:-- api    ║ boom"
        );
        let only_err = Printer {
            stderr_only: Some(true),
            ..printer()
        };
        assert!(only_err.line(1, false, None, "x").is_none());
        let raw = Printer {
            raw: true,
            ..printer()
        };
        assert_eq!(raw.line(1, false, None, "x").unwrap(), "x");
    }
}
