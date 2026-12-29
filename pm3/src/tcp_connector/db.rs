//! `pm3 db`: a database's address, a shell, a new password, trusting a
//! changed engine build.

use crate::tcp_connector::{Result, project, send_command};
use crate::ui;
use pm3_common::protocol::{Command, DbAction, ErrorReport};

fn ask(action: DbAction, target: &str, reveal: bool) -> Result<serde_json::Value> {
    let reply = send_command(Command::Db {
        action,
        target: target.to_string(),
        reveal,
    })?;
    serde_json::from_str(&reply)
        .map_err(|e| ErrorReport::new(format!("the daemon's reply is not JSON: {e}")).into())
}

fn text(v: &serde_json::Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}

pub fn url(target: String, reveal: bool) -> Result<()> {
    let v = ask(DbAction::Url, &target, reveal)?;
    if ui::json() {
        println!("{v}");
        return Ok(());
    }
    println!("{}", text(&v, "url"));
    Ok(())
}

pub fn shell(target: String) -> Result<()> {
    let v = ask(DbAction::Shell, &target, false)?;
    let program = text(&v, "program");
    let args: Vec<String> = serde_json::from_value(v["args"].clone()).unwrap_or_default();
    let env: Vec<(String, String)> = serde_json::from_value(v["env"].clone()).unwrap_or_default();
    let mut cmd = std::process::Command::new(&program);
    cmd.args(&args).envs(env);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = cmd.exec();
        Err(ErrorReport::new(format!("cannot run {program}: {e}")).into())
    }
    #[cfg(not(unix))]
    {
        let status = cmd
            .status()
            .map_err(|e| ErrorReport::new(format!("cannot run {program}: {e}")))?;
        std::process::exit(status.code().unwrap_or(1));
    }
}

pub fn rotate(target: String) -> Result<()> {
    let v = ask(DbAction::Rotate, &target, false)?;
    let users: Vec<String> = serde_json::from_value(v["users"].clone()).unwrap_or_default();
    if ui::json() && users.is_empty() {
        println!("{v}");
        return Ok(());
    }
    println!("{} {}: {}", ui::ok_mark(), target, text(&v, "note"));
    if users.is_empty() {
        return Ok(());
    }
    // They read the password at start: one at a time, each waiting for the one before.
    project::reload(users)
}

pub fn trust(target: String) -> Result<()> {
    let v = ask(DbAction::Trust, &target, false)?;
    if ui::json() {
        println!("{v}");
        return Ok(());
    }
    println!("{} {}", ui::ok_mark(), text(&v, "note"));
    Ok(())
}
