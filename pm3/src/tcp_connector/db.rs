//! `pm3 db`: a database's address, a shell, a new password, trusting a
//! changed engine build.

use crate::tcp_connector::{Result, project, send_command};
use crate::ui;
use crate::utils::grid::{Cell, Column, Give, Grid};
use crossterm::style::Color;
use pm3_common::protocol::{Command, DbAction, ErrorReport};
use std::io::{BufRead, IsTerminal, Write};

fn ask(action: DbAction, target: &str, reveal: bool) -> Result<serde_json::Value> {
    ask_with(action, target, reveal, None)
}

fn ask_with(
    action: DbAction,
    target: &str,
    reveal: bool,
    arg: Option<String>,
) -> Result<serde_json::Value> {
    ask_from(action, target, reveal, arg, None)
}

fn ask_from(
    action: DbAction,
    target: &str,
    reveal: bool,
    arg: Option<String>,
    from: Option<String>,
) -> Result<serde_json::Value> {
    let reply = send_command(Command::Db {
        action,
        target: target.to_string(),
        reveal,
        arg,
        from,
    })?;
    serde_json::from_str(&reply)
        .map_err(|e| ErrorReport::new(format!("the daemon's reply is not JSON: {e}")))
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

/// `pm3 logs DB --backup [BLOCK]`.
pub fn backup_log(targets: Vec<String>, block: Option<String>, lines: Option<u64>) -> Result<()> {
    let [target] = targets.as_slice() else {
        return Err(ErrorReport::new("pm3 logs --backup takes one database")
            .hint("pm3 logs shop-db --backup [block]"));
    };
    let v = ask_with(DbAction::BackupLog, target, false, block)?;
    if ui::json() {
        println!("{v}");
        return Ok(());
    }
    let all: Vec<String> = serde_json::from_value(v["lines"].clone()).unwrap_or_default();
    if all.is_empty() {
        println!(
            "{}",
            ui::dim(format!(
                "{} {} has not run yet ({})",
                text(&v, "name"),
                text(&v, "block"),
                text(&v, "path")
            ))
        );
        return Ok(());
    }
    let n = lines.unwrap_or(40) as usize;
    for l in &all[all.len().saturating_sub(n)..] {
        let painted = if l.contains(" failed: ") || l.contains(" not sent to ") {
            ui::paint(l, Color::Red)
        } else if l.contains(" --- ") {
            ui::bold(l)
        } else {
            l.clone()
        };
        println!("{painted}");
    }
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
        Err(ErrorReport::new(format!("cannot run {program}: {e}")))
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

fn size_of(r: &serde_json::Value) -> u64 {
    r["files"]
        .as_array()
        .map(|f| f.iter().filter_map(|x| x["size"].as_u64()).sum())
        .unwrap_or(0)
}

fn sent_text(r: &serde_json::Value) -> String {
    let mut out: Vec<String> = Vec::new();
    if r["local"].as_bool().unwrap_or(true) && r["ok"].as_bool().unwrap_or(false) {
        out.push("here".into());
    }
    for s in r["sent"].as_array().cloned().unwrap_or_default() {
        let mark = if s["ok"].as_bool().unwrap_or(false) {
            ""
        } else {
            " (failed)"
        };
        out.push(format!("{}{mark}", text(&s, "to")));
    }
    out.join(", ")
}

pub fn backup(target: String, block: Option<String>) -> Result<()> {
    let v = ask_with(DbAction::Backup, &target, false, block)?;
    if ui::json() {
        println!("{v}");
        return Ok(());
    }
    let r = &v["record"];
    let files = r["files"].as_array().map_or(0, Vec::len);
    let took = r["ms"].as_u64().unwrap_or(0);
    if r["ok"].as_bool().unwrap_or(false) {
        println!(
            "{} {} {} {}: {} file{}, {}, {:.1} s · {}",
            ui::ok_mark(),
            target,
            text(r, "block"),
            text(r, "id"),
            files,
            if files == 1 { "" } else { "s" },
            ui::fmt_bytes(size_of(r)),
            took as f64 / 1000.0,
            sent_text(r)
        );
        Ok(())
    } else {
        Err(ErrorReport::new(format!("{target}: the backup failed"))
            .detail("because", text(r, "error"))
            .hint(format!("see the backups: pm3 db backups {target}")))
    }
}

pub fn backups(target: String) -> Result<()> {
    let v = ask(DbAction::Backups, &target, false)?;
    if ui::json() {
        println!("{v}");
        return Ok(());
    }
    let records = v["records"].as_array().cloned().unwrap_or_default();
    if records.is_empty() {
        println!("{target} has no backups yet");
        println!("hint: make one now: pm3 db backup {target}");
        return Ok(());
    }
    let mut grid = Grid::new(vec![
        Column::left("ID"),
        Column::left("BLOCK"),
        Column::left("FORMAT"),
        Column::right("SIZE"),
        Column::right("TOOK"),
        Column::left("WHERE").give(Give::Wrap),
    ]);
    for r in records.iter().rev() {
        let ok = r["ok"].as_bool().unwrap_or(false);
        grid.row(vec![
            Cell::new(text(r, "id")).color(if ok { Color::Green } else { Color::Red }),
            Cell::new(text(r, "block")),
            Cell::new(format!("{} {}", text(r, "format"), text(r, "compress"))),
            Cell::new(ui::fmt_bytes(size_of(r))),
            Cell::new(format!(
                "{:.1} s",
                r["ms"].as_u64().unwrap_or(0) as f64 / 1000.0
            )),
            if ok {
                Cell::new(sent_text(r))
            } else {
                Cell::new(format!("failed: {}", text(r, "error"))).color(Color::Red)
            },
        ]);
    }
    println!("{}", grid.render(ui::width()).trim_end());
    Ok(())
}

fn confirm(question: &str) -> Result<()> {
    if !std::io::stdin().is_terminal() {
        return Err(ErrorReport::new("pm3 db restore needs confirmation")
            .detail("would", question)
            .hint("add --yes to restore without asking"));
    }
    eprint!("{} {question} [y/N] ", ui::warn_mark());
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().lock().read_line(&mut answer);
    if matches!(answer.trim(), "y" | "Y" | "yes") {
        Ok(())
    } else {
        Err(ErrorReport::new("nothing was changed"))
    }
}

/// Waits (up to a minute) until the database answers again.
fn wait_healthy(name: &str) {
    for _ in 0..240 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        if let Ok(list) = super::status::fetch()
            && list
                .iter()
                .any(|p| p.name == name && p.health.as_deref() == Some("healthy"))
        {
            return;
        }
    }
}

/// Stops what uses the database, makes a safety backup, restores, starts
/// them again.
pub fn restore(target: String, id: Option<String>, from: Option<String>, yes: bool) -> Result<()> {
    let v = ask(DbAction::Backups, &target, false)?;
    let records = v["records"].as_array().cloned().unwrap_or_default();
    let chosen = match id.as_deref() {
        Some(i) if i != "latest" => i.to_string(),
        // From a `to`: the newest that reached one; else the newest here.
        _ => records
            .iter()
            .rev()
            .find(|r| {
                r["ok"].as_bool().unwrap_or(false)
                    && match &from {
                        Some(_) => r["sent"]
                            .as_array()
                            .is_some_and(|s| s.iter().any(|t| t["ok"].as_bool() == Some(true))),
                        None => r["local"].as_bool().unwrap_or(true),
                    }
            })
            .map(|r| text(r, "id"))
            .ok_or_else(|| {
                let place = if from.is_some() {
                    "sent anywhere"
                } else {
                    "on this disk"
                };
                ErrorReport::new(format!("{target} has no good backup {place}"))
                    .hint(format!("see them: pm3 db backups {target}"))
            })?,
    };
    let users: Vec<String> = serde_json::from_value(v["users"].clone()).unwrap_or_default();
    let engine = text(&v, "engine");
    if !yes {
        let mut q = format!("restore {target} from backup {chosen}, replacing its data now?");
        if !users.is_empty() {
            q = format!("{q} ({} stop meanwhile)", users.join(", "));
        }
        confirm(&q)?;
    }
    if !users.is_empty() {
        send_command(Command::Stop {
            targets: users.clone(),
        })?;
        println!("{} stopped {}", ui::ok_mark(), users.join(", "));
    }
    let result = (|| -> Result<()> {
        // A safety copy of what is there now.
        if let Ok(s) = ask(DbAction::Backup, &target, false)
            && s["record"]["ok"].as_bool().unwrap_or(false)
        {
            println!(
                "{} safety backup {}",
                ui::ok_mark(),
                text(&s["record"], "id")
            );
        }
        let valkey = engine == "valkey";
        if valkey {
            send_command(Command::Stop {
                targets: vec![target.clone()],
            })?;
        }
        let r = ask_from(
            DbAction::Restore,
            &target,
            false,
            Some(chosen.clone()),
            from.clone(),
        );
        if valkey {
            send_command(Command::Restart {
                targets: vec![target.clone()],
            })?;
            wait_healthy(&target);
        }
        let r = r?;
        println!("{} {}: {}", ui::ok_mark(), target, text(&r, "note"));
        Ok(())
    })();
    if !users.is_empty() {
        send_command(Command::Restart {
            targets: users.clone(),
        })?;
        println!("{} started {}", ui::ok_mark(), users.join(", "));
    }
    result
}

/// `pm3 db import`: stops what uses the database, makes a safety backup
/// (when the database has backup blocks), imports, starts them again.
pub fn import(
    target: String,
    from: Option<String>,
    file: Option<std::path::PathBuf>,
    database: Option<String>,
    yes: bool,
) -> Result<()> {
    let source = match (&from, &file) {
        (Some(u), _) => u.clone(),
        (None, Some(f)) => {
            let abs = std::fs::canonicalize(f)
                .map_err(|e| ErrorReport::new(format!("{}: {e}", f.display())))?;
            format!("file:{}", abs.display())
        }
        _ => return Err(ErrorReport::new("give --from URL or --from-file FILE")),
    };
    let shown = match &from {
        Some(u) => redact(u),
        None => source.trim_start_matches("file:").to_string(),
    };
    let v = ask(DbAction::Backups, &target, false)?;
    let users: Vec<String> = serde_json::from_value(v["users"].clone()).unwrap_or_default();
    let engine = text(&v, "engine");
    if !yes {
        let mut q = format!("import {shown} into {target}, replacing what the dump replaces?");
        if !users.is_empty() {
            q = format!("{q} ({} stop meanwhile)", users.join(", "));
        }
        confirm(&q)?;
    }
    if !users.is_empty() {
        send_command(Command::Stop {
            targets: users.clone(),
        })?;
        println!("{} stopped {}", ui::ok_mark(), users.join(", "));
    }
    let result = (|| -> Result<()> {
        // A safety copy of what is there now, when it has a backup block.
        if let Ok(s) = ask(DbAction::Backup, &target, false)
            && s["record"]["ok"].as_bool().unwrap_or(false)
        {
            println!(
                "{} safety backup {}",
                ui::ok_mark(),
                text(&s["record"], "id")
            );
        }
        let valkey = engine == "valkey";
        if valkey {
            send_command(Command::Stop {
                targets: vec![target.clone()],
            })?;
        }
        let r = ask_from(DbAction::Import, &target, false, database, Some(source));
        if valkey {
            send_command(Command::Restart {
                targets: vec![target.clone()],
            })?;
            wait_healthy(&target);
        }
        let r = r?;
        println!("{} {}: {}", ui::ok_mark(), target, text(&r, "note"));
        Ok(())
    })();
    if !users.is_empty() {
        send_command(Command::Restart {
            targets: users.clone(),
        })?;
        println!("{} started {}", ui::ok_mark(), users.join(", "));
    }
    result
}

/// The URL without its password.
fn redact(url: &str) -> String {
    match (url.find("://"), url.rfind('@')) {
        (Some(s), Some(at)) if at > s => match url[s + 3..at].split_once(':') {
            Some((user, _)) => format!("{}{user}:***{}", &url[..s + 3], &url[at..]),
            None => url.to_string(),
        },
        _ => url.to_string(),
    }
}

/// `pm3 db update DB [--now]`.
pub fn update(target: String, now: bool) -> Result<()> {
    let v = ask_with(
        DbAction::Update,
        &target,
        false,
        now.then(|| "now".to_string()),
    )?;
    if ui::json() {
        println!("{v}");
        return Ok(());
    }
    println!("{} {target}: {}", ui::ok_mark(), text(&v, "note"));
    Ok(())
}

/// `pm3 db upgrade DB --to 18 | --finish`.
pub fn upgrade(target: String, to: Option<String>, finish: bool, yes: bool) -> Result<()> {
    let arg = match (&to, finish) {
        (_, true) => "finish".to_string(),
        (Some(to), false) if yes => format!("to:{to}:yes"),
        (Some(to), false) => format!("to:{to}"),
        (None, false) => return Err(ErrorReport::new("--to VERSION or --finish")),
    };
    if !finish && !ui::json() {
        println!(
            "{target}: moving the data to {}; the database stops for it",
            to.as_deref().unwrap_or_default()
        );
    }
    let v = match ask_with(DbAction::Upgrade, &target, false, Some(arg.clone())) {
        Ok(v) => v,
        // No backup block: ask, as restore and import do.
        Err(e)
            if !yes
                && !finish
                && format!("{e:#}").contains("--yes")
                && std::io::stdin().is_terminal() =>
        {
            eprintln!("{} {e:#}", ui::warn_mark());
            confirm("go on without a backup?")?;
            ask_with(
                DbAction::Upgrade,
                &target,
                false,
                Some(format!("{arg}:yes")),
            )?
        }
        Err(e) => return Err(e),
    };
    if ui::json() {
        println!("{v}");
        return Ok(());
    }
    println!("{} {target}: {}", ui::ok_mark(), text(&v, "note"));
    Ok(())
}
