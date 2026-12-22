use std::io::Result;

pub fn revive_program() -> Result<String> {
    let reply = crate::tcp_connector::send_command(pm3_common::protocol::Command::Revive)?;
    Ok(reply)
}
