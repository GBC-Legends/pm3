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

pub use pm3_common::envfile::{line, parse};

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
