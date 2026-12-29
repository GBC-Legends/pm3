//! Unpacking downloaded archives without installing anything: release
//! bundles of pm3, and later engine builds and distribution packages.
//! Every entry stays inside the target directory (no absolute paths, no
//! `..`, no links that point out).

use std::io::Read;
use std::path::{Component, Path};

/// Whether a path inside an archive stays inside the directory it is
/// unpacked into.
pub fn safe_entry(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// Unpacks a tar stream into `dest` (which must exist).
pub fn unpack_tar(reader: impl Read, dest: &Path) -> std::io::Result<()> {
    let mut archive = tar::Archive::new(reader);
    archive.set_preserve_permissions(true);
    archive.set_overwrite(true);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        if !safe_entry(&path) {
            if path.components().all(|c| matches!(c, Component::CurDir)) {
                continue;
            }
            return Err(std::io::Error::other(format!(
                "the archive has an entry outside its directory: {}",
                path.display()
            )));
        }
        let kind = entry.header().entry_type();
        if (kind.is_symlink() || kind.is_hard_link())
            && let Some(target) = entry.link_name()?
        {
            let base = path.parent().unwrap_or(Path::new(""));
            if target.is_absolute() || !stays_inside(&base.join(&target)) {
                return Err(std::io::Error::other(format!(
                    "the archive links {} outside its directory",
                    path.display()
                )));
            }
        }
        // `unpack_in` refuses what would land outside `dest` once more.
        entry.unpack_in(dest)?;
    }
    Ok(())
}

/// Whether a relative path with `..` in it still stays inside.
fn stays_inside(path: &Path) -> bool {
    let mut depth: i64 = 0;
    for c in path.components() {
        match c {
            Component::Normal(_) => depth += 1,
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            Component::CurDir => {}
            _ => return false,
        }
    }
    true
}

/// Unpacks a `.tar.gz` file into `dest`.
pub fn unpack_tar_gz(file: &Path, dest: &Path) -> std::io::Result<()> {
    let f = std::fs::File::open(file)?;
    unpack_tar(
        flate2::read::GzDecoder::new(std::io::BufReader::new(f)),
        dest,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tar_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        for (name, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            h.set_entry_type(tar::EntryType::Regular);
            // set_path refuses `..`; write the raw name like a hostile archive.
            let raw = &mut h.as_old_mut().name;
            raw[..name.len()].copy_from_slice(name.as_bytes());
            h.set_cksum();
            b.append(&h, *data).unwrap();
        }
        b.into_inner().unwrap()
    }

    #[test]
    fn unpacks_and_refuses_escapes() {
        let dir = std::env::temp_dir().join(format!("pm3-archive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        unpack_tar(&tar_with(&[("./pm3", b"bin"), ("sub/x", b"y")])[..], &dir).unwrap();
        assert_eq!(std::fs::read(dir.join("pm3")).unwrap(), b"bin");
        assert_eq!(std::fs::read(dir.join("sub/x")).unwrap(), b"y");
        assert!(unpack_tar(&tar_with(&[("../evil", b"x")])[..], &dir).is_err());
        assert!(!dir.parent().unwrap().join("evil").exists());
        assert!(safe_entry(Path::new("a/b")) && !safe_entry(Path::new("/etc/passwd")));
        assert!(stays_inside(Path::new("a/../b")) && !stays_inside(Path::new("a/../../b")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
