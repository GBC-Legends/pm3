//! `pm3 export`: writes `infra.pm3.kdl` from what pm3 runs now, leaving out
//! settings that have their default (all of them with `--full`). The writer
//! is shared with `pm3 import --to`, which does the same from PM2.
//!
//! Values of variables never go into the infra file. A process that has its
//! own gets `env-file "./.env.NAME"`; that file is written only with
//! `--with-env`. Without it `pm3 up` refuses to run until it exists, so
//! variables cannot get lost unnoticed.

use crate::tcp_connector::apply::canonical;
use crate::tcp_connector::{Result, send_command, status};
use crate::ui;
use crate::utils::start_helpers::search_in_path;
use crossterm::style::Color;
use pm3_common::config::ProcessConfig;
use pm3_common::protocol::{Command, ErrorReport};
use pm3_common::{envfile, infra};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Where the infra file goes.
pub struct Target {
    /// `-`: standard output.
    pub file: PathBuf,
    pub with_env: bool,
    pub force: bool,
    /// Write every setting, defaults included.
    pub full: bool,
}

pub struct ExportOptions {
    pub target: Target,
    pub only: Vec<String>,
}

/// Programs in these directories are written by name: they are found on any
/// server and in any shell. Others (nvm, a venv) keep their full path.
const SYSTEM_DIRS: &[&str] = &["/usr/local/bin", "/usr/bin", "/bin"];

/// `path` relative to `dir` if it is inside, also when it was reached through
/// a symlink. The last part is not resolved: a venv's `python` is a link.
fn inside(dir: &Path, path: &Path) -> Option<PathBuf> {
    if path.starts_with(dir) {
        return Some(infra::relative_to(dir, path));
    }
    let resolved = canonical(path.parent()?).ok()?.join(path.file_name()?);
    resolved
        .starts_with(dir)
        .then(|| infra::relative_to(dir, &resolved))
}

fn relative(cfg: &mut ProcessConfig, dir: &Path) {
    let cwd = canonical(&cfg.exec_dir).unwrap_or_else(|_| cfg.exec_dir.clone());
    // Arguments of a project's entity are as its file wrote them.
    let args: &mut [String] = if cfg.infra_file.is_some() {
        &mut []
    } else {
        &mut cfg.exec_args
    };
    for arg in args {
        // Script paths: `pm3 start` made them absolute.
        let path = Path::new(arg.as_str());
        if path.is_absolute()
            && path.is_file()
            && let Some(short) = inside(&cwd, path).and_then(|p| p.to_str().map(String::from))
        {
            *arg = short;
        }
    }
    if cwd.starts_with(dir) {
        cfg.exec_dir = infra::relative_to(dir, &cwd);
    }
    if let Some(logs) = cfg.log_dir.take() {
        cfg.log_dir = Some(inside(dir, &logs).unwrap_or(logs));
    }
    let system = cfg
        .exec_name
        .parent()
        .is_some_and(|d| SYSTEM_DIRS.iter().any(|s| d == Path::new(s)));
    if let Some(short) = inside(dir, &cfg.exec_name) {
        cfg.exec_name = short;
    } else if system
        && let Some(name) = cfg.exec_name.file_name().map(PathBuf::from)
        && name.to_str().and_then(search_in_path).as_ref() == Some(&cfg.exec_name)
    {
        cfg.exec_name = name;
    }
}

/// Writes `text` completely or not at all.
pub(crate) fn write_file(path: &Path, text: &str, private: bool) -> std::io::Result<()> {
    let mut name = std::ffi::OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut file = options.open(&tmp)?;
    let result = file
        .write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .and_then(|_| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Writes the infra file for `processes` (absolute paths; `env` holds the
/// variables that are the process's own) and says what is left to do.
pub fn write(mut processes: Vec<ProcessConfig>, target: &Target) -> Result<()> {
    let stdout = target.file.as_os_str() == "-";
    if stdout && target.with_env {
        return Err(
            ErrorReport::new("--with-env needs a file to put the env files next to")
                .hint("name the infra file instead of -"),
        );
    }
    let parent = match target.file.parent() {
        Some(p) if !stdout && !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let dir = canonical(parent).map_err(|e| {
        ErrorReport::new("cannot use the infra file's directory")
            .detail("directory", parent.display())
            .detail("cause", e)
    })?;

    // Env files to write, and those the user has to provide: file, variables.
    let mut env_files: Vec<(PathBuf, BTreeMap<String, String>)> = Vec::new();
    let mut missing: Vec<(PathBuf, Vec<String>)> = Vec::new();
    for cfg in &mut processes {
        let vars = std::mem::take(&mut cfg.env);
        relative(cfg, &dir);
        cfg.env_file = match cfg.env_file.take() {
            // It came from an infra file: that env file is in use already.
            Some(file) if file.is_file() => Some(inside(&dir, &file).unwrap_or(file)),
            _ if vars.is_empty() => None,
            _ => {
                let name = format!(".env.{}", cfg.proc_name);
                let path = dir.join(&name);
                if target.with_env {
                    env_files.push((path, vars));
                } else if !path.is_file() {
                    missing.push((path, vars.into_keys().collect()));
                }
                Some(PathBuf::from(format!("./{name}")))
            }
        };
    }
    // One project when they all have the same; otherwise the directory's name.
    let project = processes
        .first()
        .and_then(|p| p.project.clone())
        .filter(|name| processes.iter().all(|p| p.project.as_ref() == Some(name)))
        .or_else(|| infra::default_project(&dir.join(infra::FILE_NAME)))
        .unwrap_or_else(|| "app".into());
    let text = infra::render_with(Some(&project), None, &processes, target.full);
    if stdout {
        print!("{text}");
        return Ok(());
    }

    let file = dir.join(target.file.file_name().ok_or_else(|| {
        ErrorReport::new("the infra file needs a file name").detail("given", target.file.display())
    })?);
    if !target.force {
        let exist: Vec<String> = std::iter::once(&file)
            .chain(env_files.iter().map(|(p, _)| p))
            .filter(|p| p.exists())
            .map(|p| p.display().to_string())
            .collect();
        if !exist.is_empty() {
            return Err(ErrorReport::new("already exists; nothing was written")
                .detail("files", exist.join("\n"))
                .hint("write somewhere else, or replace them: --force"));
        }
    }
    let failed = |path: &Path, e: std::io::Error| {
        ErrorReport::new("cannot write a file")
            .detail("file", path.display())
            .detail("cause", e)
    };
    for (path, vars) in &env_files {
        let mut text = String::from("# Secrets: keep this file out of git.\n");
        for (k, v) in vars {
            text.push_str(&envfile::line(k, v));
            text.push('\n');
        }
        write_file(path, &text, true).map_err(|e| failed(path, e))?;
    }
    // Last: it names the others.
    write_file(&file, &text, false).map_err(|e| failed(&file, e))?;

    if ui::json() {
        println!(
            "{}",
            serde_json::json!({
                "ok": true,
                "file": file,
                "processes": processes.iter().map(|c| &c.proc_name).collect::<Vec<_>>(),
                "env_files": env_files.iter().map(|(p, _)| p).collect::<Vec<_>>(),
                "missing_env_files": missing.iter()
                    .map(|(p, keys)| serde_json::json!({ "file": p, "variables": keys }))
                    .collect::<Vec<_>>(),
            })
        );
        return Ok(());
    }
    println!(
        "{} {} written: {}",
        ui::paint(ui::ok_mark(), Color::Green),
        file.display(),
        processes
            .iter()
            .map(|c| c.proc_name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    for (path, vars) in &env_files {
        println!(
            "{} {} written ({} variable{}) · keep it out of git",
            ui::paint(ui::warn_mark(), Color::Yellow),
            path.display(),
            vars.len(),
            if vars.len() == 1 { "" } else { "s" }
        );
    }
    for (path, keys) in &missing {
        println!(
            "{} {} does not exist yet; it needs: {}",
            ui::paint(ui::warn_mark(), Color::Yellow),
            path.display(),
            keys.join(", ")
        );
    }
    if !missing.is_empty() {
        println!(
            "  pm3 up needs these files; --with-env --force writes them with the current values"
        );
    }
    Ok(())
}

pub fn run(opts: ExportOptions) -> Result<()> {
    let all = status::fetch()?;
    if all.is_empty() {
        return Err(ErrorReport::new("pm3 manages no processes; there is nothing to export")
            .hint("start some first (pm3 start ...), or take them from PM2: pm3 import --to infra.pm3.kdl"));
    }
    // An unknown name gets the daemon's explanation.
    let names: Vec<String> = if opts.only.is_empty() {
        let mut names: Vec<String> = Vec::new();
        for p in all {
            // A cluster is listed once per instance.
            if !names.contains(&p.name) {
                names.push(p.name);
            }
        }
        names
    } else {
        opts.only
    };
    let mut processes: Vec<ProcessConfig> = Vec::new();
    for target in names {
        let reply = send_command(Command::Describe { target })?;
        let bad = |e: String| {
            ErrorReport::new("unexpected reply from the daemon")
                .detail("cause", e)
                .hint("if pm3 was just updated, the daemon may still be the old one: restart it")
        };
        let info: serde_json::Value =
            serde_json::from_str(&reply).map_err(|e| bad(e.to_string()))?;
        let mut cfg: ProcessConfig =
            serde_json::from_value(info["config"].clone()).map_err(|e| bad(e.to_string()))?;
        let keys: Vec<String> = serde_json::from_value(info["env_custom_keys"].clone())
            .map_err(|e| bad(e.to_string()))?;
        if !keys.is_empty() {
            let file = info["env_file"].as_str().unwrap_or_default();
            let vars = std::fs::read_to_string(file)
                .map_err(|e| e.to_string())
                .and_then(|text| envfile::parse(&text))
                .map_err(|e| {
                    ErrorReport::new(format!("cannot read the variables of {}", cfg.proc_name))
                        .detail("file", file)
                        .detail("cause", e)
                })?;
            cfg.env = vars.into_iter().filter(|(k, _)| keys.contains(k)).collect();
        }
        if !processes.iter().any(|p| p.proc_name == cfg.proc_name) {
            processes.push(cfg);
        }
    }
    let owners: Vec<Option<PathBuf>> = processes.iter().map(|p| p.infra_file.clone()).collect();
    write(processes, &opts.target)?;
    if opts.target.file.as_os_str() != "-" && !ui::json() {
        let file = canonical(&opts.target.file).ok();
        if file.is_some() && owners.iter().all(|o| o.as_ref() == file.as_ref()) {
            // Rewritten in place, e.g. in the newest format: nothing should change.
            println!(
                "{} pm3 up --dry-run   shows that the processes already match the file",
                ui::paint("next:", Color::Cyan)
            );
        } else {
            println!(
                "{} pm3 up --adopt --dry-run   shows what changes when the file takes these processes over",
                ui::paint("next:", Color::Cyan)
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_inside_the_project_become_relative() {
        let dir = std::env::temp_dir().join(format!("pm3-export-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("web")).unwrap();
        std::fs::write(dir.join("web/server.js"), "").unwrap();
        let dir = canonical(&dir).unwrap();
        let script = dir.join("web/server.js").display().to_string();
        let mut cfg = ProcessConfig::new(
            "web".into(),
            dir.join("web"),
            dir.join("bin/node"),
            vec![script, "--port".into(), "3000".into()],
        );
        relative(&mut cfg, &dir);
        assert_eq!(cfg.exec_dir, PathBuf::from("./web"));
        assert_eq!(cfg.exec_name, PathBuf::from("./bin/node"));
        // Arguments are relative to the working directory, not to the file.
        assert_eq!(cfg.exec_args, ["./server.js", "--port", "3000"]);

        let elsewhere = std::env::temp_dir().join("pm3-elsewhere/node");
        cfg.exec_name = elsewhere.clone();
        relative(&mut cfg, &dir);
        assert_eq!(cfg.exec_name, elsewhere);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
