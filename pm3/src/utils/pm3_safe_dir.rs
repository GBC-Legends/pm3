use std::path::PathBuf;

pub(crate) fn pm3_home_dir_safe() -> PathBuf {
    pm3_common::paths::pm3_home_dir()
}
