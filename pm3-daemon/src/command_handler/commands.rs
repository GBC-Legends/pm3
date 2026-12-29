use pm3_common::protocol::{ApplyRequest, JobAction};
use tokio::sync::mpsc;
use tokio::sync::oneshot;

use crate::logging::LogChunk;
use crate::models::pm3_config::PmProcessConfig;

pub enum CmdReply {
    One(String),
    Stream(mpsc::Receiver<anyhow::Result<LogChunk>>),
}

// Commands are sent one at a time; the biggest variant costs nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum RunnerCommand {
    Ping {
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Start {
        config: PmProcessConfig,
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Stop {
        stop_programs: Vec<String>,
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    List {
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    ListPrograms {
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Logs {
        lines: u64,
        programs: Vec<String>,
        /// Keep sending live output after the past lines.
        follow: bool,
        stream: mpsc::Sender<anyhow::Result<LogChunk>>,
    },
    Restart {
        programs: Vec<String>,
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Delete {
        programs: Vec<String>,
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Flush {
        programs: Vec<String>,
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Reset {
        programs: Vec<String>,
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Describe {
        target: String,
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Dump {
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Revive {
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Apply {
        request: ApplyRequest,
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Down {
        project: String,
        delete: bool,
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Scale {
        target: String,
        count: String,
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Reload {
        programs: Vec<String>,
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Job {
        action: JobAction,
        target: String,
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
    Db {
        action: pm3_common::protocol::DbAction,
        target: String,
        reveal: bool,
        arg: Option<String>,
        from: Option<String>,
        reply: oneshot::Sender<anyhow::Result<String>>,
    },
}
