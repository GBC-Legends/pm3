use crate::models::pm3_config::{PmProcessConfig, parse_legacy_proc};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub(crate) fn configs_dir() -> PathBuf {
    crate::utils::pm3_safe_dir::pm3_home_dir_safe().join("configs")
}

/// Loads saved process definitions: `<name>.json`, plus legacy `<name>.proc`
/// files that have no JSON counterpart. Invalid files are reported and skipped
/// so one bad definition cannot prevent the others from being restored.
pub(crate) fn parse_configs() -> io::Result<Vec<PmProcessConfig>> {
    let dir = configs_dir();
    fs::create_dir_all(&dir)?;
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    // JSON first, so it wins over a legacy file for the same name.
    paths.sort_by_key(|p| (p.extension() != Some(OsStr::new("json")), p.clone()));

    let mut seen = HashSet::new();
    let mut res = Vec::new();
    for path in paths {
        let parsed = match path.extension().and_then(OsStr::to_str) {
            Some("json") => fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| {
                let cfg: PmProcessConfig = serde_json::from_str(&t).map_err(|e| e.to_string())?;
                cfg.validate()?;
                Ok(cfg)
            }),
            Some("proc") => fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|t| parse_legacy_proc(&t)),
            _ => continue,
        };
        match parsed {
            Ok(cfg) if seen.insert(cfg.proc_name.clone()) => res.push(cfg),
            Ok(_) => {}
            Err(e) => eprintln!("[pm3] skipping invalid process config {}: {e}", path.display()),
        }
    }
    Ok(res)
}

pub(crate) fn save_config(config: &PmProcessConfig, dir: &Path) -> anyhow::Result<PathBuf> {
    let path = dir.join(format!("{}.json", config.proc_name));
    let mut file = fs::File::create(&path)?;
    file.write_all(serde_json::to_string_pretty(config)?.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(path)
}
