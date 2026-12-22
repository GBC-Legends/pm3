use crate::tcp_connector::send_command;
use std::io::Result;

pub fn ping_server() -> Result<String> {
    let reply = send_command(pm3_common::protocol::Command::Ping)?;
    Ok(format!("Response from daemon: {}", reply))
}
