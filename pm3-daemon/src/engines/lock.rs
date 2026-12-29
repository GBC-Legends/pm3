//! The local check that a build was not changed: a BLAKE3 hash of every
//! file, kept by each daemon in its own `engines.lock.kdl` (0600), and
//! compared before each start of a database.

use anyhow::{Context, bail};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One file of a build: `hash size mode path` (links: `->target`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSum {
    pub path: String,
    pub size: u64,
    pub mode: u32,
    pub hash: String,
}

/// Hashes every file and link below `dir`, sorted by path.
pub fn scan(dir: &Path) -> anyhow::Result<Vec<FileSum>> {
    let mut out = Vec::new();
    walk(dir, dir, &mut out)?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<FileSum>) -> anyhow::Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| dir.display().to_string())? {
        let entry = entry?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)?;
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if rel == "build.json" {
            continue;
        }
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode() & 0o7777
        };
        #[cfg(not(unix))]
        let mode = 0o644;
        if meta.file_type().is_symlink() {
            let target = std::fs::read_link(&path)?;
            out.push(FileSum {
                path: rel,
                size: 0,
                mode: 0,
                hash: format!("->{}", target.to_string_lossy()),
            });
        } else if meta.is_dir() {
            walk(root, &path, out)?;
        } else {
            let mut hasher = blake3::Hasher::new();
            let mut f = std::fs::File::open(&path)?;
            std::io::copy(&mut f, &mut hasher)?;
            out.push(FileSum {
                path: rel,
                size: meta.len(),
                mode,
                hash: hasher.finalize().to_hex().to_string(),
            });
        }
    }
    Ok(())
}

/// One hash for the whole list.
pub fn tree_hash(files: &[FileSum]) -> String {
    let mut h = blake3::Hasher::new();
    for f in files {
        h.update(format!("{} {} {:o} {}\n", f.hash, f.size, f.mode, f.path).as_bytes());
    }
    h.finalize().to_hex().to_string()
}

/// `~/.pm3/engines.lock.kdl`: build → tree hash, and per build the list of
/// files in `~/.pm3/engines.lock.d/`.
pub struct Lock {
    file: PathBuf,
    dir: PathBuf,
}

impl Lock {
    pub fn new(home: &Path) -> Self {
        Lock {
            file: home.join("engines.lock.kdl"),
            dir: home.join("engines.lock.d"),
        }
    }

    fn read(&self) -> BTreeMap<String, String> {
        let text = std::fs::read_to_string(&self.file).unwrap_or_default();
        let mut out = BTreeMap::new();
        for line in text.lines() {
            // build "postgres/18.7-debian13-amd64" tree="..."
            let Some(rest) = line.trim().strip_prefix("build \"") else {
                continue;
            };
            let Some((name, rest)) = rest.split_once('"') else {
                continue;
            };
            if let Some(tree) = rest
                .split_once("tree=\"")
                .and_then(|(_, t)| t.split_once('"'))
                .map(|(t, _)| t)
            {
                out.insert(name.to_string(), tree.to_string());
            }
        }
        out
    }

    fn write(&self, all: &BTreeMap<String, String>) -> anyhow::Result<()> {
        let mut text = String::from(
            "// Hashes of the engine builds this daemon runs (BLAKE3). Written by pm3.\n",
        );
        for (name, tree) in all {
            text.push_str(&format!("build \"{name}\" tree=\"{tree}\"\n"));
        }
        write_private(&self.file, text.as_bytes())
    }

    fn list_file(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{}.list", name.replace('/', "_")))
    }

    /// Records a build as it is now (at install, or on first use of a
    /// build another daemon installed).
    pub fn record(&self, name: &str, files: &[FileSum]) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let mut list = String::new();
        for f in files {
            list.push_str(&format!("{} {} {:o} {}\n", f.hash, f.size, f.mode, f.path));
        }
        write_private(&self.list_file(name), list.as_bytes())?;
        let mut all = self.read();
        all.insert(name.to_string(), tree_hash(files));
        self.write(&all)
    }

    pub fn forget(&self, name: &str) -> anyhow::Result<()> {
        let mut all = self.read();
        if all.remove(name).is_some() {
            self.write(&all)?;
        }
        let _ = std::fs::remove_file(self.list_file(name));
        Ok(())
    }

    /// The builds it holds.
    pub fn names(&self) -> Vec<String> {
        self.read().into_keys().collect()
    }

    pub fn knows(&self, name: &str) -> bool {
        self.read().contains_key(name)
    }

    /// Compares the build in `dir` with the lock. Returns the changed files.
    pub fn check(&self, name: &str, dir: &Path) -> anyhow::Result<Vec<String>> {
        let Some(want) = self.read().get(name).cloned() else {
            bail!("{name} is not in {}", self.file.display());
        };
        let now = scan(dir)?;
        if tree_hash(&now) == want {
            return Ok(Vec::new());
        }
        let text = std::fs::read_to_string(self.list_file(name)).unwrap_or_default();
        let before: BTreeMap<&str, &str> = text
            .lines()
            .filter_map(|l| {
                let mut p = l.splitn(4, ' ');
                let hash = p.next()?;
                let _ = (p.next(), p.next());
                Some((p.next()?, hash))
            })
            .collect();
        let mut changed: Vec<String> = Vec::new();
        for f in &now {
            if before.get(f.path.as_str()) != Some(&f.hash.as_str()) {
                changed.push(f.path.clone());
            }
        }
        for path in before.keys() {
            if !now.iter().any(|f| f.path == *path) {
                changed.push(format!("{path} (removed)"));
            }
        }
        if changed.is_empty() {
            // Only modes or sizes moved.
            changed.push("file modes".into());
        }
        Ok(changed)
    }
}

/// Writes a file only its owner reads, atomically.
pub fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let tmp = path.with_extension("tmp");
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).truncate(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        std::io::Write::write_all(&mut f, bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_found() {
        let base = std::env::temp_dir().join(format!("pm3-lock-{}", std::process::id()));
        let build = base.join("b");
        std::fs::create_dir_all(build.join("bin")).unwrap();
        std::fs::write(build.join("bin/postgres"), b"one").unwrap();
        let lock = Lock::new(&base);
        lock.record("postgres/18", &scan(&build).unwrap()).unwrap();
        assert!(lock.check("postgres/18", &build).unwrap().is_empty());
        std::fs::write(build.join("bin/postgres"), b"two").unwrap();
        assert_eq!(lock.check("postgres/18", &build).unwrap(), ["bin/postgres"]);
        lock.forget("postgres/18").unwrap();
        assert!(!lock.knows("postgres/18"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
