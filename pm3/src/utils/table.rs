//! The `pm3 list` table.
//!
//! ```text
//! ┌────┬────────┬──────────────┬─────┬───────┬─────────┬────────┬──────┬──────┐
//! │ ID │ NAME   │ STATUS       │ RST │   CPU │     MEM │ UPTIME │  PID │ USER │
//! ├────┼────────┼──────────────┼─────┼───────┼─────────┼────────┼──────┼──────┤
//! │  1 │ api    │ ● running    │   0 │  3.1% │ 84.0 MB │ 2h 4m  │ 4121 │ app  │
//! │  2 │ worker │ ◊ restarting │   3 │     - │       - │ -      │    - │ app  │
//! │  3 │ cron   │ ○ stopped    │   0 │     - │       - │ -      │    - │ -    │
//! ├────┴────────┴──────────────┴─────┴───────┴─────────┴────────┴──────┴──────┤
//! │ 1 running · 1 restarting · 1 stopped   CPU 3.1%   MEM 84.0 MB            │
//! └────────────────────────────────────────────────────────────────────────────┘
//! ```
//!
//! The glyphs are those of [`ui::glyphs`]: they render in the console fonts
//! of Windows and PuTTY, or fall back to ASCII. Colours only on a terminal;
//! PID and USER are dropped, then NAME is cut, when the terminal is narrow.

use crate::models::process::{PmProcessStatusInfo, ProcessStatus};
use crate::ui;
use crate::utils::grid::{Cell, Column, Footer, Give, Grid};
use crossterm::style::Color;

pub fn status_symbol(p: &PmProcessStatusInfo) -> (&'static str, String, Color) {
    let g = ui::glyphs();
    match p.status {
        ProcessStatus::Running => (g.running, "running".into(), Color::Green),
        ProcessStatus::Ready => (g.running, "ready".into(), Color::Green),
        ProcessStatus::Stopped => (g.stopped, "stopped".into(), Color::DarkGrey),
        ProcessStatus::Exited => (
            g.exited,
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
            g.restarting,
            match p.last_exit {
                Some(c) => format!("restarting ({c})"),
                None => "restarting".into(),
            },
            Color::Magenta,
        ),
        ProcessStatus::Errored => (
            g.errored,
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
        ProcessStatus::Ready => "ready",
    }
}

/// One process for `pm3 list --json`.
pub fn json_row(p: &PmProcessStatusInfo) -> serde_json::Value {
    serde_json::json!({
        "id": p.id,
        "name": p.name,
        "kind": p.kind.as_str(),
        "project": p.project,
        "instance": p.instance,
        "port": p.port,
        "status": status_word(&p.status),
        "health": p.health,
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
            "{}\n{} start one: pm3 start app.js   {}   bring back saved ones: pm3 revive\n",
            ui::dim("no processes"),
            ui::paint("hint:", Color::Cyan),
            ui::glyphs().dot
        );
    }
    let full = grid(processes, true);
    if full.natural_width() <= width {
        return full.render(width);
    }
    grid(processes, false).render(width)
}

fn grid(processes: &[PmProcessStatusInfo], wide: bool) -> Grid {
    let mut columns = vec![
        Column::right("ID"),
        Column::left("NAME").give(Give::Cut),
        Column::left("STATUS"),
        Column::right("RST"),
        Column::right("CPU"),
        Column::right("MEM"),
        Column::left("UPTIME"),
    ];
    if wide {
        columns.push(Column::right("PID"));
        columns.push(Column::left("USER"));
    }
    let mut grid = Grid::new(columns);
    let dash = || Cell::new("-").color(Color::DarkGrey);
    for p in processes {
        let (sym, word, color) = status_symbol(p);
        let live = p.status == ProcessStatus::Running;
        let cpu = match (live, p.cpu) {
            (true, Some(c)) => {
                let c = c as f64;
                Cell::new(format!("{c:.1}%")).color(ui::load_color(c, 50.0, 85.0))
            }
            _ => dash(),
        };
        let mem = match (live, p.mem) {
            (true, Some(m)) => Cell::new(ui::fmt_bytes(m)).color(ui::load_color(
                m as f64,
                512.0 * 1048576.0,
                2048.0 * 1048576.0,
            )),
            _ => dash(),
        };
        let restarts = Cell::new(p.restarts.to_string()).color(if p.restarts > 0 {
            Color::Yellow
        } else {
            Color::DarkGrey
        });
        let mut row = vec![
            Cell::new(p.id_label()).color(Color::DarkGrey),
            Cell::new(p.display_name()).bold(),
            Cell::new(format!("{sym} {word}")).color(color),
            restarts,
            cpu,
            mem,
            match p.uptime.filter(|_| live) {
                Some(u) => Cell::new(ui::fmt_duration(u)),
                None => dash(),
            },
        ];
        if wide {
            row.push(match p.pid {
                Some(pid) => Cell::new(pid.to_string()),
                None => dash(),
            });
            row.push(match &p.user {
                Some(u) => Cell::new(u),
                None => dash(),
            });
        }
        grid.row(row);
    }

    // Footer: counts per status and the totals of running processes.
    let dot = ui::glyphs().dot;
    let mut parts: Vec<(String, Option<Color>)> = Vec::new();
    for (status, color) in [
        (ProcessStatus::Running, Color::Green),
        (ProcessStatus::Restarting, Color::Magenta),
        (ProcessStatus::Errored, Color::Red),
        (ProcessStatus::Exited, Color::Red),
        (ProcessStatus::Stopped, Color::DarkGrey),
    ] {
        let n = processes.iter().filter(|p| p.status == status).count();
        if n > 0 {
            if !parts.is_empty() {
                parts.push((format!(" {dot} "), Some(Color::DarkGrey)));
            }
            parts.push((format!("{n} {}", status_word(&status)), Some(color)));
        }
    }
    let running = processes
        .iter()
        .filter(|p| p.status == ProcessStatus::Running);
    // From +0.0: an empty `sum` of f64 is -0.0, printed as "-0.0%".
    let cpu: f64 = running
        .clone()
        .filter_map(|p| p.cpu)
        .map(f64::from)
        .fold(0.0, |a, b| a + b);
    let mem: u64 = running.filter_map(|p| p.mem).sum();
    parts.push(("   CPU ".into(), Some(Color::DarkGrey)));
    parts.push((format!("{cpu:.1}%"), None));
    parts.push(("   MEM ".into(), Some(Color::DarkGrey)));
    parts.push((ui::fmt_bytes(mem), None));
    grid.footer(Footer::new(&parts));
    grid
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
            ..Default::default()
        }
    }

    fn sample() -> Vec<PmProcessStatusInfo> {
        let mut crashed = p(2, "worker", ProcessStatus::Errored);
        crashed.exit_code = Some(1);
        crashed.restarts = 15;
        let mut busy = p(4, "book_recorder_15m", ProcessStatus::Running);
        busy.cpu = Some(91.0);
        busy.mem = Some(700 * 1024 * 1024);
        busy.uptime = Some(3 * 3600 + 5 * 60);
        vec![
            p(1, "api", ProcessStatus::Running),
            crashed,
            p(3, "cron", ProcessStatus::Stopped),
            busy,
        ]
    }

    const WIDE: &str = "\
┌────┬───────────────────┬───────────────┬─────┬───────┬──────────┬────────┬──────┬──────┐
│ ID │ NAME              │ STATUS        │ RST │   CPU │      MEM │ UPTIME │  PID │ USER │
├────┼───────────────────┼───────────────┼─────┼───────┼──────────┼────────┼──────┼──────┤
│  1 │ api               │ ● running     │   0 │  3.1% │  84.0 MB │ 2m 5s  │ 4001 │ app  │
│  2 │ worker            │ × errored (1) │  15 │     - │        - │ -      │ 4002 │ app  │
│  3 │ cron              │ ○ stopped     │   0 │     - │        - │ -      │ 4003 │ app  │
│  4 │ book_recorder_15m │ ● running     │   0 │ 91.0% │ 700.0 MB │ 3h 5m  │ 4004 │ app  │
├────┴───────────────────┴───────────────┴─────┴───────┴──────────┴────────┴──────┴──────┤
│ 2 running · 1 errored · 1 stopped   CPU 94.1%   MEM 784.0 MB                           │
└────────────────────────────────────────────────────────────────────────────────────────┘
";

    const NARROW: &str = "\
┌────┬───────────────────┬───────────────┬─────┬───────┬──────────┬────────┐
│ ID │ NAME              │ STATUS        │ RST │   CPU │      MEM │ UPTIME │
├────┼───────────────────┼───────────────┼─────┼───────┼──────────┼────────┤
│  1 │ api               │ ● running     │   0 │  3.1% │  84.0 MB │ 2m 5s  │
│  2 │ worker            │ × errored (1) │  15 │     - │        - │ -      │
│  3 │ cron              │ ○ stopped     │   0 │     - │        - │ -      │
│  4 │ book_recorder_15m │ ● running     │   0 │ 91.0% │ 700.0 MB │ 3h 5m  │
├────┴───────────────────┴───────────────┴─────┴───────┴──────────┴────────┤
│ 2 running · 1 errored · 1 stopped   CPU 94.1%   MEM 784.0 MB             │
└──────────────────────────────────────────────────────────────────────────┘
";

    #[test]
    fn snapshot_120_columns_no_color() {
        let out = ui::with_look(false, &ui::UNICODE, || render(&sample(), 120));
        assert_eq!(out, WIDE, "\n{out}");
    }

    #[test]
    fn snapshot_80_columns_drops_pid_and_user() {
        let out = ui::with_look(false, &ui::UNICODE, || render(&sample(), 80));
        assert_eq!(out, NARROW, "\n{out}");
        // Narrower still: the name is cut, the frame stays whole.
        let tight = ui::with_look(false, &ui::UNICODE, || render(&sample(), 70));
        assert!(tight.contains("│ book_recor… │"), "{tight}");
        assert!(
            tight
                .lines()
                .all(|l| unicode_width::UnicodeWidthStr::width(l) <= 70),
            "{tight}"
        );
    }

    #[test]
    fn snapshot_with_color_is_the_same_text_painted() {
        for (width, plain) in [(120, WIDE), (80, NARROW)] {
            let out = ui::with_look(true, &ui::UNICODE, || render(&sample(), width));
            assert!(out.contains("\x1b["), "{out}");
            // Without the escape codes it is the plain table.
            let stripped = strip_ansi(&out);
            assert_eq!(stripped, plain, "\n{stripped}");
            // Status, high CPU and the restart count are coloured.
            assert!(
                out.contains(&ui::with_look(true, &ui::UNICODE, || ui::paint(
                    "● running",
                    Color::Green
                )))
            );
            assert!(
                out.contains(&ui::with_look(true, &ui::UNICODE, || ui::paint(
                    "91.0%",
                    Color::Red
                )))
            );
            assert!(
                out.contains(&ui::with_look(true, &ui::UNICODE, || ui::paint(
                    "15",
                    Color::Yellow
                )))
            );
        }
    }

    #[test]
    fn ascii_frame_for_dumb_terminals() {
        let out = ui::with_look(false, &ui::ASCII, || render(&sample(), 120));
        assert!(out.is_ascii(), "{out}");
        assert!(out.starts_with("+----+---"), "{out}");
        assert!(
            out.contains("|  1 | api               | * running     |"),
            "{out}"
        );
        assert!(out.contains("| 2 running - 1 errored - 1 stopped"), "{out}");
    }

    #[test]
    fn no_processes_is_a_hint() {
        assert!(render(&[], 80).contains("pm3 revive"));
    }

    fn strip_ansi(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }
}
