use crate::command_handler::commands::{CmdReply, RunnerCommand};
use crate::daemon_config::DaemonConfig;
use crate::metrics::metrics_service::MetricsService;
use pm3_common::crypto::{decrypt_wire_line, encrypt_reply_to_token};
use pm3_common::protocol::{
    Command, MAX_CLOCK_SKEW_SECS, RequestError, decode_request, encode_reply, now_unix_secs,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};

/// AAD of the pre-v2 protocol; only used to tell old CLIs to upgrade.
const LEGACY_AAD: &[u8] = b"pm3:tcp:v1";
const REPLAY_CACHE_LIMIT: usize = 10_000;

pub(crate) struct TcpCommandHandler {
    listener: TcpListener,
    tx: mpsc::Sender<RunnerCommand>,
    key: [u8; 32],
    replay: Arc<Mutex<ReplayCache>>,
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
        println!("TcpCommandHandler is listening on 127.0.0.1:{}", config.port);

        Ok(Self {
            listener,
            tx,
            key: config.key(),
            replay: Arc::new(Mutex::new(ReplayCache::default())),
        })
    }

    pub async fn run(&self) -> anyhow::Result<()> {
        loop {
            let (stream, addr) = self.listener.accept().await?;

            let tx = self.tx.clone();
            let key = self.key;
            let replay = Arc::clone(&self.replay);

            tokio::spawn(async move {
                if let Err(e) = Self::handle_client(stream, tx, key, replay).await {
                    eprintln!("Client {addr} error: {e:?}");
                }
            });
        }
    }

    async fn handle_client(
        stream: TcpStream,
        tx: mpsc::Sender<RunnerCommand>,
        key: [u8; 32],
        replay: Arc<Mutex<ReplayCache>>,
    ) -> anyhow::Result<()> {
        let (read_half, mut write_half) = stream.into_split();
        let mut reader = BufReader::new(read_half);

        let mut line = String::new();
        loop {
            line.clear();
            let n = reader.read_line(&mut line).await?;
            if n == 0 {
                break;
            }

            let now = now_unix_secs();
            let request = match decode_request(&key, &line, now) {
                Ok(request) => request,
                Err(RequestError::Decrypt(_)) => {
                    // Either not ours, or a pre-v2 CLI holding the right key.
                    if decrypt_wire_line(&key, &line, LEGACY_AAD).is_ok() {
                        let msg = "ERR this pm3 CLI is older than the running daemon; update pm3 (the installer updates both)\n";
                        let token = encrypt_reply_to_token(&key, msg.as_bytes(), LEGACY_AAD);
                        let _ = write_half.write_all(format!("ENC {token}\n").as_bytes()).await;
                    }
                    break;
                }
                Err(e) => {
                    write_half
                        .write_all(encode_reply(&key, &format!("ERR {e}")).as_bytes())
                        .await?;
                    break;
                }
            };
            let fresh = replay
                .lock()
                .map(|mut cache| cache.insert(&request.id, now))
                .unwrap_or(false);
            if !fresh {
                write_half
                    .write_all(encode_reply(&key, "ERR replayed request rejected").as_bytes())
                    .await?;
                break;
            }

            match Self::process_command(request.cmd, &tx).await {
                Ok(CmdReply::One(msg)) => {
                    write_half
                        .write_all(encode_reply(&key, &format!("OK {msg}")).as_bytes())
                        .await?;
                }

                Ok(CmdReply::Stream(mut rx)) => {
                    write_half
                        .write_all(encode_reply(&key, "OK LOGS").as_bytes())
                        .await?;

                    while let Some(item) = rx.recv().await {
                        let body = match item {
                            Ok(s) => format!("LOG {s}"),
                            Err(e) => format!("ERR {e}"),
                        };
                        if write_half
                            .write_all(encode_reply(&key, &body).as_bytes())
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }

                    let _ = write_half
                        .write_all(encode_reply(&key, "OK EOF").as_bytes())
                        .await;
                }

                Err(e) => {
                    write_half
                        .write_all(encode_reply(&key, &format!("ERR {e:#}")).as_bytes())
                        .await?;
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
            Command::List => Self::ask(tx, |reply| RunnerCommand::List { reply }).await,
            Command::ListPrograms => {
                Self::ask(tx, |reply| RunnerCommand::ListPrograms { reply }).await
            }
            Command::Dump => Self::ask(tx, |reply| RunnerCommand::Dump { reply }).await,
            Command::Revive => Self::ask(tx, |reply| RunnerCommand::Revive { reply }).await,
            Command::Logs { targets, lines } => {
                let (reply_tx, reply_rx) = mpsc::unbounded_channel();
                tx.send(RunnerCommand::Logs {
                    stream: reply_tx,
                    lines,
                    programs: targets,
                })
                .await
                .map_err(|_| anyhow::anyhow!("daemon is shutting down"))?;
                Ok(CmdReply::Stream(reply_rx))
            }
            // "<n>\n<ts> <cpu_x10> <mem_kib>\n..."
            Command::Metrics { id, since } => {
                let points = MetricsService::history(id, since).await?;
                let mut out = String::with_capacity(16 + points.len() * 24);
                out.push_str(&points.len().to_string());
                for p in points {
                    out.push_str(&format!("\n{} {} {}", p.ts, p.cpu_x10, p.mem_kib));
                }
                Ok(CmdReply::One(out))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ReplayCache;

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
