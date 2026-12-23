use std::io::Result;

pub fn dump_program() -> Result<String> {
    let reply = crate::tcp_connector::send_command(pm3_common::protocol::Command::Dump)?;
    Ok(reply)
}
