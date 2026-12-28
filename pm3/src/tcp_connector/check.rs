//! `pm3 check`: reads the saved definitions the way `pm3 revive` will, here,
//! without the daemon, and says what is wrong in each file. Also takes
//! `infra.pm3.kdl` files, read the way `pm3 up` will; `--effective` prints
//! them with every setting, defaults included.

use crate::tcp_connector::{Result, apply};
use crate::ui;
use crate::utils::pm3_safe_dir::pm3_home_dir_safe;
use crossterm::style::Color;
use pm3_common::kdl_config;
use pm3_common::protocol::ErrorReport;
use std::collections::HashMap;
use std::path::PathBuf;

pub fn run(files: Vec<PathBuf>, effective: bool) -> Result<()> {
    if effective {
        return print_effective(files);
    }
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
            failed += 1;
            let e = "a definition of pm3 0.1 or 0.2, which this pm3 no longer reads; update through pm3 0.6.1 first, or start the process again";
            results.push(serde_json::json!({ "file": path, "ok": false, "error": e }));
            if !ui::json() {
                println!("{} {shown}", ui::paint(ui::fail_mark(), Color::Red));
                println!("    {}", ui::paint(e, Color::Red));
            }
            continue;
        }
        if shown.ends_with(".pm3.kdl") && path.parent() != Some(dir.as_path()) {
            // A project's infra file, as `pm3 up` reads it.
            match apply::read(path, None) {
                Ok(infra) => {
                    let names: Vec<&str> = infra
                        .processes
                        .iter()
                        .map(|c| c.proc_name.as_str())
                        .collect();
                    let older = infra.rewrite.is_some();
                    results.push(serde_json::json!({
                        "file": path, "ok": true, "project": infra.project, "entities": names, "older": older,
                    }));
                    if !ui::json() {
                        let mut note = format!("project {} · {}", infra.project, names.join(", "));
                        if older {
                            note.push_str(" · written for pm3 0.5 to 0.6.1; pm3 up rewrites it");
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
        let parsed = text
            .and_then(|t| {
                kdl_config::read_versioned(&t, stem).map(|(cfg, reader, rewrite)| {
                    // The newest reader also takes the names of 0.3 to 0.6.1.
                    let reader = match reader {
                        kdl_config::Reader::Current if pm3_common::format::old_spellings(&t) => {
                            kdl_config::Reader::Older
                        }
                        other => other,
                    };
                    (cfg, reader, rewrite)
                })
            })
            .and_then(|(cfg, reader, rewrite)| {
                let legacy = rewrite.then_some(reader);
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
                    match legacy {
                        Some(kdl_config::Reader::Older) => state.push_str(
                            " · written by an older pm3; rewritten when the daemon loads it",
                        ),
                        Some(kdl_config::Reader::Current) => state.push_str(
                            " · edited by hand; written in full when the daemon loads it (comments go)",
                        ),
                        None => {}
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
            summary.push_str(" · pm3 revive and pm3 up change nothing while a file is invalid");
        }
        println!("{}", ui::dim(summary));
    }
    if failed > 0 {
        std::process::exit(1);
    }
    Ok(())
}

/// Prints each project file with every setting as pm3 will use it: paths
/// resolved, defaults written out. Variables are named by their env file only.
fn print_effective(files: Vec<PathBuf>) -> Result<()> {
    let files = if files.is_empty() {
        vec![PathBuf::from(pm3_common::infra::FILE_NAME)]
    } else {
        files
    };
    let mut out = Vec::new();
    for file in &files {
        let infra = apply::read(file, None)?;
        if ui::json() {
            out.push(serde_json::json!({
                "file": infra.file, "project": infra.project,
                "entities": infra.processes.iter().map(|c| {
                    let mut c = c.clone();
                    c.env.clear();
                    c
                }).collect::<Vec<_>>(),
            }));
        } else {
            if files.len() > 1 {
                println!("{}", ui::dim(format!("// {}", infra.file.display())));
            }
            print!(
                "{}",
                pm3_common::infra::render_with(Some(&infra.project), None, &infra.processes, true)
            );
        }
    }
    if ui::json() {
        println!("{}", serde_json::json!({ "ok": true, "files": out }));
    }
    Ok(())
}
