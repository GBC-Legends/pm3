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
/// process's `.env`, the old file removed. Invalid files are returned as
/// problems (path, message with line number) next to the valid definitions.
pub(crate) type Problems = Vec<(PathBuf, String)>;

pub(crate) fn parse_configs() -> io::Result<(Vec<PmProcessConfig>, Problems)> {
    let dir = configs_dir();
    recover_interrupted_save(&dir)?;
    fs::create_dir_all(&dir)?;
    let mut paths: Vec<PathBuf> = fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    // KDL first, so it wins over an older file for the same name.
    paths.sort_by_key(|p| (rank(p), p.clone()));

    let mut seen = HashSet::new();
    let mut res = Vec::new();
    let mut problems = Vec::new();
    for path in paths {
        let read = || fs::read_to_string(&path).map_err(|e| e.to_string());
        let parsed = match path.extension().and_then(OsStr::to_str) {
            Some("kdl") => read().and_then(|t| {
                let stem = path.file_stem().and_then(OsStr::to_str).unwrap_or_default();
                let (cfg, legacy) = kdl_config::read_file(&t, stem)?;
                if legacy {
                    // A 0.3 file: write the defaults it left out.
                    match save_config(&cfg, &dir) {
                        Ok(p) => println!(
                            "[pm3] rewrote {} in format {}",
                            p.display(),
                            kdl_config::FORMAT
                        ),
                        Err(e) => eprintln!("[pm3] cannot rewrite {}: {e}", path.display()),
                    }
                }
                Ok(cfg)
            }),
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
            Err(e) => {
                eprintln!(
                    "[pm3] skipping invalid process config {}: {e}",
                    path.display()
                );
                problems.push((path, e));
            }
        }
    }
    Ok((res, problems))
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

/// `pm3 save` swaps `configs.new` in with two renames. A crash between them
/// leaves no `configs`: the complete new set is then in `configs.new`.
pub(crate) fn recover_interrupted_save(dir: &Path) -> io::Result<()> {
    let new = dir.with_file_name("configs.new");
    if !dir.exists() && new.join(".complete").exists() {
        fs::rename(&new, dir)?;
        sync_dir(dir.parent().unwrap_or(dir));
        println!(
            "[pm3] finished an interrupted pm3 save ({} -> {})",
            new.display(),
            dir.display()
        );
    }
    Ok(())
}

/// Makes renames and new files in `dir` durable (no-op where unsupported).
pub(crate) fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// A file written and synced under a temporary name, to be renamed into
/// place. Dropped without [`commit`](Self::commit), it leaves nothing.
pub(crate) struct Staged {
    tmp: PathBuf,
    path: PathBuf,
}

impl Staged {
    /// `private`: readable by the owner only.
    pub(crate) fn write(
        path: PathBuf,
        tmp: PathBuf,
        text: &str,
        private: bool,
    ) -> io::Result<Self> {
        // Never reuse a leftover file: its permissions may be wider.
        if let Err(e) = fs::remove_file(&tmp)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(e);
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        let staged = Self { tmp, path };
        let mut file = options.open(&staged.tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Ok(staged)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn commit(self) -> io::Result<()> {
        fs::rename(&self.tmp, &self.path)?;
        if let Some(dir) = self.path.parent() {
            sync_dir(dir);
        }
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        // Gone already after a commit.
        let _ = fs::remove_file(&self.tmp);
    }
}

fn stage_text(config: &PmProcessConfig, dir: &Path, text: &str) -> io::Result<Staged> {
    Staged::write(
        dir.join(format!("{}.kdl", config.proc_name)),
        dir.join(format!(".{}.kdl.tmp", config.proc_name)),
        text,
        false,
    )
}

/// Prepares `dir/NAME.kdl`, unless it already says exactly this.
pub(crate) fn stage_config(config: &PmProcessConfig, dir: &Path) -> io::Result<Option<Staged>> {
    let text = kdl_config::to_kdl(config);
    let path = dir.join(format!("{}.kdl", config.proc_name));
    if fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(None);
    }
    stage_text(config, dir, &text).map(Some)
}

/// Removes the saved definition of a deleted process, older formats included.
pub(crate) fn remove_config(proc_name: &str, dir: &Path) {
    for ext in ["kdl", "json", "proc"] {
        let path = dir.join(format!("{proc_name}.{ext}"));
        if let Err(e) = fs::remove_file(&path)
            && e.kind() != io::ErrorKind::NotFound
        {
            eprintln!("[pm3] cannot remove {}: {e}", path.display());
        }
    }
}

/// Writes `dir/NAME.kdl` atomically: a temporary file, fsync, rename, fsync
/// of the directory. A crash leaves the old file or the new one, never half.
pub(crate) fn save_config(config: &PmProcessConfig, dir: &Path) -> anyhow::Result<PathBuf> {
    let staged = stage_text(config, dir, &kdl_config::to_kdl(config))?;
    let path = staged.path().to_path_buf();
    staged.commit()?;
    Ok(path)
}
