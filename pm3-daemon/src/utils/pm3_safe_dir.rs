use std::fs;
use std::path::PathBuf;

/// The daemon's home directory, created if missing. A failure to create it is
/// reported here and surfaces as an I/O error wherever the path is used, rather
/// than aborting the daemon.
pub(crate) fn pm3_home_dir_safe() -> PathBuf {
    let dir = pm3_common::paths::pm3_home_dir();
    if let Err(e) = fs::create_dir_all(&dir) {
        eprintln!("[pm3] cannot create {}: {e}", dir.display());
    }
    dir
}
