//! The `pm3 ls` tree: project → process / job / cluster → instances.
//!
//! ```text
//! ┌─────┬────────────────┬─────────┬───────────────┬─────┬───────┬─────────┬─────────┬───────────┬───────┐
//! │ ID  │ NAME           │ TYPE    │ STATUS        │ RST │   CPU │     MEM │ UPTIME  │ PORT      │   PID │
//! ├─────┴────────────────┴─────────┴───────────────┴─────┴───────┴─────────┴─────────┴───────────┴───────┤
//! │ shop  /srv/shop/infra.pm3.kdl                       5/5 up · 1 job   CPU 18.4%  MEM 412.0 MB │
//! ├─────┬────────────────┬─────────┬───────────────┬─────┬───────┬─────────┬─────────┬───────────┬───────┤
//! │ 1   │ ├─ api         │ process │ ● running     │   0 │  3.1% │ 88.2 MB │ 2d 4h   │           │ 31204 │
//! │ 2   │ ├─ web         │ cluster │ ● 4/4 running │   2 │ 14.9% │ 310 MB  │ 2d 4h   │ 3000-3003 │       │
//! │ 2:0 │ │  ├─ web:0    │         │ ● running     │   0 │  3.8% │ 77.9 MB │ 2d 4h   │ 3000      │ 31210 │
//! ...
//! ```
//!
//! Projects of two or more entities by name, each under its header, with
//! entities in the daemon's order and instances by k. Then, after a rule,
//! one plain row per entity of a one-entity project or without a project,
//! by name: no header and no branch for a single entity. Narrow terminals lose PID, PORT, RST and TYPE: the
//! type and the port go after the name. The glyphs are those of
//! [`ui::glyphs`], so the same tree reads in Consolas, PuTTY and ASCII.

use crate::models::process::{Kind, PmProcessStatusInfo, ProcessStatus};
use crate::ui;
use crate::utils::grid::{Cell, Column, Footer, Give, Grid, Part};
use crate::utils::table::{status_symbol, status_word};
use crossterm::style::Color;

type Info = PmProcessStatusInfo;

/// One process, job or cluster with its copies (instances by k).
pub struct Entity<'a> {
    pub copies: Vec<&'a Info>,
}

impl<'a> Entity<'a> {
    pub fn head(&self) -> &'a Info {
        self.copies[0]
    }
    fn running(&self) -> impl Iterator<Item = &&'a Info> {
        self.copies
            .iter()
            .filter(|c| c.status == ProcessStatus::Running)
    }
    fn cpu(&self) -> f64 {
        // From +0.0: an empty `sum` of f64 is -0.0, printed as "-0.0%".
        self.running()
            .filter_map(|c| c.cpu)
            .map(f64::from)
            .fold(0.0, |a, b| a + b)
    }
    fn mem(&self) -> u64 {
        self.running().filter_map(|c| c.mem).sum()
    }
}

pub struct Project<'a> {
    /// `None`: the entities without a project.
    pub name: Option<String>,
    pub file: Option<String>,
    pub entities: Vec<Entity<'a>>,
}

impl Project<'_> {
    fn copies(&self) -> impl Iterator<Item = &&Info> {
        self.entities
            .iter()
            .filter(|e| e.head().kind != Kind::Job)
            .flat_map(|e| e.copies.iter())
    }
    fn up(&self) -> (usize, usize) {
        let all: Vec<_> = self.copies().collect();
        let up = all.iter().filter(|c| c.status.is_up()).count();
        (up, all.len())
    }
    fn jobs(&self) -> usize {
        self.entities
            .iter()
            .filter(|e| e.head().kind == Kind::Job)
            .count()
    }
    fn cpu(&self) -> f64 {
        self.entities
            .iter()
            .map(Entity::cpu)
            .fold(0.0, |a, b| a + b)
    }
    fn mem(&self) -> u64 {
        self.entities.iter().map(Entity::mem).sum()
    }
    fn failed(&self) -> bool {
        self.entities
            .iter()
            .flat_map(|e| e.copies.iter())
            .any(|c| failed(c))
    }
}

fn failed(c: &Info) -> bool {
    match c.status {
        ProcessStatus::Errored => true,
        ProcessStatus::Exited => c.exit_code != Some(0),
        _ => c.health.as_deref() == Some("unhealthy") || c.job_last.as_deref() == Some("failed"),
    }
}

/// Groups the daemon's list: projects by name, then those without one.
pub fn group(list: &[Info]) -> Vec<Project<'_>> {
    let mut projects: Vec<Project> = Vec::new();
    for info in list {
        let project = match projects.iter_mut().find(|p| p.name == info.project) {
            Some(p) => p,
            None => {
                projects.push(Project {
                    name: info.project.clone(),
                    file: info.file.clone(),
                    entities: Vec::new(),
                });
                projects.last_mut().expect("just pushed")
            }
        };
        match project.entities.iter_mut().find(|e| e.head().id == info.id) {
            Some(e) => e.copies.push(info),
            None => project.entities.push(Entity { copies: vec![info] }),
        }
    }
    for p in &mut projects {
        for e in &mut p.entities {
            e.copies.sort_by_key(|c| c.instance);
        }
    }
    projects.sort_by(|a, b| match (&a.name, &b.name) {
        (Some(a), Some(b)) => a.cmp(b),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    projects
}

/// The branches: (middle, last, continuation, nothing).
fn branches() -> (&'static str, &'static str, &'static str) {
    if ui::glyphs().frame[0] == "+" {
        ("|- ", "`- ", "|  ")
    } else {
        ("├─ ", "└─ ", "│  ")
    }
}

/// HH:MM, local time.
fn clock(unix: u64) -> String {
    let c = pm3_common::time::local(unix as i64);
    format!("{:02}:{:02}", c.hour, c.minute)
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The status of one copy: health wins over "running".
fn copy_status(c: &Info) -> (String, Color) {
    let g = ui::glyphs();
    if c.status == ProcessStatus::Running {
        match c.health.as_deref() {
            Some("healthy") => return (format!("{} healthy", g.running), Color::Green),
            Some("unhealthy") => return (format!("{} unhealthy", g.errored), Color::Red),
            Some("starting") => return (format!("{} starting", g.restarting), Color::Magenta),
            _ => {}
        }
    }
    if !c.active && c.status == ProcessStatus::Stopped {
        return (format!("{} stopped", g.stopped), Color::DarkGrey);
    }
    let (sym, word, color) = status_symbol(c);
    // A failed exit reads as a failure, not as a stop.
    let sym = if failed(c) { g.errored } else { sym };
    (format!("{sym} {word}"), color)
}

fn job_status(c: &Info) -> (String, Color) {
    let g = ui::glyphs();
    match (c.job_last.as_deref(), c.job_at) {
        (Some("running"), _) => (format!("{} running", g.restarting), Color::Magenta),
        (Some("ok"), Some(at)) => (format!("{} ok {}", g.ok, clock(at)), Color::Green),
        (Some("failed"), Some(at)) => (format!("{} failed {}", g.fail, clock(at)), Color::Red),
        _ if c.status == ProcessStatus::Running => {
            (format!("{} running", g.restarting), Color::Magenta)
        }
        _ => (format!("{} never", g.stopped), Color::DarkGrey),
    }
}

/// `N/M running` (or healthy) for a cluster; `*` when `pm3 scale` changed
/// the number its file says.
fn cluster_status(e: &Entity) -> (String, Color) {
    let g = ui::glyphs();
    let total = (e.head().instances as usize).max(e.copies.len());
    let checked = e.copies.iter().any(|c| c.health.is_some());
    let good = if checked {
        e.copies
            .iter()
            .filter(|c| {
                c.status == ProcessStatus::Running && c.health.as_deref() == Some("healthy")
            })
            .count()
    } else {
        e.running().count()
    };
    let word = if checked { "healthy" } else { "running" };
    let (sym, color) = if good == total {
        (g.running, Color::Green)
    } else if good > 0 {
        (g.restarting, Color::Yellow)
    } else if e.copies.iter().any(|c| failed(c)) {
        (g.errored, Color::Red)
    } else {
        (g.stopped, Color::DarkGrey)
    };
    // Scaled away from the file: against what the file asks for, `6/4*`.
    let shown = match e.head().declared {
        Some(d) => format!("{d}*"),
        None => total.to_string(),
    };
    (format!("{sym} {good}/{shown} {word}"), color)
}

fn dash() -> Cell {
    Cell::new("-").color(Color::DarkGrey)
}

fn cpu_cell(cpu: Option<f64>) -> Cell {
    match cpu {
        Some(c) => Cell::new(format!("{c:.1}%")).color(ui::load_color(c, 50.0, 85.0)),
        None => dash(),
    }
}

fn mem_cell(mem: Option<u64>) -> Cell {
    match mem {
        Some(m) => Cell::new(ui::fmt_bytes(m)).color(ui::load_color(
            m as f64,
            512.0 * 1048576.0,
            2048.0 * 1048576.0,
        )),
        None => dash(),
    }
}

fn rst_cell(n: u32) -> Cell {
    Cell::new(n.to_string()).color(if n > 0 {
        Color::Yellow
    } else {
        Color::DarkGrey
    })
}

/// What a row shows, before it is laid out wide or narrow.
struct Line {
    id: String,
    /// Tree branches before the name.
    prefix: String,
    name: String,
    /// After the name when the TYPE and PORT columns are gone.
    note: String,
    kind: String,
    status: (String, Color),
    rst: Option<u32>,
    cpu: Option<f64>,
    mem: Option<u64>,
    uptime: Option<String>,
    port: String,
    pid: Option<String>,
    bold: bool,
}

impl Line {
    fn cells(&self, wide: bool) -> Vec<Cell> {
        let mut name = format!("{}{}", self.prefix, self.name);
        if !wide && !self.note.is_empty() {
            name.push_str("  ");
            name.push_str(&self.note);
        }
        let mut name = Cell::new(name);
        if self.bold {
            name = name.bold();
        }
        let uptime = match &self.uptime {
            Some(u) => Cell::new(u),
            None => dash(),
        };
        let mut row = vec![Cell::new(&self.id).color(Color::DarkGrey), name];
        if wide {
            row.push(Cell::new(&self.kind).color(Color::DarkGrey));
        }
        row.push(Cell::new(&self.status.0).color(self.status.1));
        if wide {
            row.push(match self.rst {
                Some(n) => rst_cell(n),
                None => Cell::new(""),
            });
        }
        row.push(cpu_cell(self.cpu));
        row.push(mem_cell(self.mem));
        row.push(uptime);
        if wide {
            row.push(Cell::new(&self.port));
            row.push(match &self.pid {
                Some(p) => Cell::new(p),
                None => Cell::new(""),
            });
        }
        row
    }
}

fn copy_line(c: &Info, prefix: String, instance: bool) -> Line {
    let live = c.status == ProcessStatus::Running;
    let port = c.port.map(|p| p.to_string()).unwrap_or_default();
    Line {
        id: c.id_label(),
        prefix,
        name: c.display_name(),
        note: if port.is_empty() {
            String::new()
        } else {
            format!(":{port}")
        },
        kind: if instance {
            String::new()
        } else {
            c.kind.as_str().into()
        },
        status: copy_status(c),
        rst: Some(c.restarts),
        cpu: c.cpu.filter(|_| live).map(f64::from),
        mem: c.mem.filter(|_| live),
        uptime: c.uptime.filter(|_| live).map(ui::fmt_duration),
        port,
        pid: Some(match c.pid.filter(|_| live) {
            Some(p) => p.to_string(),
            None => "-".into(),
        }),
        bold: !instance,
    }
}

fn job_line(c: &Info, prefix: String) -> Line {
    let live = c.status == ProcessStatus::Running;
    let uptime = if live {
        c.uptime.map(ui::fmt_duration)
    } else {
        c.job_next.map(|next| {
            format!(
                "next {}",
                ui::fmt_duration((next.max(0) as u64).saturating_sub(now()))
            )
        })
    };
    Line {
        id: c.id_label(),
        prefix,
        name: c.name.clone(),
        note: "job".into(),
        kind: "job".into(),
        status: job_status(c),
        rst: None,
        cpu: c.cpu.filter(|_| live).map(f64::from),
        mem: c.mem.filter(|_| live),
        uptime,
        port: String::new(),
        pid: Some(match c.pid.filter(|_| live) {
            Some(p) => p.to_string(),
            None => "-".into(),
        }),
        bold: true,
    }
}

fn cluster_line(e: &Entity, prefix: String) -> Line {
    let head = e.head();
    let n = e.copies.len();
    let port = match head.base_port {
        Some(p) if n > 1 => format!("{p}-{}", u32::from(p) + n as u32 - 1),
        Some(p) => p.to_string(),
        None => String::new(),
    };
    let running: Vec<_> = e.running().collect();
    Line {
        id: head.id.to_string(),
        prefix,
        name: head.name.clone(),
        note: format!(
            "cluster {}{n}",
            if ui::glyphs().frame[0] == "+" {
                "x"
            } else {
                "×"
            }
        ),
        kind: "cluster".into(),
        status: cluster_status(e),
        rst: Some(e.copies.iter().map(|c| c.restarts).sum()),
        cpu: (!running.is_empty()).then(|| e.cpu()),
        mem: (!running.is_empty()).then(|| e.mem()),
        uptime: running
            .iter()
            .filter_map(|c| c.uptime)
            .max()
            .map(ui::fmt_duration),
        port,
        pid: None,
        bold: true,
    }
}

/// A backup block under its database: its last run, the next, the `to`.
fn backup_line(b: &crate::models::process::BackupRow, prefix: String) -> Line {
    let g = ui::glyphs();
    let status = match (b.last.as_deref(), b.at) {
        (Some("ok"), Some(at)) => (format!("{} ok {}", g.ok, clock(at)), Color::Green),
        (Some(_), Some(at)) => (format!("{} failed {}", g.fail, clock(at)), Color::Red),
        _ => (format!("{} never", g.stopped), Color::DarkGrey),
    };
    let (ok, total) = b.sent;
    let to = if total == 0 {
        String::new()
    } else {
        format!("{} {ok}/{total}", g.arrow)
    };
    Line {
        id: String::new(),
        prefix,
        name: b.label(),
        note: to.clone(),
        kind: "backup".into(),
        status,
        rst: None,
        cpu: None,
        mem: None,
        uptime: b.next.map(|next| {
            format!(
                "next {}",
                ui::fmt_duration((next.max(0) as u64).saturating_sub(now()))
            )
        }),
        port: to,
        pid: None,
        bold: false,
    }
}

/// Whether an instance is shown under its cluster with `--compact`.
fn troubled(c: &Info) -> bool {
    c.status != ProcessStatus::Running
        || matches!(c.health.as_deref(), Some("unhealthy" | "starting"))
}

/// The rows of one entity: its own line after `branch`, then a cluster's
/// instances after `indent`.
fn entity_lines(e: &Entity, branch: &str, indent: &str, compact: bool) -> Vec<Line> {
    let (mid, last, _) = branches();
    let head = e.head();
    match head.kind {
        Kind::Job => vec![job_line(head, branch.into())],
        Kind::Process => vec![copy_line(head, branch.into(), false)],
        Kind::Database => {
            let mut out = vec![copy_line(head, branch.into(), false)];
            let n = head.backups.len();
            for (k, b) in head.backups.iter().enumerate() {
                let branch = if k + 1 == n { last } else { mid };
                out.push(backup_line(b, format!("{indent}{branch}")));
            }
            out
        }
        Kind::Cluster => {
            let mut out = vec![cluster_line(e, branch.into())];
            let shown: Vec<&&Info> = e
                .copies
                .iter()
                .filter(|c| !compact || troubled(c))
                .collect();
            for (k, c) in shown.iter().enumerate() {
                let b = if k + 1 == shown.len() { last } else { mid };
                out.push(copy_line(c, format!("{indent}{b}"), true));
            }
            out
        }
    }
}

/// The rows of one project's entities.
fn lines(project: &Project, compact: bool) -> Vec<Line> {
    let (mid, last, cont) = branches();
    let n = project.entities.len();
    project
        .entities
        .iter()
        .enumerate()
        .flat_map(|(i, e)| {
            let is_last = i + 1 == n;
            let (branch, indent) = if is_last { (last, "   ") } else { (mid, cont) };
            entity_lines(e, branch, indent, compact)
        })
        .collect()
}

/// Whether a project gets its own header and branches: only when it has
/// more than one entity. A project of one entity, and the entities without
/// a project, are plain rows after the projects with headers.
fn has_header(p: &Project) -> bool {
    p.name.is_some() && p.entities.len() > 1
}

/// The plain rows: one per entity of a one-entity project or without a
/// project, by name. A project's entity of another name shows as
/// `project/name`, the address commands take.
fn plain_lines(projects: &[Project], compact: bool) -> Vec<Line> {
    let mut rows: Vec<(String, Vec<Line>)> = projects
        .iter()
        .filter(|p| !has_header(p))
        .flat_map(|p| p.entities.iter().map(move |e| (p, e)))
        .map(|(p, e)| {
            let mut lines = entity_lines(e, "", "", compact);
            if let Some(project) = &p.name
                && *project != e.head().name
            {
                lines[0].name = format!("{project}/{}", lines[0].name);
            }
            (lines[0].name.clone(), lines)
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows.into_iter().flat_map(|(_, lines)| lines).collect()
}

fn columns(wide: bool) -> Vec<Column> {
    let mut c = vec![Column::left("ID"), Column::left("NAME").give(Give::Cut)];
    if wide {
        c.push(Column::left("TYPE"));
    }
    c.push(Column::left("STATUS"));
    if wide {
        c.push(Column::right("RST"));
    }
    c.push(Column::right("CPU"));
    c.push(Column::right("MEM"));
    c.push(Column::left("UPTIME"));
    if wide {
        c.push(Column::left("PORT"));
        c.push(Column::right("PID"));
    }
    c
}

/// The line over a project's entities: name (and file), then the counts.
fn header(p: &Project, wide: bool) -> (Vec<Part>, Vec<Part>) {
    let dot = ui::glyphs().dot;
    let mut left: Vec<Part> = Vec::new();
    match &p.name {
        Some(name) => {
            let color = if p.failed() { Some(Color::Red) } else { None };
            left.push((name.clone(), color));
            if wide && let Some(file) = &p.file {
                left.push((format!("  {file}"), Some(Color::DarkGrey)));
            }
        }
        None => left.push(("no project".into(), Some(Color::DarkGrey))),
    }
    let mut right: Vec<Part> = Vec::new();
    let (up, all) = p.up();
    let jobs = p.jobs();
    if p.name.is_some() {
        if all > 0 {
            let color = if up == all {
                Color::Green
            } else {
                Color::Yellow
            };
            right.push((format!("{up}/{all} up"), Some(color)));
        }
        if jobs > 0 && wide {
            if !right.is_empty() {
                right.push((format!(" {dot} "), Some(Color::DarkGrey)));
            }
            right.push((
                format!("{jobs} job{}", if jobs == 1 { "" } else { "s" }),
                None,
            ));
        }
        if up > 0 || p.entities.iter().any(|e| e.running().count() > 0) {
            if wide {
                right.push(("   CPU ".into(), Some(Color::DarkGrey)));
                right.push((format!("{:.1}%", p.cpu()), None));
                right.push(("  MEM ".into(), Some(Color::DarkGrey)));
                right.push((ui::fmt_bytes(p.mem()), None));
            } else {
                right.push((
                    format!(" {dot} {:.1}% {dot} {}", p.cpu(), ui::fmt_bytes(p.mem())),
                    None,
                ));
            }
        }
    }
    (left, right)
}

fn footer(projects: &[Project]) -> Footer {
    let dot = ui::glyphs().dot;
    let copies: Vec<&Info> = projects.iter().flat_map(|p| p.copies().copied()).collect();
    let named = projects.iter().filter(|p| p.name.is_some()).count();
    let mut left: Vec<Part> = Vec::new();
    let mut add = |text: String, color: Option<Color>| {
        if !left.is_empty() {
            left.push((format!(" {dot} "), Some(Color::DarkGrey)));
        }
        left.push((text, color));
    };
    if named > 0 {
        add(
            format!("{named} project{}", if named == 1 { "" } else { "s" }),
            None,
        );
    }
    let count = |f: &dyn Fn(&Info) -> bool| copies.iter().filter(|c| f(c)).count();
    for (n, word, color) in [
        (
            count(&|c| c.status == ProcessStatus::Running && !failed(c)),
            "running",
            Color::Green,
        ),
        (
            count(&|c| c.status == ProcessStatus::Restarting),
            "restarting",
            Color::Magenta,
        ),
        (count(&|c| failed(c)), "failed", Color::Red),
        (
            count(&|c| {
                matches!(c.status, ProcessStatus::Stopped)
                    || (c.status == ProcessStatus::Exited && c.exit_code == Some(0))
            }),
            "stopped",
            Color::DarkGrey,
        ),
    ] {
        if n > 0 {
            add(format!("{n} {word}"), Some(color));
        }
    }
    let jobs: usize = projects.iter().map(Project::jobs).sum();
    if jobs > 0 {
        add(
            format!("{jobs} job{}", if jobs == 1 { "" } else { "s" }),
            None,
        );
    }
    let cpu: f64 = projects.iter().map(Project::cpu).fold(0.0, |a, b| a + b);
    let mem: u64 = projects.iter().map(Project::mem).sum();
    let right: Vec<Part> = vec![
        ("CPU ".into(), Some(Color::DarkGrey)),
        (format!("{cpu:.1}%"), None),
        ("  MEM ".into(), Some(Color::DarkGrey)),
        (ui::fmt_bytes(mem), None),
    ];
    Footer::split(&left, &right)
}

fn grid(projects: &[Project], wide: bool, compact: bool) -> Grid {
    let mut grid = Grid::new(columns(wide));
    let scaled: Vec<String> = projects
        .iter()
        .flat_map(|p| p.entities.iter())
        .filter_map(|e| {
            e.head().declared.map(|d| {
                format!(
                    "* {} runs {} instances; its file says {d} (pm3 up goes back to {d}; or write instances {} in the file)",
                    e.head().name,
                    e.copies.len(),
                    e.copies.len()
                )
            })
        })
        .collect();
    let mut any = false;
    for p in projects.iter().filter(|p| has_header(p)) {
        let (left, right) = header(p, wide);
        grid.section(&left, &right);
        for line in lines(p, compact) {
            grid.row(line.cells(wide));
        }
        any = true;
    }
    let plain = plain_lines(projects, compact);
    if any && !plain.is_empty() {
        grid.rule();
    }
    for line in plain {
        grid.row(line.cells(wide));
    }
    let mut foot = footer(projects);
    if !scaled.is_empty() {
        let mut parts: Vec<Vec<Part>> = vec![foot.first_line()];
        parts.extend(scaled.into_iter().map(|s| vec![(s, Some(Color::Yellow))]));
        let refs: Vec<&[Part]> = parts.iter().map(Vec::as_slice).collect();
        foot = Footer::lines(&refs);
    }
    grid.footer(foot);
    grid
}

/// The tree in at most `width` columns.
pub fn render(list: &[Info], width: usize, compact: bool) -> String {
    if list.is_empty() {
        return format!(
            "{}\n{} a project: pm3 up   {dot}   one program: pm3 start app.js   {dot}   saved ones: pm3 revive\n",
            ui::dim("nothing runs yet"),
            ui::paint("hint:", Color::Cyan),
            dot = ui::glyphs().dot
        );
    }
    let projects = group(list);
    let wide = grid(&projects, true, compact);
    if wide.natural_width() <= width {
        return wide.render(width);
    }
    grid(&projects, false, compact).render(width)
}

/// `pm3 ls --projects`: one line per project.
pub fn render_projects(list: &[Info], width: usize) -> String {
    let projects = group(list);
    let make = |wide: bool| {
        let mut cols = vec![Column::left("PROJECT").give(Give::Cut)];
        if wide {
            cols.push(Column::left("FILE").give(Give::Cut));
        }
        cols.extend([
            Column::right("UP"),
            Column::right("JOBS"),
            Column::right("CPU"),
            Column::right("MEM"),
        ]);
        let mut grid = Grid::new(cols);
        for p in &projects {
            let (up, all) = p.up();
            let mut row = vec![match &p.name {
                Some(n) => {
                    let c = Cell::new(n).bold();
                    if p.failed() { c.color(Color::Red) } else { c }
                }
                None => Cell::new("(no project)").color(Color::DarkGrey),
            }];
            if wide {
                row.push(Cell::new(p.file.clone().unwrap_or_default()).color(Color::DarkGrey));
            }
            let running = up > 0;
            row.extend([
                Cell::new(format!("{up}/{all}")).color(if up == all {
                    Color::Green
                } else {
                    Color::Yellow
                }),
                Cell::new(p.jobs().to_string()),
                cpu_cell(running.then(|| p.cpu())),
                mem_cell(running.then(|| p.mem())),
            ]);
            grid.row(row);
        }
        grid
    };
    let wide = make(true);
    if wide.natural_width() <= width {
        return wide.render(width);
    }
    make(false).render(width)
}

fn json_copy(c: &Info) -> serde_json::Value {
    let mut v = crate::utils::table::json_row(c);
    v["instance"] = serde_json::json!(c.instance);
    v["port"] = serde_json::json!(c.port);
    v["health"] = serde_json::json!(c.health);
    v["active"] = serde_json::json!(c.active);
    v
}

fn json_entity(e: &Entity) -> serde_json::Value {
    let head = e.head();
    let mut v = if head.kind == Kind::Cluster {
        serde_json::json!({
            "id": head.id,
            "name": head.name,
            "status": status_word(&head.status),
            "instances": e.copies.iter().map(|c| json_copy(c)).collect::<Vec<_>>(),
            "declared_instances": head.declared,
            "cpu_percent": e.cpu(),
            "mem_bytes": e.mem(),
            "base_port": head.base_port,
        })
    } else {
        json_copy(head)
    };
    v["kind"] = serde_json::json!(head.kind.as_str());
    if head.kind == Kind::Job {
        v["last_run"] = serde_json::json!({ "result": head.job_last, "started_at": head.job_at });
        v["next_run"] = serde_json::json!(head.job_next);
    }
    if !head.backups.is_empty() {
        v["backups"] = serde_json::json!(
            head.backups
                .iter()
                .map(|b| serde_json::json!({
                    "block": b.label(),
                    "last_run": { "result": b.last, "started_at": b.at },
                    "next_run": b.next,
                    "sent": { "ok": b.sent.0, "to": b.sent.1 },
                }))
                .collect::<Vec<_>>()
        );
    }
    v
}

/// `pm3 ls --json`: `projects[].entities[].instances[]`, then the entities
/// without a project.
pub fn json(list: &[Info]) -> serde_json::Value {
    let projects = group(list);
    let mut named = Vec::new();
    let mut loose = Vec::new();
    for p in &projects {
        let entities: Vec<_> = p.entities.iter().map(json_entity).collect();
        match &p.name {
            Some(name) => {
                let (up, all) = p.up();
                named.push(serde_json::json!({
                    "name": name, "file": p.file, "up": up, "total": all, "jobs": p.jobs(),
                    "cpu_percent": p.cpu(), "mem_bytes": p.mem(), "entities": entities,
                }))
            }
            None => loose = entities,
        }
    }
    serde_json::json!({ "projects": named, "entities": loose })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(id: u64, name: &str, kind: Kind, project: Option<&str>) -> Info {
        Info {
            id,
            name: name.into(),
            status: ProcessStatus::Running,
            pid: Some(31000 + id as u32),
            uptime: Some(2 * 86400 + 4 * 3600),
            cpu: Some(3.1),
            mem: Some(88 * 1024 * 1024),
            user: None,
            exit_code: None,
            restarts: 0,
            last_exit: None,
            procs: Some(1),
            kind,
            project: project.map(Into::into),
            file: project.map(|p| format!("/srv/{p}/infra.pm3.kdl")),
            instance: None,
            instances: 1,
            port: None,
            base_port: None,
            active: true,
            health: None,
            declared: None,
            job_last: None,
            job_at: None,
            job_next: None,
            backups: Vec::new(),
        }
    }

    fn sample() -> Vec<Info> {
        let mut list = vec![p(1, "api", Kind::Process, Some("shop"))];
        for k in 0..4 {
            let mut c = p(2, "web", Kind::Cluster, Some("shop"));
            c.instance = Some(k);
            c.instances = 4;
            c.port = Some(3000 + k as u16);
            c.base_port = Some(3000);
            c.health = Some("healthy".into());
            c.pid = Some(31210 + k);
            list.push(c);
        }
        let mut backup = p(3, "backup", Kind::Job, Some("shop"));
        backup.status = ProcessStatus::Stopped;
        backup.job_last = Some("ok".into());
        backup.job_at = Some(1_700_000_000);
        list.push(backup);
        let mut bus = p(9, "bus_times", Kind::Process, Some("bus_times"));
        bus.status = ProcessStatus::Stopped;
        bus.active = false;
        list.push(bus);
        let mut scratch = p(10, "scratch", Kind::Process, None);
        scratch.status = ProcessStatus::Exited;
        scratch.exit_code = Some(1);
        scratch.restarts = 3;
        list.push(scratch);
        list
    }

    fn widths_equal(out: &str) {
        let w: Vec<usize> = out
            .lines()
            .map(unicode_width::UnicodeWidthStr::width)
            .collect();
        assert!(w.iter().all(|x| *x == w[0]), "{out}");
    }

    #[test]
    fn tree_at_120_columns() {
        let out = ui::with_look(false, &ui::UNICODE, || render(&sample(), 120, false));
        widths_equal(&out);
        assert!(
            out.lines()
                .all(|l| unicode_width::UnicodeWidthStr::width(l) <= 120),
            "{out}"
        );
        for want in [
            "│ ID  │ NAME",
            "│ 9   │ bus_times ",
            "│ 1   │ ├─ api",
            "│ 2   │ ├─ web",
            "● 4/4 healthy",
            "│ 2:0 │ │  ├─ web:0",
            "│ 2:3 │ │  └─ web:3",
            "│ 3   │ └─ backup",
            "√ ok",
            "3000-3003",
            "│ 10  │ scratch ",
            "× exited (1)",
            "2 projects",
        ] {
            assert!(out.contains(want), "missing {want:?}\n{out}");
        }
        // A project of one entity has no header, and the section for
        // entities without a project is gone: both are plain rows.
        assert!(!out.contains("bus_times  /srv"), "{out}");
        assert!(!out.contains("no project"), "{out}");
        assert!(
            !out.contains("─ bus_times") && !out.contains("─ scratch"),
            "{out}"
        );
        // Projects with a header first, then the plain rows by name.
        let shop = out.find("shop  /srv").unwrap();
        let bus = out.find("│ bus_times").unwrap();
        let scratch = out.find("│ scratch").unwrap();
        assert!(shop < bus && bus < scratch, "{out}");
        // A section line closes the columns above it and opens them below;
        // a rule keeps them going into the plain rows.
        assert!(out.contains("├─────┴"), "{out}");
        assert!(out.contains("├─────┬"), "{out}");
        assert!(out.contains("├─────┼"), "{out}");
    }

    #[test]
    fn a_single_entity_shows_its_address_and_keeps_its_instances() {
        let mut list = vec![p(4, "web", Kind::Process, Some("snippets"))];
        for k in 0..2 {
            let mut c = p(5, "api", Kind::Cluster, Some("poly"));
            c.instance = Some(k);
            c.instances = 2;
            c.port = Some(8079 + k as u16);
            c.base_port = Some(8079);
            list.push(c);
        }
        let out = ui::with_look(false, &ui::UNICODE, || render(&list, 120, false));
        widths_equal(&out);
        // No project has a header: no section line but the footer's.
        assert_eq!(
            out.matches('┴').count(),
            out.lines().nth(7).unwrap().matches('┴').count(),
            "{out}"
        );
        assert!(!out.contains("/srv"), "{out}");
        for want in [
            "│ 4   │ snippets/web ",
            "│ 5   │ poly/api ",
            "│ 5:0 │ ├─ api:0",
            "│ 5:1 │ └─ api:1",
            "8079-8080",
            "2 projects",
        ] {
            assert!(out.contains(want), "missing {want:?}\n{out}");
        }
        assert!(out.find("poly/api").unwrap() < out.find("snippets/web").unwrap());
    }

    #[test]
    fn narrow_tree_moves_type_and_port_after_the_name() {
        let out = ui::with_look(false, &ui::UNICODE, || render(&sample(), 80, false));
        widths_equal(&out);
        assert!(
            out.lines()
                .all(|l| unicode_width::UnicodeWidthStr::width(l) <= 80),
            "{out}"
        );
        assert!(out.contains("├─ web  cluster ×4"), "{out}");
        assert!(out.contains("├─ web:0  :3000"), "{out}");
        assert!(out.contains("└─ backup  job"), "{out}");
        assert!(!out.contains("TYPE") && !out.contains("PID"), "{out}");
        assert!(!out.contains("/srv/shop"), "{out}");
    }

    #[test]
    fn compact_keeps_only_troubled_instances() {
        let mut list = sample();
        list[2].health = Some("unhealthy".into());
        let out = ui::with_look(false, &ui::UNICODE, || render(&list, 120, true));
        assert!(
            out.contains("● 3/4 healthy") || out.contains("◊ 3/4 healthy"),
            "{out}"
        );
        assert!(out.contains("└─ web:1"), "{out}");
        assert!(!out.contains("web:0") && !out.contains("web:2"), "{out}");
    }

    #[test]
    fn colour_only_paints_the_same_text() {
        let plain = ui::with_look(false, &ui::UNICODE, || render(&sample(), 120, false));
        let painted = ui::with_look(true, &ui::UNICODE, || render(&sample(), 120, false));
        assert_ne!(plain, painted);
        let mut stripped = String::new();
        let mut chars = painted.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                // CSI: ESC [ ... final byte in @..~
                for d in chars.by_ref() {
                    if ('@'..='~').contains(&d) && d != '[' {
                        break;
                    }
                }
            } else {
                stripped.push(c);
            }
        }
        assert_eq!(stripped, plain);
    }

    #[test]
    fn ascii_tree() {
        let out = ui::with_look(false, &ui::ASCII, || render(&sample(), 80, false));
        assert!(out.is_ascii(), "{out}");
        assert!(out.contains("|- web  cluster x4"), "{out}");
        assert!(out.contains("|  |- web:0  :3000"), "{out}");
        assert!(out.contains("`- backup  job"), "{out}");
    }

    #[test]
    fn scaled_clusters_are_marked() {
        let mut list = sample();
        for c in list.iter_mut().filter(|c| c.name == "web") {
            c.declared = Some(2);
        }
        let out = ui::with_look(false, &ui::UNICODE, || render(&list, 120, false));
        assert!(out.contains("4/2* healthy"), "{out}");
        assert!(
            out.contains("* web runs 4 instances; its file says 2"),
            "{out}"
        );
    }

    #[test]
    fn json_nests_projects_entities_instances() {
        let v = json(&sample());
        assert_eq!(v["projects"][1]["name"], "shop");
        assert_eq!(v["projects"][1]["entities"][1]["kind"], "cluster");
        assert_eq!(
            v["projects"][1]["entities"][1]["instances"][3]["port"],
            3003
        );
        assert_eq!(v["entities"][0]["name"], "scratch");
    }
}
