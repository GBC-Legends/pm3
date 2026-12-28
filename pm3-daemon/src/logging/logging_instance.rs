use std::io::Read;

use crate::logging::StreamKind;

use os_pipe::{PipeReader, PipeWriter, pipe};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

#[derive(Debug)]
pub struct LogMsg {
    pub idx: u64,
    pub stream: StreamKind,
    pub bytes: Vec<u8>,
    /// A line from pm3 itself (`[pm3] restarted: ...`): starts a line of its own.
    pub note: bool,
}

pub struct LoggingInstance {
    writer: Option<PipeWriter>,
}

impl LoggingInstance {
    pub fn new(
        idx: u64,
        stream: StreamKind,
        tx: mpsc::Sender<LogMsg>,
        readers: &mut JoinSet<std::io::Result<()>>,
    ) -> std::io::Result<Self> {
        // Fails e.g. when the daemon runs out of file descriptors; that must be
        // an error for this one start, not a panic that aborts the daemon.
        let (reader, writer) = pipe()?;
        Self::spawn_reader(reader, idx, stream, tx, readers);

        Ok(Self {
            writer: Some(writer),
        })
    }

    fn spawn_reader(
        reader: PipeReader,
        idx: u64,
        stream: StreamKind,
        tx: mpsc::Sender<LogMsg>,
        readers: &mut JoinSet<std::io::Result<()>>,
    ) {
        readers.spawn_blocking(move || {
            let mut reader = reader;
            let mut buf = [0u8; 8192];

            loop {
                match reader.read(&mut buf) {
                    Ok(0) => return Ok(()),
                    Ok(n) => {
                        // Waits while the queue is full: the pipe then fills and
                        // the application blocks on write instead of the daemon
                        // buffering without limit.
                        if tx
                            .blocking_send(LogMsg {
                                idx,
                                stream,
                                bytes: buf[..n].to_vec(),
                                note: false,
                            })
                            .is_err()
                        {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::BrokenPipe,
                                "log receiver closed before pipe was drained",
                            ));
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            }
        });
    }
}

impl LoggingInstance {
    pub fn into_stdio(mut self) -> std::io::Result<std::process::Stdio> {
        self.writer
            .take()
            .map(std::process::Stdio::from)
            .ok_or_else(|| std::io::Error::other("log pipe already handed out"))
    }
}
