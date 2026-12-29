//! `pm3 notify test`: a message to each alert channel of `pm3.kdl`.

use crate::tcp_connector::{Result, send_command};
use crate::ui;
use pm3_common::protocol::{Command, ErrorReport};

pub fn test() -> Result<()> {
    let reply = send_command(Command::NotifyTest)?;
    let v: serde_json::Value = serde_json::from_str(&reply)
        .map_err(|e| ErrorReport::new(format!("the daemon's reply is not JSON: {e}")))?;
    if ui::json() {
        println!("{v}");
        return Ok(());
    }
    let channels = v["channels"].as_array().cloned().unwrap_or_default();
    if channels.is_empty() {
        return Err(ErrorReport::new("no alert channel is set")
            .hint("add one to ~/.pm3/pm3.kdl: notify \"telegram\" token-env=\"TG_TOKEN\" chat=\"-100123\"")
            .hint("put the secret in ~/.pm3/.env, then restart the daemon: sudo systemctl restart pm3-$USER"));
    }
    let mut failed = 0;
    for c in &channels {
        let label = c["channel"].as_str().unwrap_or_default();
        if c["ok"].as_bool() == Some(true) {
            println!("{} {label}: sent", ui::ok_mark());
        } else {
            failed += 1;
            println!(
                "{} {label}: {}",
                ui::fail_mark(),
                c["error"].as_str().unwrap_or("failed")
            );
        }
    }
    if failed > 0 {
        return Err(ErrorReport::new(format!(
            "{failed} of {} channels did not take the message",
            channels.len()
        )));
    }
    Ok(())
}
