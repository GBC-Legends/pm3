//! `pm3 logs NAME --since 2h --grep error [-i]`: searches the log files and
//! their gzip archives here, in the CLI. The daemon only says where the files
//! are (`describe`) and writes out what it still holds in memory first.
//!
//! With `log-timestamps #true` every line carries its time, so `--since` is
//! exact; a line without one (a continuation, or written before the setting)
//! takes the time of the line before it. Without timestamps, `--since` can
//! only skip whole files last written before that time, and says so.

use super::request_logs::{Printer, process_names};
use crate::tcp_connector::{Result, decode_reply_line, open_command_stream, send_command};
use crate::ui;
use crossterm::style::Color;
use pm3_common::protocol::{Command, ErrorReport};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub struct SearchOptions {
    pub targets: Vec<String>,
    pub since: Option<Duration>,
    pub grep: Option<String>,
    pub ignore_case: bool,
    /// `Some(true)`: stderr only; `Some(false)`: stdout only.
    pub stderr_only: Option<bool>,
    pub raw: bool,
}

/// What a line must satisfy.
pub struct Filter {
    /// Unix milliseconds.
    pub cutoff: Option<i64>,
    pub needle: Option<String>,
    pub ignore_case: bool,
}

impl Filter {
    fn text_matches(&self, line: &str) -> bool {
        match &self.needle {
            None => true,
            Some(n) if self.ignore_case => line.to_lowercase().contains(n),
            Some(n) => line.contains(n.as_str()),
        }
    }
}

/// The files of one log, oldest first: archives (`stdout.5.log.gz` ...
/// `stdout.1.log.gz`), rotations not yet compressed, then the current file.
pub fn files_of(current: &Path) -> Vec<PathBuf> {
    let Some(dir) = current.parent() else {
        return vec![current.to_path_buf()];
    };
    let stem = current
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut archives: Vec<(u32, PathBuf)> = Vec::new();
    let mut pending: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(&format!("{stem}.")) else {
            continue;
        };
        if let Some(n) = rest.strip_suffix(".log.gz").and_then(|n| n.parse().ok()) {
            archives.push((n, entry.path()));
        } else if rest.ends_with(".rotating") {
            pending.push(entry.path());
        }
    }
    archives.sort_by_key(|a| std::cmp::Reverse(a.0));
    pending.sort();
    let mut all: Vec<PathBuf> = archives.into_iter().map(|(_, p)| p).collect();
    all.extend(pending);
    if current.exists() {
        all.push(current.to_path_buf());
    }
    all
}

fn modified_ms(path: &Path) -> Option<i64> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?;
    let d = t.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    Some(d.as_millis() as i64)
}

/// Calls `found` with every matching line of `files` (oldest first). Returns
/// whether `--since` had to go by file times (lines without a time).
pub fn search_files(
    files: &[PathBuf],
    timestamps: bool,
    filter: &Filter,
    found: &mut dyn FnMut(&str) -> bool,
) -> std::io::Result<bool> {
    let mut approximate = false;
    // The time of the last line that had one.
    let mut last_ts: Option<i64> = None;
    for path in files {
        let modified = modified_ms(path);
        if let (Some(cutoff), Some(m)) = (filter.cutoff, modified)
            && m < cutoff
        {
            // Written to last before the cutoff: every line in it is older.
            continue;
        }
        let file = match std::fs::File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let reader: Box<dyn Read> = if path.extension().is_some_and(|e| e == "gz") {
            Box::new(flate2::read::MultiGzDecoder::new(file))
        } else {
            Box::new(file)
        };
        let mut reader = BufReader::with_capacity(64 * 1024, reader);
        let mut raw = Vec::with_capacity(256);
        loop {
            raw.clear();
            if reader.read_until(b'\n', &mut raw)? == 0 {
                break;
            }
            let line = String::from_utf8_lossy(&raw);
            let line = line.trim_end_matches(['\n', '\r']);
            if let Some(cutoff) = filter.cutoff {
                let ts = if timestamps {
                    pm3_common::time::parse_iso8601(line).or(last_ts)
                } else {
                    None
                };
                match ts {
                    Some(ts) => {
                        last_ts = Some(ts);
                        if ts < cutoff {
                            continue;
                        }
                    }
                    // No time to go by: the file's time let it through.
                    None => approximate = true,
                }
            }
            if filter.text_matches(line) && !found(line) {
                return Ok(approximate);
            }
        }
    }
    Ok(approximate)
}

/// Has the daemon write out what it still holds in memory.
fn flush_daemon(targets: &[String]) {
    let Ok((mut reader, key)) = open_command_stream(Command::Logs {
        targets: targets.to_vec(),
        lines: 0,
        follow: false,
    }) else {
        return;
    };
    let mut buf = String::new();
    while matches!(reader.read_line(&mut buf), Ok(n) if n > 0) {
        let done = decode_reply_line(&key, &buf)
            .map(|m| m.contains("EOF") || m.starts_with("ERR"))
            .unwrap_or(true);
        if done {
            break;
        }
        buf.clear();
    }
}

pub fn run(opts: SearchOptions) -> Result<()> {
    let names = process_names()?;
    if names.is_empty() {
        return Err(
            ErrorReport::new("there are no processes, so there are no logs")
                .hint("start one: pm3 start app.js"),
        );
    }
    let all = opts.targets.is_empty() || opts.targets.iter().any(|t| t == "all");
    let mut chosen: Vec<(u64, String)> = names
        .iter()
        .filter(|(id, n)| all || opts.targets.iter().any(|t| t == *n || *t == id.to_string()))
        .map(|(id, n)| (*id, n.clone()))
        .collect();
    chosen.sort();
    if !all {
        // An unknown name gets the daemon's explanation.
        for t in &opts.targets {
            if !chosen.iter().any(|(id, n)| n == t || id.to_string() == *t) {
                send_command(Command::Describe { target: t.clone() })?;
            }
        }
    }
    flush_daemon(&opts.targets);

    let now = pm3_common::time::now_unix_ms();
    let filter = Filter {
        cutoff: opts.since.map(|d| now - d.as_millis() as i64),
        needle: opts.grep.as_ref().map(|g| {
            if opts.ignore_case {
                g.to_lowercase()
            } else {
                g.clone()
            }
        }),
        ignore_case: opts.ignore_case,
    };
    let printer = Printer {
        name_width: chosen
            .iter()
            .map(|(_, n)| n.chars().count())
            .max()
            .unwrap_or(4)
            .clamp(4, 24),
        names: names.clone(),
        opts_timestamp: false,
        raw: opts.raw,
        stderr_only: opts.stderr_only,
    };

    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut json_matches = Vec::new();
    let mut count = 0usize;
    let mut approximate: Vec<String> = Vec::new();
    let mut closed = false;
    for (id, name) in &chosen {
        let reply = send_command(Command::Describe {
            target: id.to_string(),
        })?;
        let info: serde_json::Value = serde_json::from_str(&reply)
            .map_err(|e| ErrorReport::new("unexpected reply from the daemon").detail("cause", e))?;
        let timestamps = info["config"]["log_timestamps"].as_bool().unwrap_or(false);
        for (stream, stderr) in [("stdout", false), ("stderr", true)] {
            if opts.stderr_only.is_some_and(|only_err| only_err != stderr) {
                continue;
            }
            let Some(current) = info["logs"][stream].as_str() else {
                continue;
            };
            let files = files_of(Path::new(current));
            let mut found = |line: &str| {
                count += 1;
                if ui::json() {
                    json_matches
                        .push(serde_json::json!({ "name": name, "stream": stream, "line": line }));
                    return true;
                }
                match printer.line(*id, stderr, None, line) {
                    Some(text) => {
                        // A closed pipe (`| head`) ends the search quietly.
                        let ok = writeln!(out, "{text}").is_ok();
                        closed |= !ok;
                        ok
                    }
                    None => true,
                }
            };
            let rough = search_files(&files, timestamps, &filter, &mut found).map_err(|e| {
                ErrorReport::new(format!("cannot read the {stream} log of {name}"))
                    .detail("file", current)
                    .detail("cause", e)
            })?;
            if closed {
                return Ok(());
            }
            if rough && !approximate.contains(name) {
                approximate.push(name.clone());
            }
        }
    }
    let _ = out.flush();
    if ui::json() {
        println!(
            "{}",
            serde_json::json!({ "ok": true, "matches": json_matches, "approximate": approximate })
        );
        return Ok(());
    }
    let mut summary = format!("{count} line{}", if count == 1 { "" } else { "s" });
    if !approximate.is_empty() {
        summary.push_str(&format!(
            " · {}: lines without a time (log-timestamps #false), so --since kept whole files written in that time; the result is approximate",
            approximate.join(", ")
        ));
    }
    eprintln!("{}", ui::paint(summary, Color::DarkGrey));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pm3-search-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn gz(path: &Path, text: &str) {
        let mut e = flate2::write::GzEncoder::new(
            std::fs::File::create(path).unwrap(),
            flate2::Compression::default(),
        );
        e.write_all(text.as_bytes()).unwrap();
        e.finish().unwrap();
    }

    fn found(files: &[PathBuf], timestamps: bool, filter: &Filter) -> (Vec<String>, bool) {
        let mut lines = Vec::new();
        let rough = search_files(files, timestamps, filter, &mut |l| {
            lines.push(l.to_string());
            true
        })
        .unwrap();
        (lines, rough)
    }

    #[test]
    fn archives_come_first_and_are_read() {
        let d = dir("order");
        let log = d.join("stdout.log");
        gz(&d.join("stdout.2.log.gz"), "oldest error\n");
        gz(&d.join("stdout.1.log.gz"), "older Error\nfine\n");
        std::fs::write(
            d.join("stdout.000000000000000000000001.rotating"),
            "pending error\n",
        )
        .unwrap();
        std::fs::write(&log, "current error\n").unwrap();
        std::fs::write(d.join("stderr.log"), "not this error\n").unwrap();
        let files = files_of(&log);
        assert_eq!(files.len(), 4);
        let grep = |needle: &str, ignore_case| Filter {
            cutoff: None,
            needle: Some(needle.into()),
            ignore_case,
        };
        let (lines, _) = found(&files, false, &grep("error", false));
        assert_eq!(lines, ["oldest error", "pending error", "current error"]);
        let (lines, _) = found(&files, false, &grep("error", true));
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[1], "older Error");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn since_goes_by_the_time_in_each_line() {
        let d = dir("since");
        let log = d.join("stdout.log");
        let now = pm3_common::time::now_unix_ms();
        let stamp = |ms: i64| pm3_common::time::local_iso8601(ms);
        let text = format!(
            "{} old line\n{} new line\n  continued\nno time here\n",
            stamp(now - 3 * 3_600_000),
            stamp(now - 60_000)
        );
        std::fs::write(&log, text).unwrap();
        let since = Filter {
            cutoff: Some(now - 3_600_000),
            needle: None,
            ignore_case: false,
        };
        let (lines, rough) = found(std::slice::from_ref(&log), true, &since);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].ends_with("new line") && !rough);
        // Without timestamps the whole recent file counts, and that is said.
        let (lines, rough) = found(std::slice::from_ref(&log), false, &since);
        assert_eq!(lines.len(), 4);
        assert!(rough);
        // A file last written before the cutoff is skipped.
        let past = Filter {
            cutoff: Some(now + 3_600_000),
            needle: None,
            ignore_case: false,
        };
        assert!(found(&[log], false, &past).0.is_empty());
        let _ = std::fs::remove_dir_all(d);
    }
}
