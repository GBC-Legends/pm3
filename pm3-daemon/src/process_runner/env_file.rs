//! Each process's environment lives in its own file,
//! `~/.pm3/processes/NAME/.env`, and is all the process gets: it is started
//! with an empty environment plus that file, read again at every (re)start.
//! Nothing leaks in from the daemon, `pm3.env` or other processes.
//!
//! The file is created on `pm3 start` (or when an older config is migrated)
//! with a base taken from the daemon's environment: PATH, HOME, locale and
//! the like, the app defaults of `pm3.env`, `PYTHONUNBUFFERED=1`, then the
//! `--env` values. After that it belongs to the user.
//!
//! Format: `KEY=value` lines, optional `export `, `#` comments, values in
//! double quotes (with `\n`, `\t`, `\"`, `\\`, `\$` escapes) or single quotes
//! (literal). No `$VAR` expansion: what is written is what the process gets.

use pm3_common::config::validate_env;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = ".env";

/// Taken from the daemon's environment when a file is created.
#[cfg(unix)]
const BASE: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "SHELL", "LANG", "LANGUAGE", "LC_ALL", "TZ", "TMPDIR",
];
#[cfg(windows)]
const BASE: &[&str] = &[
    "PATH",
    "PATHEXT",
    "SystemRoot",
    "SystemDrive",
    "windir",
    "ComSpec",
    "TEMP",
    "TMP",
    "USERNAME",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "CommonProgramFiles",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
];

pub fn path(proc_name: &str) -> PathBuf {
    crate::utils::pm3_safe_dir::pm3_home_dir_safe()
        .join("processes")
        .join(proc_name)
        .join(FILE_NAME)
}

fn parse_value(raw: &str, line: usize) -> Result<String, String> {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.chars();
        loop {
            match chars.next() {
                None => return Err(format!("line {line}: missing closing \"")),
                Some('"') => break,
                Some('\\') => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some(c @ ('"' | '\\' | '$' | '\'')) => out.push(c),
                    Some(c) => return Err(format!("line {line}: unknown escape \\{c}")),
                    None => return Err(format!("line {line}: missing closing \"")),
                },
                Some(c) => out.push(c),
            }
        }
        let tail = chars.as_str().trim();
        if !tail.is_empty() && !tail.starts_with('#') {
            return Err(format!("line {line}: text after the closing quote"));
        }
        Ok(out)
    } else if let Some(rest) = raw.strip_prefix('\'') {
        let Some((value, tail)) = rest.split_once('\'') else {
            return Err(format!("line {line}: missing closing '"));
        };
        let tail = tail.trim();
        if !tail.is_empty() && !tail.starts_with('#') {
            return Err(format!("line {line}: text after the closing quote"));
        }
        Ok(value.to_string())
    } else {
        // Unquoted: up to a ` #` comment.
        let value = match raw.find(" #") {
            Some(i) => &raw[..i],
            None => raw,
        };
        Ok(value.trim_end().to_string())
    }
}

/// Parses a whole file. Later lines win over earlier ones for the same key.
pub fn parse(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut vars = BTreeMap::new();
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("line {n}: expected KEY=value"));
        };
        let key = key.trim();
        if key.chars().any(|c| c.is_whitespace() || "\"'#$".contains(c)) {
            return Err(format!("line {n}: invalid variable name '{key}'"));
        }
        let value = parse_value(value, n)?;
        validate_env(key, &value).map_err(|e| format!("line {n}: {e}"))?;
        vars.insert(key.to_string(), value);
    }
    Ok(vars)
}

fn quote(value: &str) -> String {
    let plain = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:,@+%=".contains(c));
    if plain {
        return value.to_string();
    }
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '$' => out.push_str("\\$"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn line(key: &str, value: &str) -> String {
    format!("{key}={}", quote(value))
}

fn write_private(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("env.tmp");
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        io::Write::write_all(&mut file, text.as_bytes())?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// The base a new file starts from.
fn base() -> BTreeMap<String, String> {
    let mut vars: BTreeMap<String, String> = BASE
        .iter()
        .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
        .collect();
    for (k, v) in crate::daemon_config::app_env_defaults() {
        vars.insert(k.clone(), v.clone());
    }
    vars.insert("PYTHONUNBUFFERED".into(), "1".into());
    vars
}

fn render(vars: &BTreeMap<String, String>) -> String {
    let mut text = String::from(
        "# Environment of this process, and all of it: nothing else is inherited.\n\
         # Edit it, then `pm3 restart NAME`. KEY=value per line; no $VAR expansion.\n",
    );
    for (k, v) in vars {
        text.push_str(&line(k, v));
        text.push('\n');
    }
    text
}

/// Makes sure the file exists, then sets `overrides` in it. A new file gets
/// the base plus `overrides`; an existing one keeps its other lines.
pub fn prepare(proc_name: &str, overrides: &BTreeMap<String, String>) -> anyhow::Result<PathBuf> {
    let path = path(proc_name);
    match std::fs::read_to_string(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let mut vars = base();
            vars.extend(overrides.iter().map(|(k, v)| (k.clone(), v.clone())));
            write_private(&path, &render(&vars))?;
        }
        Err(e) => return Err(anyhow::anyhow!("cannot read {}: {e}", path.display())),
        Ok(text) if !overrides.is_empty() => {
            parse(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
            let mut out = String::with_capacity(text.len());
            for l in text.lines() {
                let t = l.trim();
                let t = t.strip_prefix("export ").unwrap_or(t);
                let key = t.split_once('=').map(|(k, _)| k.trim());
                let replaced =
                    !t.starts_with('#') && key.is_some_and(|k| overrides.contains_key(k));
                if !replaced {
                    out.push_str(l);
                    out.push('\n');
                }
            }
            for (k, v) in overrides {
                out.push_str(&line(k, v));
                out.push('\n');
            }
            write_private(&path, &out)?;
        }
        Ok(_) => {}
    }
    Ok(path)
}

/// The environment to start the process with: its file, created with the
/// base if missing.
pub fn load(proc_name: &str) -> anyhow::Result<BTreeMap<String, String>> {
    let path = prepare(proc_name, &BTreeMap::new())?;
    let text = std::fs::read_to_string(&path)
        .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", path.display()))?;
    parse(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))
}

/// Removes the file of a deleted process.
pub fn remove(proc_name: &str) {
    let path = path(proc_name);
    if let Err(e) = std::fs::remove_file(&path)
        && e.kind() != io::ErrorKind::NotFound
    {
        eprintln!("[pm3] cannot remove {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quotes_comments_and_export() {
        let text = "\u{feff}# c\n\nexport A=1\nB = two words # note\nC=\"x \\\"y\\\" \\n \\$HOME\"\nD='$HOME \\n'\nE=\nA=3\n";
        let vars = parse(text).unwrap();
        let get = |k: &str| vars.get(k).map(String::as_str);
        assert_eq!(get("A"), Some("3"));
        assert_eq!(get("B"), Some("two words"));
        assert_eq!(get("C"), Some("x \"y\" \n $HOME"));
        assert_eq!(get("D"), Some("$HOME \\n"));
        assert_eq!(get("E"), Some(""));
    }

    #[test]
    fn rejects_broken_lines() {
        for bad in ["NOVALUE", "A=\"open", "MY KEY=x", "A='x' y", "A=\"\\q\""] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn written_values_read_back_unchanged() {
        let values = [
            "plain",
            "",
            "with space",
            "q\"uo'te",
            "back\\slash",
            "$NOT_EXPANDED",
            "a\nb\tc",
            "x # y",
            "ünï",
        ];
        let text: String = values
            .iter()
            .enumerate()
            .map(|(i, v)| line(&format!("K{i}"), v) + "\n")
            .collect();
        let vars = parse(&text).unwrap();
        for (i, v) in values.iter().enumerate() {
            assert_eq!(vars[&format!("K{i}")], *v);
        }
    }
}
