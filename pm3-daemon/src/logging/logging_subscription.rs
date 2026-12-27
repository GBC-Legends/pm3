use tokio::sync::mpsc;
use tokio::sync::oneshot;

use crate::logging::LogChunk;
use std::collections::HashSet;

/// Chunks (at most 8 KiB each) queued for one `pm3 logs` reader.
pub const SUB_QUEUE_LEN: usize = 64;

pub struct LoggingSubscription {
    pub id: String,
    pub tx: mpsc::Sender<LogChunk>,
    pub programs: HashSet<u64>,
    /// Chunks this reader missed since its last successful delivery.
    pub dropped: u64,
}

impl LoggingSubscription {
    /// Never waits: a reader that falls behind loses chunks instead of growing
    /// the daemon's memory, and is told how many it lost once it catches up.
    pub fn offer(&mut self, idx: u64, line: &str) {
        if self.dropped > 0 {
            let notice = format!(
                "{idx} stderr [pm3] {} log chunks dropped: reader too slow\n",
                self.dropped
            );
            if self.tx.try_send(LogChunk::Line(notice)).is_err() {
                self.dropped += 1;
                return;
            }
            self.dropped = 0;
        }
        if self.tx.try_send(LogChunk::Line(line.to_owned())).is_err() {
            self.dropped += 1;
        }
    }
}

pub enum LoggingSubscriptionAction {
    Subscribe {
        id: String,
        tx: mpsc::Sender<LogChunk>,
        programs: HashSet<u64>,
    },
    Unsubscribe {
        id: String,
    },
    Truncate {
        id: String,
        programs: Vec<String>,
        oneshot_tx: oneshot::Sender<anyhow::Result<String>>,
    },
    /// The process was deleted: write out its buffered output, then drop its
    /// bookkeeping. Readers following only this process get EOF.
    /// Writes the output buffered for `programs` to their files now.
    FlushNow {
        programs: Vec<u64>,
        done: oneshot::Sender<()>,
    },
    Forget {
        idx: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_reader_loses_chunks_and_is_told() {
        let (tx, mut rx) = mpsc::channel(2);
        let mut sub = LoggingSubscription {
            id: "s".into(),
            tx,
            programs: HashSet::new(),
            dropped: 0,
        };
        for i in 0..5 {
            sub.offer(1, &format!("1 stdout {i}\n"));
        }
        assert_eq!(sub.dropped, 3);
        assert!(matches!(rx.try_recv(), Ok(LogChunk::Line(l)) if l == "1 stdout 0\n"));
        assert!(matches!(rx.try_recv(), Ok(LogChunk::Line(l)) if l == "1 stdout 1\n"));
        sub.offer(1, "1 stdout 5\n");
        assert_eq!(sub.dropped, 0);
        assert!(
            matches!(rx.try_recv(), Ok(LogChunk::Line(l)) if l.contains("3 log chunks dropped"))
        );
        assert!(matches!(rx.try_recv(), Ok(LogChunk::Line(l)) if l == "1 stdout 5\n"));
    }
}
