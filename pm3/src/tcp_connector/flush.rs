use pm3_common::protocol::Command;
use std::io::{Error, ErrorKind, Result};

use crate::tcp_connector::send_command;

pub fn flush_program(mut programs: Vec<String>) -> Result<String> {
    let reply = send_command(pm3_common::protocol::Command::ListPrograms)?;
    let clean = reply.strip_prefix("OK ").unwrap_or(&reply);

    let mut resolved = Vec::new();
    let mut parts = clean.split_whitespace();

    while let Some(id) = parts.next() {
        if let Some(name) = parts.next() {
            if programs.is_empty() {
                resolved.push(id.to_string());
            } else if programs.iter().any(|p| p == id || p == name) {
                resolved.push(id.to_string());
            }
        }
    }

    programs = resolved;

    if programs.is_empty() {
        return Err(Error::new(ErrorKind::InvalidInput, "no programs found"));
    }

    let reply = send_command(Command::Flush { targets: programs })?;

    Ok(reply)
}
