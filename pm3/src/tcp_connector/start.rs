use crate::utils::start_helpers;
use pm3_common::config::{ProcessConfig, validate_proc_name};
use pm3_common::protocol::Command;
use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};

/// Turns a file stem into a valid process name: characters outside
/// `[A-Za-z0-9._-]` become `-`.
fn default_proc_name(stem: &str) -> String {
    let name: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    match name.trim_matches('-') {
        "" | "." | ".." => "app".to_string(),
        n => n.to_string(),
    }
}

pub struct StartOptions {
    pub program: String,
    pub args: Vec<String>,
    pub interpreter: Option<String>,
    pub name: Option<String>,
    pub max_size: Option<u16>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<PathBuf>,
}

pub fn start_program(opts: StartOptions) -> Result<String> {
    let StartOptions {
        program,
        args,
        interpreter,
        name,
        max_size,
        env,
        cwd,
    } = opts;
    let path = Path::new(&program);

    let (exec_name, exec_args) = start_helpers::process_inputs(&interpreter, path, args, &program);

    let proc_name = match name {
        Some(name) => name,
        None => default_proc_name(
            &path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| program.clone()),
        ),
    };
    validate_proc_name(&proc_name).map_err(|e| Error::new(ErrorKind::InvalidInput, e))?;

    let current = std::env::current_dir()
        .map_err(|e| Error::new(e.kind(), format!("failed to get current directory: {e}")))?;
    let exec_dir = match cwd {
        Some(dir) => {
            let dir = start_helpers::normalize_path(&current.join(dir));
            if !dir.is_dir() {
                return Err(Error::new(
                    ErrorKind::NotFound,
                    format!("working directory '{}' does not exist", dir.display()),
                ));
            }
            dir
        }
        None => current,
    };

    let mut config = ProcessConfig::new(proc_name, exec_dir, PathBuf::from(exec_name), exec_args);
    config.max_log_size = max_size.map(u64::from);
    config.env = env.into_iter().collect();
    config
        .validate()
        .map_err(|e| Error::new(ErrorKind::InvalidInput, e))?;

    crate::tcp_connector::send_command(Command::Start { config })
}

#[cfg(test)]
mod tests {
    use super::default_proc_name;

    #[test]
    fn default_names_are_sanitized() {
        assert_eq!(default_proc_name("server"), "server");
        assert_eq!(default_proc_name("my app v2"), "my-app-v2");
        assert_eq!(default_proc_name("..."), "...");
        assert_eq!(default_proc_name("привет"), "app");
    }
}
