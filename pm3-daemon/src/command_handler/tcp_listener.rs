use crate::command_handler::commands::{CmdReply, RunnerCommand};
use crate::daemon_config::DaemonConfig;
use crate::metrics::metrics_service::MetricsService;
use pm3_common::crypto::{decrypt_wire_line, encrypt_reply_to_token};
use pm3_common::protocol::{
    Command, ErrorReport, MAX_CLOCK_SKEW_SECS, MAX_LOG_LINES, MAX_REQUEST_BYTES, OLDER_REPLY_AADS,
    OLDER_REQUEST_AADS, RequestError, decode_request, encode_reply, now_unix_secs,
};
use std::collections::HashMap;
use std::fmt::Display;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc, oneshot};

/// The `ERR` body for any error: an [`ErrorReport`] as is, or one built
/// from the error and its causes.
pub(crate) fn report_of(e: &anyhow::Error) -> ErrorReport {
    if let Some(report) = e.downcast_ref::<ErrorReport>() {
        return report.clone();
    }
    let mut report = ErrorReport::new(e.to_string());
    for cause in e.chain().skip(1) {
        report = report.detail("cause", cause);
    }
    report
}

fn err_line(report: &ErrorReport) -> String {
    format!("ERR {}", report.to_json())
}
const REPLAY_CACHE_LIMIT: usize = 10_000;
/// Connections served at once; more are closed straight away.
const MAX_CONNECTIONS: usize = 64;
/// A client must send its request this soon after connecting, or after its
/// previous reply. The CLI sends one request per connection, immediately.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// A log reader that accepts nothing for this long is disconnected.
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// Log replies queued for one reader, at most 8 KiB each.
const STREAM_QUEUE_LEN: usize = 16;
const WARN_EVERY: Duration = Duration::from_secs(60);
/// Points one `metrics` reply holds at most.
const MAX_METRIC_POINTS: u64 = 100_000;

pub(crate) struct TcpCommandHandler {
    listener: TcpListener,
    tx: mpsc::Sender<RunnerCommand>,
    key: [u8; 32],
    replay: Arc<Mutex<ReplayCache>>,
    slots: Arc<Semaphore>,
    warn: Arc<Throttle>,
}

/// Prints at most one warning a minute and counts the rest, so a client
/// hammering the port cannot flood the daemon's journal.
#[derive(Default)]
struct Throttle {
    state: Mutex<(Option<Instant>, u64)>,
}

impl Throttle {
    fn warn(&self, what: impl Display) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let now = Instant::now();
        match state.0 {
            Some(last) if now.duration_since(last) < WARN_EVERY => state.1 += 1,
            _ => {
                if state.1 > 0 {
                    eprintln!("[pm3] {what} ({} similar warnings suppressed)", state.1);
                } else {
                    eprintln!("[pm3] {what}");
                }
                *state = (Some(now), 0);
            }
        }
    }
}

enum ReadLine {
    Line,
    Eof,
    TooLong,
}

/// Reads one request line into `buf`, never buffering more than
/// `MAX_REQUEST_BYTES` (plus its newline).
async fn read_request_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
) -> std::io::Result<ReadLine> {
    buf.clear();
    let n = reader
        .take(MAX_REQUEST_BYTES as u64 + 1)
        .read_until(b'\n', buf)
        .await?;
    Ok(if n == 0 {
        ReadLine::Eof
    } else if buf.len() > MAX_REQUEST_BYTES && buf.last() != Some(&b'\n') {
        ReadLine::TooLong
    } else {
        ReadLine::Line
    })
}

/// Request ids seen within the freshness window. A captured request line
/// cannot be sent again while its timestamp is still accepted.
#[derive(Default)]
struct ReplayCache {
    seen: HashMap<String, u64>,
}

impl ReplayCache {
    /// Returns false if `id` was already used.
    fn insert(&mut self, id: &str, now: u64) -> bool {
        if self.seen.len() >= REPLAY_CACHE_LIMIT || self.seen.len().is_multiple_of(256) {
            self.seen
                .retain(|_, ts| now.saturating_sub(*ts) <= 2 * MAX_CLOCK_SKEW_SECS);
        }
        if self.seen.contains_key(id) {
            return false;
        }
        self.seen.insert(id.to_string(), now);
        true
    }
}

impl TcpCommandHandler {
    pub(crate) async fn new(
        config: &DaemonConfig,
        tx: mpsc::Sender<RunnerCommand>,
        listener: std::net::TcpListener,
    ) -> anyhow::Result<Self> {
        let listener = TcpListener::from_std(listener)?;
        println!(
            "TcpCommandHandler is listening on 127.0.0.1:{}",
            config.port
        );

        Ok(Self {
            listener,
            tx,
            key: config.key(),
            replay: Arc::new(Mutex::new(ReplayCache::default())),
            slots: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            warn: Arc::new(Throttle::default()),
        })
    }

    pub async fn run(&self) -> anyhow::Result<()> {
        loop {
            let (stream, addr) = self.listener.accept().await?;

            let Ok(permit) = Arc::clone(&self.slots).try_acquire_owned() else {
                self.warn.warn(format_args!(
                    "refused connection from {addr}: {MAX_CONNECTIONS} connections already open"
                ));
                continue;
            };
            let tx = self.tx.clone();
            let key = self.key;
            let replay = Arc::clone(&self.replay);
            let warn = Arc::clone(&self.warn);

            tokio::spawn(async move {
                let _permit = permit;
                if let Err(e) = Self::handle_client(stream, tx, key, replay, &warn).await {
                    warn.warn(format_args!("client {addr}: {e:#}"));
                }
            });
        }
    }

    async fn reply(
        write_half: &mut OwnedWriteHalf,
        key: &[u8; 32],
        body: &str,
    ) -> anyhow::Result<()> {
        tokio::time::timeout(
            WRITE_TIMEOUT,
            write_half.write_all(encode_reply(key, body).as_bytes()),
        )
        .await
        .map_err(|_| anyhow::anyhow!("client stopped reading"))??;
        Ok(())
    }

    async fn handle_client(
        stream: TcpStream,
        tx: mpsc::Sender<RunnerCommand>,
        key: [u8; 32],
        replay: Arc<Mutex<ReplayCache>>,
        warn: &Throttle,
    ) -> anyhow::Result<()> {
        let (read_half, mut write_half) = stream.into_split();
        let mut reader = BufReader::new(read_half);

        let mut buf = Vec::new();
        loop {
            let read =
                tokio::time::timeout(REQUEST_TIMEOUT, read_request_line(&mut reader, &mut buf));
            match read.await {
                Err(_) | Ok(Ok(ReadLine::Eof)) => break,
                Ok(Ok(ReadLine::TooLong)) => {
                    warn.warn(format_args!(
                        "dropped a client: request longer than {MAX_REQUEST_BYTES} bytes"
                    ));
                    break;
                }
                Ok(Ok(ReadLine::Line)) => {}
                Ok(Err(e)) => return Err(e.into()),
            }
            let Ok(line) = std::str::from_utf8(&buf) else {
                warn.warn("dropped a client: request is not text");
                break;
            };

            let now = now_unix_secs();
            let request = match decode_request(&key, line, now) {
                Ok(request) => request,
                Err(RequestError::Decrypt(_)) => {
                    // Either not ours, or an older CLI holding the right key.
                    let older = OLDER_REQUEST_AADS
                        .iter()
                        .position(|aad| decrypt_wire_line(&key, line, aad).is_ok());
                    if let Some(i) = older {
                        let msg = format!(
                            "ERR this pm3 CLI is older than the running daemon ({}); update pm3 (the installer updates both)\n",
                            env!("CARGO_PKG_VERSION")
                        );
                        let token =
                            encrypt_reply_to_token(&key, msg.as_bytes(), OLDER_REPLY_AADS[i]);
                        let _ = write_half
                            .write_all(format!("ENC {token}\n").as_bytes())
                            .await;
                    } else {
                        warn.warn(
                            "dropped a client: request does not decrypt with this daemon's key",
                        );
                    }
                    break;
                }
                Err(e) => {
                    let mut report = ErrorReport::new("request rejected").detail("cause", &e);
                    if matches!(e, RequestError::Stale) {
                        report = report.hint(
                            "the clocks of this machine moved; check the system time (timedatectl)",
                        );
                    }
                    if matches!(e, RequestError::Version(_)) {
                        report = report.hint(
                            "update pm3: the installer replaces the CLI and the daemon together",
                        );
                    }
                    Self::reply(&mut write_half, &key, &err_line(&report)).await?;
                    break;
                }
            };
            let fresh = replay
                .lock()
                .map(|mut cache| cache.insert(&request.id, now))
                .unwrap_or(false);
            if !fresh {
                let report = ErrorReport::new("replayed request rejected")
                    .detail("cause", "a request with this id was already served");
                Self::reply(&mut write_half, &key, &err_line(&report)).await?;
                break;
            }

            match Self::process_command(request.cmd, &tx).await {
                Ok(CmdReply::One(msg)) => {
                    Self::reply(&mut write_half, &key, &format!("OK {msg}")).await?;
                }

                Ok(CmdReply::Stream(mut rx)) => {
                    Self::reply(&mut write_half, &key, "OK LOGS").await?;

                    while let Some(item) = rx.recv().await {
                        let body = match item {
                            Ok(s) => format!("LOG {s}"),
                            Err(e) => err_line(&report_of(&e)),
                        };
                        if Self::reply(&mut write_half, &key, &body).await.is_err() {
                            return Ok(());
                        }
                    }

                    let _ = Self::reply(&mut write_half, &key, "OK EOF").await;
                }

                Err(e) => {
                    Self::reply(&mut write_half, &key, &err_line(&report_of(&e))).await?;
                }
            }
        }

        Ok(())
    }

    async fn ask(
        tx: &mpsc::Sender<RunnerCommand>,
        make: impl FnOnce(oneshot::Sender<anyhow::Result<String>>) -> RunnerCommand,
    ) -> anyhow::Result<CmdReply> {
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(make(reply_tx))
            .await
            .map_err(|_| anyhow::anyhow!("daemon is shutting down"))?;
        let reply = reply_rx
            .await
            .map_err(|_| anyhow::anyhow!("daemon dropped the request"))??;
        Ok(CmdReply::One(reply))
    }

    async fn process_command(
        cmd: Command,
        tx: &mpsc::Sender<RunnerCommand>,
    ) -> anyhow::Result<CmdReply> {
        match cmd {
            Command::Ping => Self::ask(tx, |reply| RunnerCommand::Ping { reply }).await,
            Command::Start { config } => {
                config.validate().map_err(|e| anyhow::anyhow!(e))?;
                Self::ask(tx, |reply| RunnerCommand::Start { config, reply }).await
            }
            Command::Stop { targets } => {
                Self::ask(tx, |reply| RunnerCommand::Stop {
                    stop_programs: targets,
                    reply,
                })
                .await
            }
            Command::Restart { targets } => {
                Self::ask(tx, |reply| RunnerCommand::Restart {
                    programs: targets,
                    reply,
                })
                .await
            }
            Command::Delete { targets } => {
                Self::ask(tx, |reply| RunnerCommand::Delete {
                    programs: targets,
                    reply,
                })
                .await
            }
            Command::Flush { targets } => {
                Self::ask(tx, |reply| RunnerCommand::Flush {
                    programs: targets,
                    reply,
                })
                .await
            }
            Command::Reset { targets } => {
                Self::ask(tx, |reply| RunnerCommand::Reset {
                    programs: targets,
                    reply,
                })
                .await
            }
            Command::List => Self::ask(tx, |reply| RunnerCommand::List { reply }).await,
            Command::ListPrograms => {
                Self::ask(tx, |reply| RunnerCommand::ListPrograms { reply }).await
            }
            Command::Describe { target } => {
                Self::ask(tx, |reply| RunnerCommand::Describe { target, reply }).await
            }
            Command::Dump => Self::ask(tx, |reply| RunnerCommand::Dump { reply }).await,
            Command::Revive => Self::ask(tx, |reply| RunnerCommand::Revive { reply }).await,
            Command::Apply(request) => {
                Self::ask(tx, |reply| RunnerCommand::Apply { request, reply }).await
            }
            Command::Down { project, delete } => {
                Self::ask(tx, |reply| RunnerCommand::Down {
                    project,
                    delete,
                    reply,
                })
                .await
            }
            Command::Scale { target, count } => {
                Self::ask(tx, |reply| RunnerCommand::Scale {
                    target,
                    count,
                    reply,
                })
                .await
            }
            Command::Reload { targets } => {
                Self::ask(tx, |reply| RunnerCommand::Reload {
                    programs: targets,
                    reply,
                })
                .await
            }
            Command::Job { action, target } => {
                Self::ask(tx, |reply| RunnerCommand::Job {
                    action,
                    target,
                    reply,
                })
                .await
            }
            Command::NotifyTest => {
                let results = crate::alerts::test().await;
                let channels: Vec<_> = results
                    .into_iter()
                    .map(|(label, r)| {
                        serde_json::json!({
                            "channel": label,
                            "ok": r.is_ok(),
                            "error": r.err(),
                        })
                    })
                    .collect();
                Ok(CmdReply::One(
                    serde_json::json!({ "channels": channels }).to_string(),
                ))
            }
            Command::Engines { action, target } => Ok(CmdReply::One(
                crate::engines::commands::run(action, target).await?,
            )),
            Command::Db {
                action,
                target,
                reveal,
                arg,
                from,
            } => {
                Self::ask(tx, |reply| RunnerCommand::Db {
                    action,
                    target,
                    reveal,
                    arg,
                    from,
                    reply,
                })
                .await
            }
            Command::Logs {
                targets,
                lines,
                follow,
            } => {
                let (reply_tx, reply_rx) = mpsc::channel(STREAM_QUEUE_LEN);
                tx.send(RunnerCommand::Logs {
                    stream: reply_tx,
                    lines: lines.min(MAX_LOG_LINES),
                    programs: targets,
                    follow,
                })
                .await
                .map_err(|_| anyhow::anyhow!("daemon is shutting down"))?;
                Ok(CmdReply::Stream(reply_rx))
            }
            Command::Metrics {
                id,
                since,
                until,
                step,
            } => {
                let now = pm3_common::protocol::now_unix_secs() as i64;
                let until = until.unwrap_or(now).min(now);
                // At most MAX_METRIC_POINTS points: a longer range gets a longer step.
                let span = (until - since).max(0) as u64;
                let step = (step.max(1) as u64)
                    .max(span.div_ceil(MAX_METRIC_POINTS))
                    .min(u32::MAX as u64) as u32;
                let id = id.unwrap_or(crate::metrics::metrics_service::SERVER_ID);
                let (step, points) = MetricsService::query(id, since, until, step).await?;
                Ok(CmdReply::One(pm3_common::protocol::render_metrics(
                    step,
                    points.into_iter().map(|b| {
                        [
                            b.ts,
                            b.cpu_avg as i64,
                            b.mem_avg as i64,
                            b.cpu_max as i64,
                            b.mem_max as i64,
                            b.n as i64,
                        ]
                    }),
                )))
            }
            Command::Server => match crate::metrics::server::snapshot() {
                Some(snap) => Ok(CmdReply::One(serde_json::to_string(&snap)?)),
                None => anyhow::bail!("the server has not been sampled yet; try again in a second"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_REQUEST_BYTES, ReadLine, ReplayCache, read_request_line};

    #[tokio::test]
    async fn request_lines_are_capped() {
        let mut buf = Vec::new();
        let ok = format!("{}\n", "a".repeat(MAX_REQUEST_BYTES));
        let mut r = ok.as_bytes();
        assert!(matches!(
            read_request_line(&mut r, &mut buf).await.unwrap(),
            ReadLine::Line
        ));
        assert!(matches!(
            read_request_line(&mut r, &mut buf).await.unwrap(),
            ReadLine::Eof
        ));

        let long = "a".repeat(MAX_REQUEST_BYTES + 10);
        let mut r = long.as_bytes();
        assert!(matches!(
            read_request_line(&mut r, &mut buf).await.unwrap(),
            ReadLine::TooLong
        ));
        assert_eq!(buf.len(), MAX_REQUEST_BYTES + 1);
    }

    #[test]
    fn replayed_ids_are_rejected_and_old_ones_expire() {
        let mut cache = ReplayCache::default();
        assert!(cache.insert("a", 100));
        assert!(!cache.insert("a", 101));
        assert!(cache.insert("b", 101));
        // Entries older than the window are purged on a later insert.
        for i in 0..300 {
            cache.insert(&format!("x{i}"), 1_000);
        }
        assert!(!cache.seen.contains_key("a"));
    }
}
