//! Health checks: is the application doing its job, not only alive.
//! `http` wants an answer with an expected status, `tcp` an accepted
//! connection, `cmd` a command that exits with 0, `notify` a `READY=1`
//! datagram (the sd_notify protocol) on the socket in `NOTIFY_SOCKET`.
//!
//! The states follow docker: `starting` until `passes` checks in a row
//! pass (failures in the start period do not count), then `healthy`,
//! `unhealthy` after `retries` failures in a row, and back with `passes`
//! successes.

use pm3_common::config::{Health, HealthCheck};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::{Instant, timeout};

/// The most of an HTTP answer that is read.
const MAX_ANSWER: usize = 64 * 1024;

/// The check's text with `{port}` filled in.
pub fn fill(text: &str, port: Option<u16>) -> String {
    match port {
        Some(p) => text.replace("{port}", &p.to_string()),
        None => text.to_string(),
    }
}

/// One check: Ok, or why it failed (`GET /health → 503`).
pub async fn check(
    h: &Health,
    port: Option<u16>,
    cwd: &Path,
    env: &std::collections::BTreeMap<String, String>,
) -> Result<(), String> {
    let limit = Duration::from_millis(h.timeout_ms.max(1));
    match &h.check {
        HealthCheck::Http { url } => {
            let url = fill(url, port);
            let started = Instant::now();
            timeout(limit, http(h, &url))
                .await
                .map_err(|_| format!("{} {} timed out", h.method, path_of(&url)))??;
            if let Some(max) = h.max_response_ms
                && started.elapsed() > Duration::from_millis(max)
            {
                return Err(format!(
                    "{} {} took {} ms (max-response {max} ms)",
                    h.method,
                    path_of(&url),
                    started.elapsed().as_millis()
                ));
            }
            Ok(())
        }
        HealthCheck::Tcp { target } => {
            let target = fill(target, port);
            let addr = if target.contains(':') {
                target.clone()
            } else {
                format!("127.0.0.1:{target}")
            };
            match timeout(limit, tokio::net::TcpStream::connect(&addr)).await {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(e)) => Err(format!("tcp {addr}: {e}")),
                Err(_) => Err(format!("tcp {addr} timed out")),
            }
        }
        HealthCheck::Cmd { argv } => {
            let Some((program, args)) = argv.split_first() else {
                return Err("cmd: no command".into());
            };
            let mut cmd = tokio::process::Command::new(fill(program, port));
            cmd.args(args.iter().map(|a| fill(a, port)))
                .current_dir(cwd)
                .env_clear()
                .envs(env)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            if let Some(p) = port {
                cmd.env("PORT", p.to_string());
            }
            let mut child = cmd.spawn().map_err(|e| format!("cmd {program}: {e}"))?;
            match timeout(limit, child.wait()).await {
                Ok(Ok(s)) if s.success() => Ok(()),
                Ok(Ok(s)) => Err(format!(
                    "cmd {program} exited with {}",
                    s.code().map_or("a signal".into(), |c| c.to_string())
                )),
                Ok(Err(e)) => Err(format!("cmd {program}: {e}")),
                Err(_) => Err(format!("cmd {program} timed out")),
            }
        }
        // Answered by the application itself, through its socket.
        HealthCheck::Notify => Ok(()),
    }
}

fn path_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.find('/').map_or("/", |i| &rest[i..])
}

/// `GET /health → 503`: a plain HTTP/1.1 request (no TLS: checks go to
/// the application's own port).
async fn http(h: &Health, url: &str) -> Result<(), String> {
    let what = format!("{} {}", h.method, path_of(url));
    let Some(rest) = url.strip_prefix("http://") else {
        return Err(format!("{url}: only http:// is checked"));
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let addr = if authority.contains(':') {
        authority.to_string()
    } else {
        format!("{authority}:80")
    };
    let mut stream = tokio::net::TcpStream::connect(&addr)
        .await
        .map_err(|e| format!("{what}: {e}"))?;
    let mut request = format!(
        "{} {path} HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: pm3-health\r\nConnection: close\r\n",
        h.method
    );
    for (k, v) in &h.headers {
        request.push_str(&format!("{k}: {v}\r\n"));
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|e| format!("{what}: {e}"))?;
    let mut answer = Vec::with_capacity(1024);
    let mut buf = [0u8; 8192];
    loop {
        let n = stream
            .read(&mut buf)
            .await
            .map_err(|e| format!("{what}: {e}"))?;
        if n == 0 || answer.len() >= MAX_ANSWER {
            break;
        }
        answer.extend_from_slice(&buf[..n]);
        // The status is enough unless the body is looked at.
        if h.body_regex.is_none() && answer.windows(2).any(|w| w == b"\r\n") {
            break;
        }
    }
    let text = String::from_utf8_lossy(&answer);
    let status: u16 = text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("{what}: not an HTTP answer"))?;
    let (lo, hi) = h.expect_status;
    if status < lo || status > hi {
        return Err(format!("{what} → {status}"));
    }
    if let Some(re) = &h.body_regex {
        let body = text.split_once("\r\n\r\n").map_or("", |(_, b)| b);
        let re = regex_lite::Regex::new(re).map_err(|e| format!("body-regex: {e}"))?;
        if !re.is_match(body) {
            return Err(format!("{what} → {status}, body does not match {re}"));
        }
    }
    Ok(())
}

/// What a check result does to the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    None,
    Healthy,
    Unhealthy,
}

/// Counts in a row, and the state they lead to.
#[derive(Debug, Default, Clone)]
pub struct Tally {
    pub passes: u32,
    pub fails: u32,
}

impl Tally {
    /// Adds a result; `in_start` while the start period runs. `healthy`:
    /// the state now (None while starting).
    pub fn add(&mut self, h: &Health, ok: bool, in_start: bool, healthy: Option<bool>) -> Change {
        if ok {
            self.fails = 0;
            self.passes += 1;
            if healthy != Some(true) && self.passes >= h.passes.max(1) {
                return Change::Healthy;
            }
        } else {
            self.passes = 0;
            if in_start && healthy.is_none() {
                return Change::None;
            }
            self.fails += 1;
            if healthy != Some(false) && self.fails >= h.retries.max(1) {
                return Change::Unhealthy;
            }
        }
        Change::None
    }
}

/// The sd_notify socket of one run (Linux: an abstract socket, so no
/// path length limits or files to clean up).
#[cfg(target_os = "linux")]
pub fn notify_socket(idx: u64, run: u64) -> std::io::Result<(String, tokio::net::UnixDatagram)> {
    use std::os::linux::net::SocketAddrExt;
    let name = format!("pm3-{}-{idx}-{run}", std::process::id());
    let addr = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes())?;
    let socket = std::os::unix::net::UnixDatagram::bind_addr(&addr)?;
    socket.set_nonblocking(true)?;
    Ok((
        format!("@{name}"),
        tokio::net::UnixDatagram::from_std(socket)?,
    ))
}

/// Whether an sd_notify datagram says the application is ready.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn says_ready(datagram: &[u8]) -> bool {
    String::from_utf8_lossy(datagram)
        .lines()
        .any(|l| l.trim() == "READY=1")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn health(check: HealthCheck) -> Health {
        let mut h = Health::new(check);
        h.retries = 2;
        h.passes = 1;
        h.timeout_ms = 1000;
        h
    }

    #[test]
    fn the_states_go_like_docker() {
        let h = health(HealthCheck::Notify);
        let mut t = Tally::default();
        // Failures in the start period do not count.
        assert_eq!(t.add(&h, false, true, None), Change::None);
        assert_eq!(t.add(&h, false, true, None), Change::None);
        assert_eq!(t.add(&h, true, true, None), Change::Healthy);
        assert_eq!(t.add(&h, false, false, Some(true)), Change::None);
        assert_eq!(t.add(&h, false, false, Some(true)), Change::Unhealthy);
        assert_eq!(t.add(&h, false, false, Some(false)), Change::None);
        assert_eq!(t.add(&h, true, false, Some(false)), Change::Healthy);
        // Still starting after the period: failures count.
        let mut t = Tally::default();
        assert_eq!(t.add(&h, false, false, None), Change::None);
        assert_eq!(t.add(&h, false, false, None), Change::Unhealthy);
    }

    #[test]
    fn ports_fill_in_and_paths_show() {
        assert_eq!(
            fill("http://127.0.0.1:{port}/health", Some(3001)),
            "http://127.0.0.1:3001/health"
        );
        assert_eq!(path_of("http://127.0.0.1:3001/health?x=1"), "/health?x=1");
        assert_eq!(path_of("http://127.0.0.1:3001"), "/");
        assert!(says_ready(b"STATUS=up\nREADY=1\n"));
        assert!(!says_ready(b"READY=0"));
    }

    #[tokio::test]
    async fn http_and_tcp_checks() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut n = 0;
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    return;
                };
                n += 1;
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf).await;
                let status = if n == 2 { "503 Busy" } else { "200 OK" };
                let _ = s
                    .write_all(
                        format!("HTTP/1.1 {status}\r\nContent-Length: 2\r\n\r\nok").as_bytes(),
                    )
                    .await;
            }
        });
        let env = Default::default();
        let cwd = std::env::temp_dir();
        let mut h = health(HealthCheck::Http {
            url: "http://127.0.0.1:{port}/health".into(),
        });
        assert_eq!(check(&h, Some(port), &cwd, &env).await, Ok(()));
        assert_eq!(
            check(&h, Some(port), &cwd, &env).await,
            Err("GET /health → 503".into())
        );
        h.body_regex = Some("^no".into());
        assert!(
            check(&h, Some(port), &cwd, &env)
                .await
                .unwrap_err()
                .contains("body")
        );
        let t = health(HealthCheck::Tcp {
            target: "{port}".into(),
        });
        assert_eq!(check(&t, Some(port), &cwd, &env).await, Ok(()));
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let gone = closed.local_addr().unwrap().port();
        drop(closed);
        assert!(check(&t, Some(gone), &cwd, &env).await.is_err());
    }
}
