//! `pm3 up` (also `pm3 apply`): reads and checks `infra.pm3.kdl` here (paths against the
//! file's directory, commands against this shell's PATH, env files), shows the
//! daemon's plan, then lets it make the processes match the file.

use crate::tcp_connector::{Result, batch, start};
use crate::ui::{self, Spinner};
use crate::utils::grid::{Cell, Column, Footer, Give, Grid};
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

/// A project file that passed every check.
pub struct Infra {
    /// Its canonical path.
    pub file: PathBuf,
    /// The project: with the file, the owner of its entities.
    pub project: String,
    pub processes: Vec<ProcessConfig>,
    /// The file in the current form, when it was written for pm3 0.5 to 0.6.1.
    pub rewrite: Option<String>,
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
            r.hint("run pm3 up where the file is, or name it: pm3 up path/to/infra.pm3.kdl")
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
            rewrite: parsed.older().then(|| parsed.render()),
            project: parsed.project,
            processes: parsed.processes,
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

/// Writes `text` over `file`, keeping the old one next to it as `.old`.
fn rewrite_file(file: &Path, text: &str) -> std::io::Result<PathBuf> {
    let mut old = file.as_os_str().to_owned();
    old.push(".old");
    let old = PathBuf::from(old);
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::copy(file, &old)?;
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, file)?;
    Ok(old)
}

/// `path` as seen from the infra file.
fn near(path: &Path, dir: &Path) -> String {
    path.strip_prefix(dir).unwrap_or(path).display().to_string()
}

fn env_names(change: &EnvChange) -> String {
    let mut parts = Vec::new();
    for (sign, names) in [
        ("+", &change.added),
        ("~", &change.changed),
        ("-", &change.removed),
    ] {
        parts.extend(names.iter().map(|n| format!("{sign}{n}")));
    }
    parts.join(" ")
}

/// One plan line: the sign, the process and what happens to it, with the
/// changed settings and variables on lines of their own.
fn plan_row(e: &PlanEntry, dir: &Path) -> Vec<Cell> {
    let id = e.id.map(|id| format!(" ({id})")).unwrap_or_default();
    let (sign, color) = match e.change {
        PlanChange::Create => ("+", Color::Green),
        PlanChange::Update => ("~", Color::Yellow),
        PlanChange::Unchanged => ("=", Color::DarkGrey),
        PlanChange::Remove => ("-", Color::Red),
        PlanChange::Orphan => ("?", Color::Yellow),
    };
    let mut facts = vec![match (e.change, e.restart) {
        (PlanChange::Create, true) => "new".to_string(),
        // A job is not started by pm3 up: it runs on its schedule.
        (PlanChange::Create, false) if e.kind == pm3_common::config::Kind::Job => {
            if e.note.as_deref().is_some_and(|n| n.contains("on up")) {
                "new".into()
            } else {
                "new, runs on its schedule".into()
            }
        }
        (PlanChange::Create, false) => "new, not started (active #false)".into(),
        (PlanChange::Update, true) if e.kind == pm3_common::config::Kind::Cluster => {
            "changed, restarts one instance at a time".into()
        }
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
    let mut change = facts.join(&format!(" {} ", ui::glyphs().dot));
    if e.change == PlanChange::Update {
        let width = e
            .settings
            .iter()
            .map(|c| c.setting.len())
            .chain([if env_names(&e.env).is_empty() { 0 } else { 9 }])
            .max()
            .unwrap_or(0);
        let arrow = ui::glyphs().arrow;
        for c in &e.settings {
            let none = |v: &str| {
                if v.is_empty() {
                    "(empty)".to_string()
                } else {
                    v.to_string()
                }
            };
            change.push_str(&format!(
                "\n  {:<width$}  {} {arrow} {}",
                c.setting,
                none(&c.from),
                none(&c.to)
            ));
        }
        let env = env_names(&e.env);
        if !env.is_empty() {
            change.push_str(&format!("\n  {:<width$}  {env}", "variables"));
        }
    }
    let change = Cell::new(change);
    let kind = match e.kind {
        pm3_common::config::Kind::Process => String::new(),
        k => format!(" {k}"),
    };
    vec![
        Cell::new(sign).color(color),
        Cell::new(format!("{}{id}{kind}", e.name)).bold(),
        if e.change == PlanChange::Unchanged {
            change.color(Color::DarkGrey)
        } else {
            change
        },
    ]
}

pub(crate) fn render_plan(plan: &[PlanEntry], infra: &Infra, env: Option<&str>) -> String {
    render_plan_in(plan, infra, env, ui::width())
}

pub(crate) fn render_plan_in(
    plan: &[PlanEntry],
    infra: &Infra,
    env: Option<&str>,
    width: usize,
) -> String {
    let dir = infra.file.parent().unwrap_or(&infra.file);
    let mut out = format!(
        "{} {}",
        ui::bold(format!("project {}", infra.project)),
        ui::dim(infra.file.display().to_string())
    );
    if let Some(env) = env {
        out.push_str(&ui::dim(format!(" {} --env {env}", ui::glyphs().dot)));
    }
    out.push('\n');
    let mut grid = Grid::new(vec![
        Column::left(" "),
        Column::left("NAME").give(Give::Cut),
        Column::left("CHANGE").give(Give::Wrap),
    ]);
    for e in plan {
        grid.row(plan_row(e, dir));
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
    grid.footer(Footer::new(&[(
        format!("plan: {}", parts.join(", ")),
        Some(Color::DarkGrey),
    )]));
    out.push_str(grid.render(width).trim_end());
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
        project: infra.project.clone(),
        infra_file: infra.file.clone(),
        processes: infra.processes.clone(),
        prune: opts.prune,
        adopt: opts.adopt,
        restart: opts.restart,
        dry_run,
    };

    if infra.rewrite.is_some() && !ui::json() {
        println!(
            "{} {} is written for pm3 0.5 to 0.6.1; {}",
            ui::paint(ui::warn_mark(), Color::Yellow),
            opts.file.display(),
            if opts.dry_run {
                "pm3 up rewrites it in the current form"
            } else {
                "once it is up, it is rewritten in the current form (the old one is kept as .old)"
            }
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
    if ok && let Some(text) = &infra.rewrite {
        match rewrite_file(&infra.file, text) {
            Ok(old) => {
                if !ui::json() {
                    println!(
                        "rewrote {} in the current form; the old one is {}",
                        opts.file.display(),
                        old.display()
                    );
                }
            }
            Err(e) => eprintln!(
                "{} could not rewrite {}: {e}; it still works as it is",
                ui::paint(ui::warn_mark(), Color::Yellow),
                opts.file.display()
            ),
        }
    }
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
            ui::paint(ui::ok_mark(), Color::Green)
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
            kind: Default::default(),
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
            project: "shop".into(),
            processes: vec![],
            rewrite: None,
        };
        let text = ui::with_look(false, &ui::UNICODE, || {
            render_plan_in(&plan, &infra, Some("production"), 80)
        });
        assert_eq!(
            text,
            "\
project shop /srv/shop/infra.pm3.kdl · --env production
┌───┬────────────┬─────────────────────────────────────────────────────┐
│   │ NAME       │ CHANGE                                              │
├───┼────────────┼─────────────────────────────────────────────────────┤
│ + │ api        │ new · env .env.production (PORT)                    │
│ ~ │ worker (3) │ changed, restarts                                   │
│   │            │   args       (empty) → \"-v\"                         │
│   │            │   variables  -OLD                                   │
│ = │ web (4)    │ unchanged                                           │
│ ? │ gone (5)   │ not in the file any more: kept (--prune deletes it) │
├───┴────────────┴─────────────────────────────────────────────────────┤
│ plan: 1 new, 1 changed, 1 unchanged                                  │
└──────────────────────────────────────────────────────────────────────┘",
            "\n{text}"
        );
        // Narrow: the change text wraps inside the frame.
        let narrow = ui::with_look(false, &ui::UNICODE, || {
            render_plan_in(&plan, &infra, None, 50)
        });
        assert!(
            narrow
                .lines()
                .skip(1)
                .all(|l| unicode_width::UnicodeWidthStr::width(l) <= 50),
            "{narrow}"
        );
        assert!(
            narrow.contains("│   │            │ kept (--prune deletes it)     │"),
            "{narrow}"
        );
    }
}
