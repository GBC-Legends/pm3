use std::io::{Error, ErrorKind, Result};

use crate::tcp_connector::send_command;

/// `pm3 metrics <id|name> [--since SECONDS]`: recent CPU/RAM samples, oldest first.
pub fn request_metrics(target: String, since_secs: u64) -> Result<String> {
    let id: u64 = resolve_id(&target)?
        .parse()
        .map_err(|_| Error::new(ErrorKind::InvalidData, "daemon returned a non-numeric id"))?;
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .saturating_sub(since_secs);
    let reply = send_command(pm3_common::protocol::Command::Metrics { id, since: since as i64 })?;
    let mut out = String::from("TIME(unix)  CPU%    MEM(MiB)");
    for line in reply.lines().skip(1) {
        let mut parts = line.split_ascii_whitespace();
        let (Some(ts), Some(cpu), Some(mem)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let cpu = cpu.parse::<f64>().unwrap_or(0.0) / 10.0;
        let mem = mem.parse::<f64>().unwrap_or(0.0) / 1024.0;
        out.push_str(&format!("\n{ts}  {cpu:>6.1}  {mem:>9.1}"));
    }
    Ok(out)
}

fn resolve_id(target: &str) -> Result<String> {
    let reply = send_command(pm3_common::protocol::Command::ListPrograms)?;
    let clean = reply.strip_prefix("OK ").unwrap_or(&reply);
    let mut parts = clean.split_whitespace();
    while let (Some(id), Some(name)) = (parts.next(), parts.next()) {
        if target == id || target == name {
            return Ok(id.to_string());
        }
    }
    Err(Error::new(ErrorKind::NotFound, format!("process '{target}' not found")))
}
