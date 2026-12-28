//! `pm3 apply`: reads and checks `infra.pm3.kdl` here (paths against the
//! file's directory, commands against this shell's PATH, env files), shows the
//! daemon's plan, then lets it make the processes match the file.

use crate::tcp_connector::{Result, batch, start};
use crate::ui::{self, Spinner};
use crate::utils::start_helpers::search_in_path;
use crossterm::style::Color;
use pm3_common::config::ProcessConfig;
use pm3_common::infra;
use pm3_common::protocol::{
    ApplyReply, ApplyRequest, Command, EnvChange, ErrorReport, PlanChange, PlanEntry,
};
use std::path::{Path, PathBuf};

pub struct ApplyOptions {
    pub file: PathBuf,
    pub env: Option<String>,
    pub prune: bool,
    pub adopt: bool,
    pub restart: bool,
    pub dry_run: bool,
    pub wait: bool,
    /// Show the plan before applying (`pm3 init` has shown it already).
    pub show_plan: bool,
}

/// An infra file that passed every check.
pub struct Infra {
    /// Its canonical path, which is also the owner of its processes.
    pub file: PathBuf,
    pub processes: Vec<ProcessConfig>,
    /// Processes written in an older format.
    pub outdated: Vec<String>,
}

/// Absolute, symlinks resolved, without Windows' `\\?\` prefix.
pub fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    let path = std::fs::canonicalize(path)?;
    if cfg!(windows)
        && let Some(plain) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\"))
        && !plain.starts_with("UNC\\")
    {
        return Ok(PathBuf::from(plain));
    }
    Ok(path)
}

/// Reads `file` and checks all of it, or reports every problem at once.
pub fn read(file: &Path, env: Option<&str>) -> Result<Infra> {
    let cannot = |e: std::io::Error| {
        let r = ErrorReport::new(format!("cannot read {}", file.display())).detail("cause", &e);
        if e.kind() == std::io::ErrorKind::NotFound {
            r.hint("run pm3 apply where the file is, or name it: pm3 apply path/to/infra.pm3.kdl")
                .hint("write one from what runs now: pm3 export  (from PM2: pm3 import --to infra.pm3.kdl)")
        } else {
            r
        }
    };
    if let Some(env) = env {
        infra::validate_env_name(env).map_err(ErrorReport::new)?;
    }
    let path = canonical(file).map_err(cannot)?;
    if path.to_str().is_none() {
        // It is stored in KDL, which is text.
        return Err(ErrorReport::new("the infra file's path is not valid UTF-8")
            .detail("path", path.display()));
    }
    let text = std::fs::read_to_string(&path).map_err(cannot)?;
    let current = std::env::current_dir().unwrap_or_default();
    let which = |command: &str| search_in_path(command).map(|p| current.join(p));
    let source = infra::Source {
        file: &path,
        env,
        which: &which,
    };
    match infra::parse(&text, &source) {
        Ok(parsed) => Ok(Infra {
            file: path,
            processes: parsed.processes,
            outdated: parsed.outdated,
        }),
        Err(problems) => {
            let mut report = ErrorReport::new(format!(
                "{} is not valid ({} problem{}); nothing was changed",
                file.display(),
                problems.len(),
                if problems.len() == 1 { "" } else { "s" }
            ));
            for p in problems {
                report = report.detail(format!("line {}", p.line), p.message);
            }
            Err(report)
        }
    }
}

/// `path` as seen from the infra file.
fn near(path: &Path, dir: &Path) -> String {
    path.strip_prefix(dir).unwrap_or(path).display().to_string()
}

fn env_names(change: &EnvChange) -> String {
    let mut parts = Vec::new();
    for (sign, names, color) in [
        ("+", &change.added, Color::Green),
        ("~", &change.changed, Color::Yellow),
        ("-", &change.removed, Color::Red),
    ] {
        parts.extend(names.iter().map(|n| ui::paint(format!("{sign}{n}"), color)));
    }
    parts.join(" ")
}

fn render_entry(e: &PlanEntry, dir: &Path, width: usize) -> String {
    let id = e.id.map(|id| format!(" ({id})")).unwrap_or_default();
    let label = format!("{:<width$}", format!("{}{id}", e.name));
    let (sign, color) = match e.change {
        PlanChange::Create => ("+", Color::Green),
        PlanChange::Update => ("~", Color::Yellow),
        PlanChange::Unchanged => ("=", Color::DarkGrey),
        PlanChange::Remove => ("-", Color::Red),
        PlanChange::Orphan => ("?", Color::Yellow),
    };
    let mut facts = vec![match (e.change, e.restart) {
        (PlanChange::Create, true) => "new".to_string(),
        (PlanChange::Create, false) => "new, not started (active #false)".into(),
        (PlanChange::Update, true) => "changed, restarts".into(),
        (PlanChange::Update, false) => "changed, no restart".into(),
        (PlanChange::Unchanged, _) => "unchanged".into(),
        (PlanChange::Remove, _) => "not in the file any more: deleted".into(),
        (PlanChange::Orphan, _) => "not in the file any more: kept (--prune deletes it)".into(),
    }];
    facts.extend(e.note.clone());
    if let Some(file) = &e.env_file {
        let mut env = format!("env {}", near(file, dir));
        if e.change == PlanChange::Create && !e.env_keys.is_empty() {
            env.push_str(&format!(" ({})", e.env_keys.join(", ")));
        }
        facts.push(env);
    }
    let mut out = format!(
        "  {} {}  {}",
        ui::paint(sign, color),
        ui::bold(label),
        ui::dim(facts.join(" · "))
    );
    let env = env_names(&e.env);
    if e.change == PlanChange::Update {
        for c in &e.settings {
            let none = |v: &str| {
                if v.is_empty() {
                    "(empty)".to_string()
                } else {
                    v.to_string()
                }
            };
            out.push_str(&format!(
                "\n      {}  {} → {}",
                ui::dim(format!("{:<15}", c.setting)),
                none(&c.from),
                none(&c.to)
            ));
        }
        if !env.is_empty() {
            out.push_str(&format!(
                "\n      {}  {env}",
                ui::dim(format!("{:<15}", "variables"))
            ));
        }
    }
    out
}

pub(crate) fn render_plan(plan: &[PlanEntry], infra: &Infra, env: Option<&str>) -> String {
    let dir = infra.file.parent().unwrap_or(&infra.file);
    let mut out = ui::bold(infra.file.display().to_string());
    if let Some(env) = env {
        out.push_str(&ui::dim(format!(" · --env {env}")));
    }
    out.push('\n');
    let width = plan
        .iter()
        .map(|e| e.name.len() + e.id.map_or(0, |id| id.to_string().len() + 3))
        .max()
        .unwrap_or(0);
    for e in plan {
        out.push_str(&render_entry(e, dir, width));
        out.push('\n');
    }
    let count = |change| plan.iter().filter(|e| e.change == change).count();
    let mut parts = vec![
        format!("{} new", count(PlanChange::Create)),
        format!("{} changed", count(PlanChange::Update)),
        format!("{} unchanged", count(PlanChange::Unchanged)),
    ];
    if count(PlanChange::Remove) > 0 {
        parts.push(format!("{} deleted", count(PlanChange::Remove)));
    }
    out.push_str(&ui::dim(format!("plan: {}", parts.join(", "))));
    out
}

fn request(req: ApplyRequest, waiting: &str) -> Result<ApplyReply> {
    let reply = {
        let _spin = Spinner::start(waiting);
        super::send_command(Command::Apply(req)).map_err(|e| {
            if e.details.iter().any(|(_, v)| v.contains("unknown variant")) {
                ErrorReport::new("the running daemon is older than pm3 0.5 and does not know apply")
                    .hint(format!(
                        "restart it: sudo systemctl restart pm3-{}",
                        super::user_name()
                    ))
            } else {
                e
            }
        })?
    };
    serde_json::from_str(&reply)
        .map_err(|e| ErrorReport::new("unexpected reply from the daemon").detail("cause", e))
}

pub fn run(opts: ApplyOptions) -> Result<()> {
    let infra = read(&opts.file, opts.env.as_deref())?;
    let env = opts.env.as_deref();
    let make = |dry_run| ApplyRequest {
        infra_file: infra.file.clone(),
        processes: infra.processes.clone(),
        prune: opts.prune,
        adopt: opts.adopt,
        restart: opts.restart,
        dry_run,
    };

    if !infra.outdated.is_empty() && !ui::json() {
        println!(
            "{} {} in the pm3 0.5 format (format=3): read with the new settings off.\n  After this apply, write the file anew with every setting: pm3 export {} --only {} --force",
            ui::paint(ui::WARN, Color::Yellow),
            infra.outdated.join(", "),
            opts.file.display(),
            infra
                .processes
                .iter()
                .map(|c| c.proc_name.as_str())
                .collect::<Vec<_>>()
                .join(",")
        );
    }
    // People see the plan before anything stops; a script gets both at the end.
    let mut shown = None;
    if opts.dry_run || (!ui::json() && opts.show_plan) {
        let plan = request(make(true), "comparing")?.plan;
        if !ui::json() {
            println!("{}", render_plan(&plan, &infra, env));
        }
        shown = Some(plan);
    }
    if opts.dry_run {
        if ui::json() {
            println!(
                "{}",
                serde_json::json!({ "ok": true, "infra_file": infra.file, "env": env, "dry_run": true, "plan": shown })
            );
        } else {
            println!("{}", ui::dim("dry run: nothing was changed"));
        }
        return Ok(());
    }

    let ApplyReply { plan, applied } = request(make(false), "applying")?;
    let mut applied = applied.ok_or_else(|| {
        ErrorReport::new("unexpected reply from the daemon").detail("cause", "no results")
    })?;
    if shown.is_some_and(|s| s != plan) {
        println!("\nthe processes changed meanwhile; this is what was applied:");
        println!("{}", render_plan(&plan, &infra, env));
    }
    if opts.wait {
        let started: Vec<String> = plan
            .iter()
            .filter(|e| e.restart)
            .map(|e| e.name.clone())
            .filter(|n| {
                applied
                    .results
                    .iter()
                    .any(|o| o.ok() && o.name.as_ref() == Some(n))
            })
            .collect();
        for (name, report) in start::watch_first_second_of(&started, true) {
            if let Some(o) = applied
                .results
                .iter_mut()
                .find(|o| o.name.as_ref() == Some(&name))
            {
                o.error = Some(report);
            }
        }
    }
    let ok = applied.results.iter().all(|o| o.ok());
    if ui::json() {
        println!(
            "{}",
            serde_json::json!({
                "ok": ok, "infra_file": infra.file, "env": env, "dry_run": false,
                "plan": plan, "action": applied.action, "results": applied.results,
            })
        );
    } else if applied.results.is_empty() {
        println!(
            "{} nothing to do: the processes already match the file",
            ui::paint(ui::OK, Color::Green)
        );
    } else {
        println!("\n{}", batch::render(&applied));
        println!(
            "{}",
            ui::dim("saved to ~/.pm3/configs; they start at boot with pm3")
        );
    }
    if !ok {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pm3_common::protocol::SettingChange;

    #[test]
    fn plans_show_settings_and_variable_names() {
        let entry = |name: &str, id, change, restart| PlanEntry {
            name: name.into(),
            id,
            change,
            restart,
            settings: vec![],
            env: EnvChange::default(),
            env_file: None,
            env_keys: vec![],
            note: None,
        };
        let mut new = entry("api", None, PlanChange::Create, true);
        new.env_file = Some("/srv/shop/.env.production".into());
        new.env_keys = vec!["PORT".into()];
        let mut changed = entry("worker", Some(3), PlanChange::Update, true);
        changed.settings = vec![SettingChange {
            setting: "args".into(),
            from: "".into(),
            to: "\"-v\"".into(),
        }];
        changed.env.removed = vec!["OLD".into()];
        let plan = [
            new,
            changed,
            entry("web", Some(4), PlanChange::Unchanged, false),
            entry("gone", Some(5), PlanChange::Orphan, false),
        ];
        let infra = Infra {
            file: "/srv/shop/infra.pm3.kdl".into(),
            processes: vec![],
            outdated: vec![],
        };
        let text = render_plan(&plan, &infra, Some("production"));
        for want in [
            "/srv/shop/infra.pm3.kdl · --env production",
            "  + api         new · env .env.production (PORT)",
            "  ~ worker (3)  changed, restarts",
            "      args             (empty) → \"-v\"",
            "      variables        -OLD",
            "  = web (4)     unchanged",
            "  ? gone (5)    not in the file any more: kept",
            "plan: 1 new, 1 changed, 1 unchanged",
        ] {
            assert!(text.contains(want), "{want:?} in\n{text}");
        }
    }
}
