pub mod logging_instance;
mod logging_rotator;
pub mod logging_service;
pub mod logging_subscription;

use std::fmt::Display;
use std::path::PathBuf;

#[allow(unused)]
pub struct ProcLogMeta {
    pub proc_name: String,
    pub stdout_path: PathBuf,
    pub stderr_path: PathBuf,
    pub max_log_size: Option<u64>,
    /// Start each line in the files with the local time.
    pub timestamps: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StreamKind {
    Stdout,
    Stderr,
}

impl StreamKind {
    pub fn name(self) -> &'static str {
        match self {
            StreamKind::Stdout => "stdout",
            StreamKind::Stderr => "stderr",
        }
    }
}

#[derive(Debug, Clone)]
pub enum LogChunk {
    Line(String),
    Eof,
    Ping,
}

impl Display for LogChunk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LogChunk::Line(s) => write!(f, "{s}"),
            LogChunk::Eof => write!(f, "EOF"),
            LogChunk::Ping => write!(f, "PING"),
        }
    }
}
