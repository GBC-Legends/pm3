//! `pm3 down`, `pm3 scale`, `pm3 reload` and `pm3 job`.

use crate::tcp_connector::{Result, apply, batch, send_command};
use crate::ui;
use pm3_common::protocol::{Command, ErrorReport, JobAction};
use std::path::PathBuf;

pub fn reload(targets: Vec<String>) -> Result<()> {
    if targets.is_empty() {
        return Err(ErrorReport::new("reload needs a process")
            .detail("usage", "pm3 reload NAME|ID|@PROJECT ... | all")
            .hint("see the names with: pm3 ls"));
    }
    let reply = batch::request(Command::Reload { targets }, "reloading one at a time")?;
    batch::finish(&reply);
    Ok(())
}

pub fn scale(target: String, count: String) -> Result<()> {
    let reply = batch::request(
        Command::Scale {
            target: target.clone(),
            count: count.clone(),
        },
        &format!("scaling {target} to {count}"),
    )?;
    batch::finish(&reply);
    Ok(())
}

/// The project named, or the one of the project file.
fn project_name(project: Option<String>, file: Option<PathBuf>) -> Result<String> {
    if let Some(p) = project {
        return Ok(p.trim_start_matches('@').to_string());
    }
    let file = file.unwrap_or_else(|| PathBuf::from(pm3_common::infra::FILE_NAME));
    apply::read(&file, None)
        .map(|infra| infra.project)
        .map_err(|e| e.hint("or name the project: pm3 down NAME (pm3 ls --projects lists them)"))
}

pub fn down(project: Option<String>, file: Option<PathBuf>, delete: bool) -> Result<()> {
    let project = project_name(project, file)?;
    let reply = batch::request(
        Command::Down {
            project: project.clone(),
            delete,
        },
        &format!("bringing {project} down"),
    )?;
    batch::finish(&reply);
    Ok(())
}

pub fn job(action: JobAction, target: String) -> Result<()> {
    let reply = send_command(Command::Job { action, target })?;
    if ui::json() {
        println!("{reply}");
        return Ok(());
    }
    super::jobs::render(action, &reply)
}
