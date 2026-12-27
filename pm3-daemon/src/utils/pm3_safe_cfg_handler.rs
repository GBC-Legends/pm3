use crate::models::pm3_config::{PmProcessConfig, parse_legacy_proc};
use crate::process_runner::env_file;
use pm3_common::kdl_config;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub(crate) fn configs_dir() -> PathBuf {
    crate::utils::pm3_safe_dir::pm3_home_dir_safe().join("configs")
}

fn rank(path: &Path) -> u8 {
    match path.extension().and_then(OsStr::to_str) {
        Some("kdl") => 0,
        Some("json") => 1,
        _ => 2,
    }
}

/// Loads saved process definitions: `<name>.kdl`, plus older `<name>.json`
/// (0.2) and `<name>.proc` (0.1) files that have no KDL counterpart. Those are
/// migrated in place: written as KDL, their environment moved into the
/// process's `.env`, the old file removed. Invalid files are reported and
/// skipped so one bad definition cannot prevent the others from being restored.
pub(crate) fn parse_configs() -> io::Result<Vec<PmProcessConfig>> {
    let dir = configs_dir();
    fs::create_dir_all(&dir)?;
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    // KDL first, so it wins over an older file for the same name.
    paths.sort_by_key(|p| (rank(p), p.clone()));

    let mut seen = HashSet::new();
    let mut res = Vec::new();
    for path in paths {
        let read = || fs::read_to_string(&path).map_err(|e| e.to_string());
        let parsed = match path.extension().and_then(OsStr::to_str) {
            Some("kdl") => read().and_then(|t| kdl_config::from_kdl(&t)),
            Some("json") => read().and_then(|t| {
                let cfg: PmProcessConfig = serde_json::from_str(&t).map_err(|e| e.to_string())?;
                cfg.validate()?;
                Ok(cfg)
            }),
            Some("proc") => read().and_then(|t| parse_legacy_proc(&t)),
            _ => continue,
        };
        match parsed {
            Ok(cfg) if seen.insert(cfg.proc_name.clone()) => {
                let cfg = if rank(&path) > 0 {
                    migrate(cfg, &path, &dir)
                } else {
                    cfg
                };
                res.push(cfg);
            }
            // An older file shadowed by a KDL one: already migrated.
            Ok(_) => {}
            Err(e) => eprintln!(
                "[pm3] skipping invalid process config {}: {e}",
                path.display()
            ),
        }
    }
    Ok(res)
}

fn migrate(mut cfg: PmProcessConfig, old: &Path, dir: &Path) -> PmProcessConfig {
    let env = std::mem::take(&mut cfg.env);
    let result = env_file::prepare(&cfg.proc_name, &env)
        .and_then(|_| save_config(&cfg, dir))
        .and_then(|new| {
            fs::remove_file(old)?;
            Ok(new)
        });
    match result {
        Ok(new) => println!("[pm3] migrated {} to {}", old.display(), new.display()),
        Err(e) => eprintln!("[pm3] cannot migrate {}: {e}", old.display()),
    }
    cfg
}

pub(crate) fn save_config(config: &PmProcessConfig, dir: &Path) -> anyhow::Result<PathBuf> {
    let path = dir.join(format!("{}.kdl", config.proc_name));
    let mut file = fs::File::create(&path)?;
    file.write_all(kdl_config::to_kdl(config).as_bytes())?;
    file.sync_all()?;
    Ok(path)
}
