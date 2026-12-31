use crate::tcp_connector::{Result, send_command};
use crate::ui;
use crate::utils::grid::{Cell, Column, Footer, Grid};
use crossterm::style::Color;
use pm3_common::protocol::{Command, ErrorReport, MetricsRow, parse_metrics};

/// Points a table has when no `--step` is given.
const TABLE_POINTS: u64 = 60;

/// `90` (seconds), `15m`, `1h30m`, `30d` or `1y` (365 days), in seconds.
pub fn parse_span(text: &str) -> std::result::Result<u64, String> {
    let t = text.trim();
    if let Ok(s) = t.parse::<u64>() {
        return Ok(s);
    }
    if let Some(y) = t.strip_suffix('y')
        && let Ok(n) = y.parse::<u64>()
    {
        return Ok(n * 365 * 86_400);
    }
    let ms = pm3_common::config::parse_duration_ms(t)?;
    if ms < 1000 {
        return Err(format!("'{text}' is less than a second"));
    }
    Ok(ms / 1000)
}

fn bad_arg(what: &str, e: String) -> ErrorReport {
    ErrorReport::new(format!("--{what}: {e}")).hint("write it like 90, 15m, 1h, 30d or 1y")
}

/// `pm3 metrics <id|name> | --server [--since 1h] [--step 1m]`: the history,
/// oldest first.
pub fn request_metrics(
    target: Option<String>,
    since: String,
    step: Option<String>,
    server: bool,
) -> Result<()> {
    let span = parse_span(&since).map_err(|e| bad_arg("since", e))?;
    let step = match step {
        Some(s) => parse_span(&s).map_err(|e| bad_arg("step", e))?,
        None => span.div_ceil(TABLE_POINTS).max(1),
    };
    let id = match target {
        Some(target) if !server => {
            // Describe resolves names and ids with the daemon's suggestions on a miss.
            let info = send_command(Command::Describe {
                target: target.clone(),
            })?;
            let info: serde_json::Value = serde_json::from_str(&info).map_err(|e| {
                ErrorReport::new("unexpected reply from the daemon").detail("cause", e)
            })?;
            Some(info["id"].as_u64().ok_or_else(|| {
                ErrorReport::new("the daemon did not report an id").detail("process", &target)
            })?)
        }
        _ => None,
    };
    let now = pm3_common::protocol::now_unix_secs();
    let reply = send_command(Command::Metrics {
        id,
        since: now.saturating_sub(span) as i64,
        until: None,
        step: step.min(u32::MAX as u64) as u32,
    })?;
    let (step, rows) = parse_metrics(&reply);
    if ui::json() {
        let rows: Vec<_> = rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "ts": r.ts,
                    "step": step,
                    "cpu_percent": r.cpu_avg,
                    "cpu_max_percent": r.cpu_max,
                    "mem_bytes": r.mem_avg,
                    "mem_max_bytes": r.mem_max,
                    "samples": r.n,
                })
            })
            .collect();
        println!("{}", serde_json::Value::Array(rows));
        return Ok(());
    }
    if rows.is_empty() {
        let what = if server { "the server" } else { "it" };
        println!(
            "{}",
            ui::dim(format!(
                "no samples in the last {} (is {what} running?)",
                ui::fmt_duration(span)
            ))
        );
        return Ok(());
    }
    print!("{}", render(&rows, step, span, server, ui::width()));
    Ok(())
}

/// `HH:MM:SS` within a day, `MM-DD HH:MM` beyond (UTC).
fn time_label(ts: i64, span: u64) -> String {
    let c = pm3_common::time::at_offset(ts, 0);
    if span <= 86_400 {
        return format!("{:02}:{:02}:{:02}", c.hour, c.minute, c.second);
    }
    format!("{:02}-{:02} {:02}:{:02}", c.month, c.day, c.hour, c.minute)
}

/// The points as a table, with the averages and peaks in its last rows.
fn render(rows: &[MetricsRow], step: u32, span: u64, server: bool, width: usize) -> String {
    let fine = step <= 1;
    let mut columns = vec![Column::left("TIME (UTC)"), Column::right("CPU")];
    if !fine {
        columns.push(Column::right("CPU MAX"));
    }
    columns.push(Column::right("MEM"));
    if !fine {
        columns.push(Column::right("MEM MAX"));
    }
    let mut grid = Grid::new(columns);
    let cpu_cell = |v: f64| {
        let (warn, bad) = if server { (70.0, 90.0) } else { (50.0, 85.0) };
        Cell::new(format!("{v:.1}%")).color(ui::load_color(v, warn, bad))
    };
    let mem_cell = |v: u64| {
        Cell::new(ui::fmt_bytes(v)).color(ui::load_color(
            v as f64,
            512.0 * 1048576.0,
            2048.0 * 1048576.0,
        ))
    };
    for r in rows {
        let mut cells = vec![Cell::new(time_label(r.ts, span)), cpu_cell(r.cpu_avg)];
        if !fine {
            cells.push(cpu_cell(r.cpu_max));
        }
        cells.push(mem_cell(r.mem_avg));
        if !fine {
            cells.push(mem_cell(r.mem_max));
        }
        grid.row(cells);
    }
    let samples: u64 = rows.iter().map(|r| r.n as u64).sum::<u64>().max(1);
    let avg = rows.iter().map(|r| r.cpu_avg * r.n as f64).sum::<f64>() / samples as f64;
    let peak = rows.iter().map(|r| r.cpu_max).fold(0.0, f64::max);
    let mem_avg = rows
        .iter()
        .map(|r| r.mem_avg as f64 * r.n as f64)
        .sum::<f64>()
        / samples as f64;
    let mem_peak = rows.iter().map(|r| r.mem_max).max().unwrap_or(0);
    let dim = Some(Color::DarkGrey);
    let points = if fine {
        format!("{} samples", rows.len())
    } else {
        format!(
            "{} points of {}",
            rows.len(),
            pm3_common::watch::short_duration(step as u64 * 1000)
        )
    };
    let mut first: Vec<(String, Option<Color>)> = vec![(points, dim)];
    if server {
        first.push((" · server, CPU of all cores".into(), dim));
    }
    grid.footer(Footer::lines(&[
        &first,
        &[
            ("CPU avg ".into(), dim),
            (format!("{avg:.1}%"), None),
            (" peak ".into(), dim),
            (format!("{peak:.1}%"), None),
        ],
        &[
            ("MEM avg ".into(), dim),
            (ui::fmt_bytes(mem_avg as u64), None),
            (" peak ".into(), dim),
            (ui::fmt_bytes(mem_peak), None),
        ],
    ]));
    grid.render(width)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(ts: i64, cpu: (f64, f64), mem_mb: (u64, u64), n: u32) -> MetricsRow {
        MetricsRow {
            ts,
            cpu_avg: cpu.0,
            cpu_max: cpu.1,
            mem_avg: mem_mb.0 << 20,
            mem_max: mem_mb.1 << 20,
            n,
        }
    }

    #[test]
    fn spans_read_like_durations() {
        assert_eq!(parse_span("90"), Ok(90));
        assert_eq!(parse_span("1h"), Ok(3600));
        assert_eq!(parse_span("30d"), Ok(30 * 86_400));
        assert_eq!(parse_span("1y"), Ok(365 * 86_400));
        assert!(parse_span("500ms").is_err());
        assert!(parse_span("soon").is_err());
    }

    #[test]
    fn samples_in_a_table_with_totals() {
        let rows = [
            row(3600 * 5 + 61, (2.5, 2.5), (80, 80), 1),
            row(3600 * 5 + 62, (90.0, 90.0), (81, 81), 1),
        ];
        let out = ui::with_look(false, &ui::UNICODE, || render(&rows, 1, 60, false, 80));
        assert_eq!(
            out,
            "\
┌────────────┬───────┬─────────┐
│ TIME (UTC) │   CPU │     MEM │
├────────────┼───────┼─────────┤
│ 05:01:01   │  2.5% │ 80.0 MB │
│ 05:01:02   │ 90.0% │ 81.0 MB │
├────────────┴───────┴─────────┤
│ 2 samples                    │
│ CPU avg 46.2% peak 90.0%     │
│ MEM avg 80.5 MB peak 81.0 MB │
└──────────────────────────────┘
",
            "\n{out}"
        );
    }

    #[test]
    fn longer_points_show_their_peaks_and_dates() {
        // 2026-12-30 and 31, 12:00 UTC: points of 12 hours.
        let day = 20_817 * 86_400;
        let rows = [
            row(day + 43_200, (4.0, 60.0), (100, 300), 43_200),
            row(day + 129_600, (6.0, 20.0), (120, 130), 21_600),
        ];
        let out = ui::with_look(false, &ui::UNICODE, || {
            render(&rows, 43_200, 30 * 86_400, true, 100)
        });
        assert!(out.contains("│ 12-30 12:00 │"), "{out}");
        assert!(out.contains("CPU MAX"), "{out}");
        assert!(out.contains("60.0%"), "{out}");
        assert!(
            out.contains("2 points of 12h · server, CPU of all cores"),
            "{out}"
        );
        // Averages weigh each point by its samples.
        assert!(out.contains("CPU avg 4.7%"), "{out}");
    }
}
