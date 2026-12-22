use std::fs;
use std::path::PathBuf;

pub(crate) fn pm3_home_dir_safe() -> PathBuf {
    let dir = pm3_common::paths::pm3_home_dir();
    fs::create_dir_all(&dir).expect("PM3-daemon couldn't create its .pm3 directory");
    dir
}

pub(crate) fn current_dir_safe() -> PathBuf {
    std::env::current_dir().expect("cannot determine any usable directory")
}
