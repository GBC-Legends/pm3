pub mod delete;
pub mod describe;
pub mod dump;
pub mod flush;
pub mod logs;
pub mod metrics;
pub mod monitor;
pub mod ping;
pub mod restart;
pub mod revive;
pub mod start;
pub mod status;
pub mod stop;

use crate::utils::config::Config;
use pm3_common::crypto::DecryptError;
use pm3_common::protocol::{Command, Request, decode_reply};
use std::io::{BufRead, BufReader, Error, ErrorKind, Result, Write};
use std::net::TcpStream;
use std::time::Duration;

/// Sends one request and returns the daemon's reply (`OK ...`); an `ERR ...`
/// reply becomes an error carrying the daemon's message.
pub fn send_command(cmd: Command) -> Result<String> {
    let (mut reader, key) = open_command_stream(cmd)?;
    let mut response = String::new();

    match reader.read_line(&mut response) {
        Ok(0) => {
            eprintln!("pm3: daemon closed connection without responding");
            Err(Error::new(
                ErrorKind::UnexpectedEof,
                "daemon closed connection (if the daemon was just updated, restart it)",
            ))
        }
        Ok(_) => {
            let response = decode_reply_line(&key, &response)?;
            if let Some(error) = response.strip_prefix("ERR ") {
                return Err(Error::other(error.to_owned()));
            }
            Ok(response)
        }
        Err(e) => {
            match e.kind() {
                ErrorKind::TimedOut | ErrorKind::WouldBlock => {
                    eprintln!("pm3: daemon response timed out");
                }
                ErrorKind::ConnectionReset => {
                    eprintln!("pm3: connection reset while reading response");
                }
                _ => {
                    eprintln!("pm3: failed to read response from daemon: {}", e);
                }
            }
            Err(e)
        }
    }
}

/// Sends one request and returns the reader for its reply lines, for
/// streaming commands such as `logs`.
pub fn open_command_stream(cmd: Command) -> Result<(BufReader<TcpStream>, [u8; 32])> {
    let config = Config::load()?;
    let key = config.key();
    let mut stream = connect(config.port)?;
    stream.set_read_timeout(reply_timeout(&cmd))?;

    let line = Request::new(cmd).to_wire_line(&key);
    if let Err(e) = stream.write_all(line.as_bytes()).and_then(|_| stream.flush()) {
        match e.kind() {
            ErrorKind::BrokenPipe => eprintln!("pm3: daemon closed connection (broken pipe)"),
            ErrorKind::ConnectionReset => eprintln!("pm3: connection reset by daemon"),
            _ => eprintln!("pm3: failed to send command to daemon: {}", e),
        }
        return Err(e);
    }
    Ok((BufReader::new(stream), key))
}

/// How long to wait for the first reply line. Commands that stop applications
/// wait for SIGTERM grace periods (`kill_timeout_ms`, 5 s by default), so they
/// get far more time than quick queries. Log streams use a short timeout so
/// their readers can check for shutdown; they retry on `TimedOut`/`WouldBlock`.
fn reply_timeout(cmd: &Command) -> Option<Duration> {
    match cmd {
        Command::Logs { .. } => Some(Duration::from_secs(1)),
        Command::Stop { .. }
        | Command::Restart { .. }
        | Command::Delete { .. }
        | Command::Revive => Some(Duration::from_secs(120)),
        _ => Some(Duration::from_secs(10)),
    }
}

/// Decrypts one reply line into its trimmed text.
pub fn decode_reply_line(key: &[u8; 32], line: &str) -> Result<String> {
    match decode_reply(key, line) {
        Ok(text) => Ok(text.trim().to_string()),
        Err(e) => {
            match e {
                DecryptError::BadBase64(e) => {
                    eprintln!("pm3: daemon response is not valid base64: {}", e);
                }
                DecryptError::TooShort => eprintln!("pm3: daemon response is too short"),
                DecryptError::BadVersion(v) => {
                    eprintln!("pm3: unsupported encryption version: {}", v);
                }
                DecryptError::Crypto => {
                    eprintln!(
                        "pm3: failed to authenticate daemon response (is the daemon older than this pm3? restart it)"
                    );
                }
            }
            Err(Error::new(ErrorKind::InvalidData, "decryption failed"))
        }
    }
}

/// Connects to this user's daemon (port from the config already read).
fn connect(port: u16) -> Result<TcpStream> {
    let address = format!("127.0.0.1:{port}");

    let stream = match TcpStream::connect(&address) {
        Ok(s) => s,
        Err(e) => {
            match e.kind() {
                ErrorKind::ConnectionRefused => {
                    eprintln!("pm3: daemon is not running (connection refused)");
                }
                ErrorKind::TimedOut => {
                    eprintln!("pm3: connection to daemon timed out");
                }
                ErrorKind::AddrNotAvailable => {
                    eprintln!("pm3: invalid daemon address {}", address);
                }
                _ => {
                    eprintln!("pm3: failed to connect to daemon: {}", e);
                }
            }

            return Err(e);
        }
    };

    if let Err(e) = stream.set_read_timeout(Some(Duration::from_secs(3))) {
        eprintln!("pm3: failed to configure socket timeout: {}", e);
        return Err(e);
    }

    Ok(stream)
}
