//! The `pm3 list` table.
//!
//! ```text
//!  ID  NAME     STATUS          ↺  CPU       MEM          UPTIME   PID    USER
//!   1  api      ● running       0  ▂  3.1%   ▅  84.2 MB   2h 4m    4121   app
//!   2  worker   ↻ restarting    3  -         -            -        -      app
//!   3  cron     ○ stopped       0  -         -            -        -      -
//! ─────────────────────────────────────────────────────────────────────────
//!  1 running · 1 restarting · 1 stopped   CPU 3.1%   MEM 84.2 MB
//! ```
//!
//! Colours only on a terminal; PID and USER are dropped on narrow ones.

use crate::models::process::{PmProcessStatusInfo, ProcessStatus};
use crate::ui;
use crossterm::style::Color;
use unicode_width::UnicodeWidthStr;

struct Cell {
    text: String,
    color: Option<Color>,
    right: bool,
}

impl Cell {
    fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            color: None,
            right: false,
        }
    }
    fn color(mut self, c: Color) -> Self {
        self.color = Some(c);
        self
    }
    fn right(mut self) -> Self {
        self.right = true;
        self
    }
}

pub fn status_symbol(p: &PmProcessStatusInfo) -> (&'static str, String, Color) {
    match p.status {
        ProcessStatus::Running => ("●", "running".into(), Color::Green),
        ProcessStatus::Stopped => ("○", "stopped".into(), Color::DarkGrey),
        ProcessStatus::Exited => (
            "◌",
            match p.exit_code {
                Some(c) => format!("exited ({c})"),
                None => "exited".into(),
            },
            if p.exit_code == Some(0) {
                Color::DarkGrey
            } else {
                Color::Red
            },
        ),
        ProcessStatus::Restarting => (
            "↻",
            match p.last_exit {
                Some(c) => format!("restarting ({c})"),
                None => "restarting".into(),
            },
            Color::Magenta,
        ),
        ProcessStatus::Errored => (
            "✖",
            match p.exit_code.or(p.last_exit) {
                Some(c) => format!("errored ({c})"),
                None => "errored".into(),
            },
            Color::Red,
        ),
    }
}

pub fn status_word(s: &ProcessStatus) -> &'static str {
    match s {
        ProcessStatus::Running => "running",
        ProcessStatus::Stopped => "stopped",
        ProcessStatus::Exited => "exited",
        ProcessStatus::Restarting => "restarting",
        ProcessStatus::Errored => "errored",
    }
}

/// One process for `pm3 list --json`.
pub fn json_row(p: &PmProcessStatusInfo) -> serde_json::Value {
    serde_json::json!({
        "id": p.id,
        "name": p.name,
        "status": status_word(&p.status),
        "pid": p.pid,
        "uptime_secs": p.uptime,
        "cpu_percent": p.cpu,
        "mem_bytes": p.mem,
        "user": p.user,
        "exit_code": p.exit_code,
        "restarts": p.restarts,
        "last_exit": p.last_exit,
        "procs": p.procs,
    })
}

pub fn render(processes: &[PmProcessStatusInfo], width: usize) -> String {
    if processes.is_empty() {
        return format!(
            "{}\n{} start one: pm3 start app.js   ·   bring back saved ones: pm3 revive\n",
            ui::dim("no processes"),
            ui::paint("hint:", Color::Cyan)
        );
    }
    let wide = width >= 96;
    let max_mem = processes.iter().filter_map(|p| p.mem).max().unwrap_or(0) as f64;

    let mut header = vec!["ID", "NAME", "STATUS", "↺", "CPU", "MEM", "UPTIME"];
    if wide {
        header.extend(["PID", "USER"]);
    }
    let mut rows: Vec<Vec<Cell>> = Vec::with_capacity(processes.len());
    for p in processes {
        let (sym, word, color) = status_symbol(p);
        let live = p.status == ProcessStatus::Running;
        let cpu = match (live, p.cpu) {
            (true, Some(c)) => {
                let c = c as f64;
                Cell::new(format!("{} {:>5.1}%", ui::spark(c, 100.0), c))
                    .color(ui::load_color(c, 50.0, 85.0))
            }
            _ => Cell::new("-").color(Color::DarkGrey),
        };
        let mem = match (live, p.mem) {
            (true, Some(m)) => Cell::new(format!(
                "{} {:>8}",
                ui::spark(m as f64, max_mem),
                ui::fmt_bytes(m)
            ))
            .color(ui::load_color(
                m as f64,
                512.0 * 1048576.0,
                2048.0 * 1048576.0,
            )),
            _ => Cell::new("-").color(Color::DarkGrey),
        };
        let restarts = Cell::new(p.restarts.to_string()).right();
        let restarts = if p.restarts > 0 {
            restarts.color(Color::Yellow)
        } else {
            restarts.color(Color::DarkGrey)
        };
        let mut row = vec![
            Cell::new(p.id.to_string()).right().color(Color::DarkGrey),
            Cell::new(&p.name),
            Cell::new(format!("{sym} {word}")).color(color),
            restarts,
            cpu,
            mem,
            Cell::new(
                p.uptime
                    .filter(|_| live)
                    .map(ui::fmt_duration)
                    .unwrap_or_else(|| "-".into()),
            ),
        ];
        if wide {
            row.push(Cell::new(p.pid.map(|x| x.to_string()).unwrap_or_else(|| "-".into())).right());
            row.push(Cell::new(p.user.clone().unwrap_or_else(|| "-".into())));
        }
        rows.push(row);
    }

    // Column widths; long names are cut so the row fits.
    let mut widths: Vec<usize> = header.iter().map(|h| h.width()).collect();
    for row in &rows {
        for (i, c) in row.iter().enumerate() {
            widths[i] = widths[i].max(c.text.width());
        }
    }
    let total: usize = widths.iter().sum::<usize>() + 2 * widths.len() + 1;
    if total > width {
        let over = total - width;
        widths[1] = widths[1].saturating_sub(over).max(8);
    }

    let mut out = String::new();
    let head: Vec<String> = header
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let cell = if i == 0 || i == 3 {
                format!("{h:>w$}", w = widths[i])
            } else {
                ui::fit(h, widths[i])
            };
            ui::paint(cell, Color::Cyan)
        })
        .collect();
    out.push(' ');
    out.push_str(head.join("  ").trim_end());
    out.push('\n');
    for row in &rows {
        let cells: Vec<String> = row
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let text = if c.right {
                    let pad = widths[i].saturating_sub(c.text.width());
                    format!("{}{}", " ".repeat(pad), c.text)
                } else {
                    ui::fit(&c.text, widths[i])
                };
                let text = if i == 1 { ui::bold(text) } else { text };
                match c.color {
                    Some(color) => ui::paint(text, color),
                    None => text,
                }
            })
            .collect();
        out.push(' ');
        out.push_str(cells.join("  ").trim_end());
        out.push('\n');
    }

    // Footer: counts per status and the totals of running processes.
    let line_width = (widths.iter().sum::<usize>() + 2 * widths.len()).min(width);
    out.push_str(&ui::dim("─".repeat(line_width)));
    out.push('\n');
    let mut counts: Vec<String> = Vec::new();
    for (status, color) in [
        (ProcessStatus::Running, Color::Green),
        (ProcessStatus::Restarting, Color::Magenta),
        (ProcessStatus::Errored, Color::Red),
        (ProcessStatus::Exited, Color::Red),
        (ProcessStatus::Stopped, Color::DarkGrey),
    ] {
        let n = processes.iter().filter(|p| p.status == status).count();
        if n > 0 {
            counts.push(ui::paint(format!("{n} {}", status_word(&status)), color));
        }
    }
    let running = processes
        .iter()
        .filter(|p| p.status == ProcessStatus::Running);
    let cpu: f64 = running.clone().filter_map(|p| p.cpu).map(f64::from).sum();
    let mem: u64 = running.filter_map(|p| p.mem).sum();
    out.push_str(&format!(
        " {}   {} {:.1}%   {} {}\n",
        counts.join(&ui::dim(" · ")),
        ui::dim("CPU"),
        cpu,
        ui::dim("MEM"),
        ui::fmt_bytes(mem)
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(id: u64, name: &str, status: ProcessStatus) -> PmProcessStatusInfo {
        PmProcessStatusInfo {
            id,
            name: name.into(),
            status,
            pid: Some(4000 + id as u32),
            uptime: Some(125),
            cpu: Some(3.1),
            mem: Some(84 * 1024 * 1024),
            user: Some("app".into()),
            exit_code: None,
            restarts: 0,
            last_exit: None,
            procs: Some(1),
        }
    }

    #[test]
    fn table_has_statuses_footer_and_narrow_mode() {
        let mut crashed = p(2, "worker", ProcessStatus::Errored);
        crashed.exit_code = Some(1);
        crashed.restarts = 15;
        let list = [
            p(1, "api", ProcessStatus::Running),
            crashed,
            p(3, "cron", ProcessStatus::Stopped),
        ];
        let wide = render(&list, 120);
        assert!(wide.contains("● running"), "{wide}");
        assert!(wide.contains("✖ errored (1)"), "{wide}");
        assert!(wide.contains("3.1%") && wide.contains("84.0 MB"), "{wide}");
        assert!(wide.contains("PID") && wide.contains("4001"), "{wide}");
        assert!(wide.contains("1 running · 1 errored · 1 stopped"), "{wide}");
        assert!(
            wide.contains("CPU 3.1%") && wide.contains("MEM 84.0 MB"),
            "{wide}"
        );
        let narrow = render(&list, 70);
        assert!(
            !narrow.contains("PID") && !narrow.contains("USER"),
            "{narrow}"
        );
        assert!(render(&[], 80).contains("pm3 revive"));
    }
}
