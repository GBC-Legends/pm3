//! `pm3 engines`: the database engine builds pm3 downloaded.

use crate::tcp_connector::{Result, send_command};
use crate::ui;
use crate::utils::grid::{Cell, Column, Give, Grid};
use crossterm::style::Color;
use pm3_common::protocol::{Command, EnginesAction, ErrorReport};

fn ask(action: EnginesAction, target: Option<String>) -> Result<serde_json::Value> {
    let reply = send_command(Command::Engines { action, target })?;
    serde_json::from_str(&reply)
        .map_err(|e| ErrorReport::new(format!("the daemon's reply is not JSON: {e}")).into())
}

fn s(v: &serde_json::Value) -> &str {
    v.as_str().unwrap_or_default()
}

pub fn ls() -> Result<()> {
    let v = ask(EnginesAction::Ls, None)?;
    if ui::json() {
        println!("{v}");
        return Ok(());
    }
    let builds = v["builds"].as_array().cloned().unwrap_or_default();
    if builds.is_empty() {
        println!("no engine builds yet (platform {})", s(&v["platform"]));
        println!("hint: a database in infra.pm3.kdl gets its engine at pm3 up");
        return Ok(());
    }
    let mut grid = Grid::new(vec![
        Column::left("BUILD"),
        Column::right("SIZE"),
        Column::left("USED BY").give(Give::Wrap),
        Column::left("CHECK").give(Give::Wrap),
        Column::left("SOURCE").give(Give::Wrap),
    ]);
    let mut total = 0;
    for b in &builds {
        let size = b["size"].as_u64().unwrap_or(0);
        total += size;
        let users: Vec<&str> = b["used_by"]
            .as_array()
            .map(|a| a.iter().map(s).collect())
            .unwrap_or_default();
        let check = s(&b["check"]);
        let color = match check {
            "ok" => Color::Green,
            "not used here" => Color::DarkGrey,
            _ => Color::Red,
        };
        grid.row(vec![
            Cell::new(s(&b["name"])).bold(),
            Cell::new(ui::fmt_bytes(size)),
            if users.is_empty() {
                Cell::new("unused").color(Color::DarkGrey)
            } else {
                Cell::new(users.join(", "))
            },
            Cell::new(check).color(color),
            Cell::new(s(&b["source"])).color(Color::DarkGrey),
        ]);
    }
    println!("{}", grid.render(ui::width()).trim_end());
    println!(
        "{} build{}, {} · platform {}",
        builds.len(),
        if builds.len() == 1 { "" } else { "s" },
        ui::fmt_bytes(total),
        s(&v["platform"])
    );
    if builds
        .iter()
        .any(|b| b["used_by"].as_array().is_some_and(|a| a.is_empty()))
    {
        println!("hint: remove the unused ones: pm3 engines gc");
    }
    Ok(())
}

pub fn gc() -> Result<()> {
    let v = ask(EnginesAction::Gc, None)?;
    if ui::json() {
        println!("{v}");
        return Ok(());
    }
    let removed = v["removed"].as_array().cloned().unwrap_or_default();
    if removed.is_empty() {
        println!("{} every build is in use; nothing removed", ui::ok_mark());
        return Ok(());
    }
    let mut total = 0;
    for r in &removed {
        let size = r["size"].as_u64().unwrap_or(0);
        total += size;
        println!(
            "{} removed {} ({})",
            ui::ok_mark(),
            s(&r["name"]),
            ui::fmt_bytes(size)
        );
    }
    println!("{} freed", ui::fmt_bytes(total));
    Ok(())
}

pub fn repair(build: Vec<String>) -> Result<()> {
    let target = (!build.is_empty()).then(|| build.join(" "));
    let v = ask(EnginesAction::Repair, target)?;
    if ui::json() {
        println!("{v}");
        return Ok(());
    }
    let done = v["repaired"].as_array().cloned().unwrap_or_default();
    if done.is_empty() {
        println!(
            "{} every build matches its lock; nothing to repair",
            ui::ok_mark()
        );
        return Ok(());
    }
    for r in &done {
        println!(
            "{} reinstalled {} from {}",
            ui::ok_mark(),
            s(&r["name"]),
            s(&r["source"])
        );
    }
    println!("hint: restart the databases that use them: pm3 restart NAME");
    Ok(())
}
