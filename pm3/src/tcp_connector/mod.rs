pub mod apply;
pub mod batch;
pub mod check;
pub mod db;
pub mod describe;
pub mod engines;
pub mod export;
pub mod import;
pub mod init;
#[cfg(unix)]
pub mod install;
pub mod jobs;
pub mod logs;
pub mod metrics;
pub mod monitor;
pub mod notify;
pub mod project;
pub mod schema;
pub mod start;
pub mod status;
pub mod update;

use crate::ui;
use crate::utils::config::Config;
use pm3_common::crypto::DecryptError;
use pm3_common::protocol::{Command, ErrorReport, MAX_REQUEST_BYTES, Request, decode_reply};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

pub type Result<T> = std::result::Result<T, ErrorReport>;

/// This account's name, for service names in hints.
pub fn user_name() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "USER".into())
}

fn service_hints(report: ErrorReport) -> ErrorReport {
    let user = user_name();
    if cfg!(windows) {
        return report.hint("start the daemon: pm3-daemon (in another terminal)");
    }
    report
        .hint(format!("start it: sudo systemctl start pm3-{user}"))
        .hint(format!(
            "see why it stopped: systemctl status pm3-{user}  /  journalctl -u pm3-{user} -n 50"
        ))
}

/// Sends one request and returns the body of the daemon's `OK` reply; an
/// `ERR` reply becomes its [`ErrorReport`].
pub fn send_command(cmd: Command) -> Result<String> {
    let what = command_name(&cmd);
    let (mut reader, key) = open_command_stream(cmd)?;
    let mut response = String::new();
    match reader.read_line(&mut response) {
        Ok(0) => Err(service_hints(
            ErrorReport::new("the daemon closed the connection without answering")
                .detail("request", what)
                .hint("if pm3 was just updated, the daemon may still be the old one: restart it"),
        )),
        Ok(_) => {
            let response = decode_reply_line(&key, &response)?;
            if let Some(error) = response.strip_prefix("ERR ") {
                return Err(ErrorReport::from_reply(error));
            }
            Ok(response
                .strip_prefix("OK ")
                .unwrap_or(response.strip_prefix("OK").unwrap_or(&response))
                .to_string())
        }
        Err(e) => Err(read_error(e, what)),
    }
}

/// The report for a failed read of the daemon's reply.
pub fn read_error(e: std::io::Error, what: &str) -> ErrorReport {
    match e.kind() {
        ErrorKind::TimedOut | ErrorKind::WouldBlock => {
            let mut r = ErrorReport::new("the daemon did not answer in time")
                .detail("request", what)
                .hint("wait longer: pm3 --timeout 300 ...");
            if matches!(what, "stop" | "restart" | "delete" | "revive" | "apply") {
                r = r.hint("stopping waits up to kill-timeout-ms (5 s by default) for each process to exit");
            }
            service_hints(r)
        }
        _ => service_hints(
            ErrorReport::new("lost the connection to the daemon")
                .detail("request", what)
                .detail("cause", e),
        ),
    }
}

fn command_name(cmd: &Command) -> &'static str {
    match cmd {
        Command::Ping => "ping",
        Command::Start { .. } => "start",
        Command::Stop { .. } => "stop",
        Command::Restart { .. } => "restart",
        Command::Delete { .. } => "delete",
        Command::Flush { .. } => "flush",
        Command::Reset { .. } => "reset",
        Command::List => "list",
        Command::ListPrograms => "list",
        Command::Logs { .. } => "logs",
        Command::Metrics { .. } => "metrics",
        Command::Server => "server",
        Command::Describe { .. } => "describe",
        Command::Dump => "save",
        Command::Revive => "revive",
        Command::Apply(_) => "up",
        Command::Down { .. } => "down",
        Command::Scale { .. } => "scale",
        Command::Reload { .. } => "reload",
        Command::Job { .. } => "job",
        Command::Db { .. } => "db",
        Command::Engines { .. } => "engines",
        Command::NotifyTest => "notify test",
    }
}

/// Sends one request and returns the reader for its reply lines, for
/// streaming commands such as `logs`.
pub fn open_command_stream(cmd: Command) -> Result<(BufReader<TcpStream>, [u8; 32])> {
    let config = Config::load()?;
    let key = config.key();
    let mut stream = connect(config.port, &config.path)?;
    let _ = stream.set_read_timeout(reply_timeout(&cmd));
    let what = command_name(&cmd);
    let line = Request::new(cmd).to_wire_line(&key);
    if line.len() > MAX_REQUEST_BYTES {
        // The daemon would drop the connection without a word.
        return Err(ErrorReport::new("the request is too large for the daemon")
            .detail("request", what)
            .detail(
                "size",
                format!("{} bytes, at most {MAX_REQUEST_BYTES}", line.len()),
            )
            .hint(
                "arguments and environment variables are part of it; move large values into files",
            ));
    }
    stream
        .write_all(line.as_bytes())
        .and_then(|_| stream.flush())
        .map_err(|e| {
            service_hints(
                ErrorReport::new("could not send the request to the daemon")
                    .detail("request", what)
                    .detail("cause", e),
            )
        })?;
    Ok((BufReader::new(stream), key))
}

/// How long to wait for the first reply line. Commands that stop applications
/// wait for SIGTERM grace periods (`kill_timeout_ms`, 5 s by default), so they
/// get far more time than quick queries. Log streams use a short timeout so
/// their readers can check for shutdown; they retry on `TimedOut`/`WouldBlock`.
fn reply_timeout(cmd: &Command) -> Option<Duration> {
    if let Command::Logs { .. } = cmd {
        return Some(Duration::from_secs(1));
    }
    if let Some(t) = ui::settings().timeout {
        return Some(t);
    }
    match cmd {
        Command::Stop { .. }
        | Command::Restart { .. }
        | Command::Delete { .. }
        | Command::Revive
        | Command::Down { .. }
        | Command::Scale { .. } => Some(Duration::from_secs(120)),
        // Waits for each layer, and each instance, to be ready.
        Command::Apply(_) | Command::Reload { .. } => Some(Duration::from_secs(900)),
        // Downloads and unpacks an engine.
        // pg_upgrade copies the data.
        Command::Db {
            action: pm3_common::protocol::DbAction::Upgrade,
            ..
        } => Some(Duration::from_secs(3900)),
        Command::Engines { .. } | Command::Db { .. } => Some(Duration::from_secs(600)),
        // Each channel is given 15 s.
        Command::NotifyTest => Some(Duration::from_secs(60)),
        _ => Some(Duration::from_secs(10)),
    }
}

/// Decrypts one reply line into its trimmed text.
pub fn decode_reply_line(key: &[u8; 32], line: &str) -> Result<String> {
    decode_reply(key, line)
        .map(|text| text.trim().to_string())
        .map_err(|e| {
            let cause = match e {
                DecryptError::BadBase64(e) => format!("not valid base64: {e}"),
                DecryptError::TooShort => "too short".into(),
                DecryptError::BadVersion(v) => format!("unsupported encryption version {v}"),
                DecryptError::Crypto => "does not authenticate with this account's key".into(),
            };
            ErrorReport::new("cannot read the daemon's reply")
                .detail("cause", cause)
                .detail("pm3", env!("CARGO_PKG_VERSION"))
                .hint("the CLI and the daemon are probably different versions; the installer updates both")
                .hint(format!(
                    "or the daemon restarted with a new key: run the command again (sudo systemctl restart pm3-{} if it keeps failing)",
                    user_name()
                ))
        })
}

/// Connects to this user's daemon (port from the config already read).
fn connect(port: u16, config_path: &Path) -> Result<TcpStream> {
    let address = format!("127.0.0.1:{port}");
    let stream = TcpStream::connect_timeout(
        &address.parse().expect("loopback address"),
        Duration::from_secs(3),
    )
    .map_err(|e| {
        let written = std::fs::metadata(config_path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|d| format!("{} ago", ui::fmt_duration(d.as_secs())))
            .unwrap_or_else(|| "unknown".into());
        let message = match e.kind() {
            ErrorKind::ConnectionRefused => "the pm3 daemon is not running",
            ErrorKind::TimedOut => "the pm3 daemon does not accept connections",
            _ => "cannot connect to the pm3 daemon",
        };
        service_hints(
            ErrorReport::new(message)
                .detail("address", &address)
                .detail("cause", &e)
                .detail(
                    "port from",
                    format!("{} (written {written})", config_path.display()),
                ),
        )
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    Ok(stream)
}
