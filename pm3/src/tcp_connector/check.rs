//! `pm3 check`: reads the saved definitions the way `pm3 revive` will, here,
//! without the daemon, and says what is wrong in each file. Also takes
//! `infra.pm3.kdl` files, read the way `pm3 apply` will.

use crate::tcp_connector::{Result, apply};
use crate::ui;
use crate::utils::pm3_safe_dir::pm3_home_dir_safe;
use crossterm::style::Color;
use pm3_common::kdl_config;
use pm3_common::protocol::ErrorReport;
use std::collections::HashMap;
use std::path::PathBuf;

pub fn run(files: Vec<PathBuf>) -> Result<()> {
    let dir = pm3_home_dir_safe().join("configs");
    let files = if files.is_empty() {
        let entries = std::fs::read_dir(&dir).map_err(|e| {
            ErrorReport::new("cannot read the saved definitions")
                .detail("directory", dir.display())
                .detail("cause", e)
                .hint("definitions are written by: pm3 save")
        })?;
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                matches!(
                    p.extension().and_then(|e| e.to_str()),
                    Some("kdl" | "json" | "proc")
                )
            })
            .collect();
        files.sort();
        files
    } else {
        files
    };

    let mut failed = 0;
    let mut ids: HashMap<u64, String> = HashMap::new();
    let mut results = Vec::new();
    for path in &files {
        let shown = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if ext != "kdl" {
            results.push(serde_json::json!({ "file": path, "ok": true, "note": "older format; converted to .kdl on the next revive" }));
            if !ui::json() {
                println!(
                    "{} {shown}  {}",
                    ui::paint(ui::warn_mark(), Color::Yellow),
                    ui::dim("older format; converted to .kdl on the next revive")
                );
            }
            continue;
        }
        if shown.ends_with(".pm3.kdl") && path.parent() != Some(dir.as_path()) {
            // A project's infra file, as `pm3 apply` reads it.
            match apply::read(path, None) {
                Ok(infra) => {
                    let names: Vec<&str> = infra
                        .processes
                        .iter()
                        .map(|c| c.proc_name.as_str())
                        .collect();
                    results.push(serde_json::json!({
                        "file": path, "ok": true, "processes": names, "format_3": infra.outdated,
                    }));
                    if !ui::json() {
                        let mut note = format!("infra file · {}", names.join(", "));
                        if !infra.outdated.is_empty() {
                            note.push_str(&format!(
                                " · format=3: {} (rewrite: pm3 export {} --only {} --force)",
                                infra.outdated.join(", "),
                                shown,
                                infra.outdated.join(",")
                            ));
                        }
                        println!(
                            "{} {shown}  {}",
                            ui::paint(ui::ok_mark(), Color::Green),
                            ui::dim(note)
                        );
                    }
                }
                Err(e) => {
                    failed += 1;
                    results.push(serde_json::json!({ "file": path, "ok": false, "error": e }));
                    if !ui::json() {
                        println!("{}", ui::render_error(&e));
                    }
                }
            }
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string());
        let older = text.as_deref().ok().and_then(format_of).filter(|f| *f < 4);
        let parsed =
            text.and_then(|t| kdl_config::read_file(&t, stem))
                .and_then(|(cfg, legacy)| {
                    match cfg.id.and_then(|id| ids.get(&id).map(|o| (id, o))) {
                        Some((id, other)) => Err(format!(
                            "id={id} is also used by {other}; one of them gets a new id on revive"
                        )),
                        None => Ok((cfg, legacy)),
                    }
                });
        match parsed {
            Ok((cfg, legacy)) => {
                if let Some(id) = cfg.id {
                    ids.insert(id, shown.clone());
                }
                results
                    .push(serde_json::json!({ "file": path, "ok": true, "name": cfg.proc_name }));
                if !ui::json() {
                    let mut state = if cfg.active {
                        "active"
                    } else {
                        "saved as stopped"
                    }
                    .to_string();
                    if legacy {
                        state.push_str(" · pm3 0.3 format, rewritten when the daemon loads it");
                    } else if let Some(f) = older {
                        let by = if f == 3 { "0.5" } else { "0.4" };
                        state.push_str(&format!(
                            " · format={f} (pm3 {by}), written as format=4 at the next save or apply"
                        ));
                    }
                    println!(
                        "{} {shown}  {}",
                        ui::paint(ui::ok_mark(), Color::Green),
                        ui::dim(format!("{} · {state}", cfg.exec_name.display()))
                    );
                }
            }
            Err(e) => {
                failed += 1;
                results.push(serde_json::json!({ "file": path, "ok": false, "error": e }));
                if !ui::json() {
                    println!("{} {shown}", ui::paint(ui::fail_mark(), Color::Red));
                    println!("    {}", ui::paint(&e, Color::Red));
                }
            }
        }
    }
    if ui::json() {
        println!(
            "{}",
            serde_json::json!({ "ok": failed == 0, "dir": dir, "files": results })
        );
    } else if files.is_empty() {
        println!(
            "{}",
            ui::dim(format!("no saved definitions in {}", dir.display()))
        );
    } else {
        let mut summary = format!("{} checked, {failed} invalid", files.len());
        if failed > 0 {
            summary.push_str(" · pm3 revive and pm3 apply change nothing while a file is invalid");
        }
        println!("{}", ui::dim(summary));
    }
    if failed > 0 {
        std::process::exit(1);
    }
    Ok(())
}

/// The `format=N` of the first `process` line, if any.
fn format_of(text: &str) -> Option<u32> {
    let line = text
        .lines()
        .map(str::trim_start)
        .find(|l| l.starts_with("process "))?;
    let rest = &line[line.find("format=")? + "format=".len()..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}
