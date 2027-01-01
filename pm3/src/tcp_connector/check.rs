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
                    // What is allowed but worth knowing: a database open to
                    // the network without TLS, or without access control.
                    let warnings: Vec<String> = infra
                        .processes
                        .iter()
                        .filter_map(|c| c.database.as_ref().map(|d| (c, d)))
                        .flat_map(|(c, d)| {
                            d.warnings()
                                .into_iter()
                                .map(move |w| format!("{}: {w}", c.proc_name))
                        })
                        .collect();
                    results.push(serde_json::json!({
                        "file": path, "ok": true, "project": infra.project, "entities": names, "older": older,
                        "warnings": warnings,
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
                        for w in &warnings {
                            println!("    {}", ui::paint(format!("! {w}"), Color::Yellow));
                        }
                    }
                }
                Err(e) => {
                    failed += 1;
                    results.push(serde_json::json!({
                        "file": path, "ok": false, "error": e, "problems": problems(&e),
                    }));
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

/// Each problem of a project file for tools: `{line, code, text, hint,
/// fix}`, where `fix` is a replacement on that line when pm3 knows one.
fn problems(e: &ErrorReport) -> Vec<serde_json::Value> {
    let lines: Vec<(Option<usize>, &str)> = e
        .details
        .iter()
        .filter_map(|(k, v)| {
            let n = k.strip_prefix("line ")?.parse().ok()?;
            Some((Some(n), v.as_str()))
        })
        .collect();
    let lines = if lines.is_empty() {
        vec![(None, e.message.as_str())]
    } else {
        lines
    };
    lines
        .into_iter()
        .map(|(line, text)| {
            // `...; it takes: a, b` or `...; a process takes: a, b`.
            let (text, takes) = match text.find(" takes: ") {
                Some(i) => match text[..i].rfind("; ") {
                    Some(j) => (&text[..j], Some(&text[i + " takes: ".len()..])),
                    None => (text, None),
                },
                None => (text, None),
            };
            let quoted = |after: &str| -> Option<String> {
                let rest = text.split(after).nth(1)?;
                let rest = rest.strip_prefix('\'')?;
                Some(rest.split('\'').next()?.to_string())
            };
            let code = if text.starts_with("unknown setting") {
                "unknown-setting"
            } else if text.contains("is given twice") {
                "duplicate"
            } else if text.contains("does not exist") || text.contains("not found") {
                "missing"
            } else if text.starts_with("Unexpected") || text.contains("expected") {
                "syntax"
            } else {
                "invalid"
            };
            let fix = match (quoted("unknown setting "), quoted("did you mean ")) {
                (Some(from), Some(to)) => {
                    serde_json::json!({ "line": line, "replace": from, "with": to })
                }
                _ => serde_json::Value::Null,
            };
            let hint = takes
                .map(|t| format!("it takes: {t}"))
                .or_else(|| e.hints.first().cloned());
            serde_json::json!({
                "line": line, "code": code, "text": text, "hint": hint, "fix": fix,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn problems_carry_a_fix() {
        let e = ErrorReport::new("infra.pm3.kdl is not valid (1 problem)").detail(
            "line 9",
            "unknown setting 'shedule' in backup (did you mean 'schedule'?); it takes: schedule, timezone",
        );
        let p = problems(&e);
        assert_eq!(p[0]["line"], 9);
        assert_eq!(p[0]["code"], "unknown-setting");
        assert_eq!(p[0]["fix"]["replace"], "shedule");
        assert_eq!(p[0]["fix"]["with"], "schedule");
        assert_eq!(p[0]["hint"], "it takes: schedule, timezone");
    }
}
