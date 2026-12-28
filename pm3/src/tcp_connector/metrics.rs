use crate::tcp_connector::{Result, send_command};
use crate::ui;
use crate::utils::grid::{Cell, Column, Footer, Grid};
use crossterm::style::Color;
use pm3_common::protocol::{Command, ErrorReport};

/// `pm3 metrics <id|name> [--since SECONDS]`: recent CPU/RAM samples, oldest first.
pub fn request_metrics(target: String, since_secs: u64) -> Result<()> {
    // Describe resolves names and ids with the daemon's suggestions on a miss.
    let info = send_command(Command::Describe {
        target: target.clone(),
    })?;
    let info: serde_json::Value = serde_json::from_str(&info)
        .map_err(|e| ErrorReport::new("unexpected reply from the daemon").detail("cause", e))?;
    let id = info["id"].as_u64().ok_or_else(|| {
        ErrorReport::new("the daemon did not report an id").detail("process", &target)
    })?;
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .saturating_sub(since_secs);
    let reply = send_command(Command::Metrics {
        id,
        since: since as i64,
    })?;
    let points: Vec<(u64, f64, f64)> = reply
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut parts = line.split_ascii_whitespace();
            Some((
                parts.next()?.parse().ok()?,
                parts.next()?.parse::<f64>().ok()? / 10.0,
                parts.next()?.parse::<f64>().ok()? * 1024.0,
            ))
        })
        .collect();
    if ui::json() {
        let rows: Vec<_> = points
            .iter()
            .map(|(ts, cpu, mem)| serde_json::json!({ "ts": ts, "cpu_percent": cpu, "mem_bytes": *mem as u64 }))
            .collect();
        println!("{}", serde_json::Value::Array(rows));
        return Ok(());
    }
    if points.is_empty() {
        println!(
            "{}",
            ui::dim(format!(
                "no samples in the last {since_secs} s (is it running?)"
            ))
        );
        return Ok(());
    }
    print!("{}", render(&points, ui::width()));
    Ok(())
}

/// The samples as a table, with the average and peaks in its last row.
fn render(points: &[(u64, f64, f64)], width: usize) -> String {
    let mut grid = Grid::new(vec![
        Column::left("TIME (UTC)"),
        Column::right("CPU"),
        Column::right("MEM"),
    ]);
    let max_mem = points.iter().map(|p| p.2).fold(0.0, f64::max);
    for (ts, cpu, mem) in points {
        let day = ts % 86_400;
        grid.row(vec![
            Cell::new(format!(
                "{:02}:{:02}:{:02}",
                day / 3600,
                day / 60 % 60,
                day % 60
            )),
            Cell::new(format!("{cpu:.1}%")).color(ui::load_color(*cpu, 50.0, 85.0)),
            Cell::new(ui::fmt_bytes(*mem as u64)).color(ui::load_color(
                *mem,
                512.0 * 1048576.0,
                2048.0 * 1048576.0,
            )),
        ]);
    }
    let avg = points.iter().map(|p| p.1).sum::<f64>() / points.len().max(1) as f64;
    let peak = points.iter().map(|p| p.1).fold(0.0, f64::max);
    let dim = Some(Color::DarkGrey);
    grid.footer(Footer::lines(&[
        &[(format!("{} samples", points.len()), dim)],
        &[
            ("CPU avg ".into(), dim),
            (format!("{avg:.1}%"), None),
            (" peak ".into(), dim),
            (format!("{peak:.1}%"), None),
        ],
        &[
            ("MEM peak ".into(), dim),
            (ui::fmt_bytes(max_mem as u64), None),
        ],
    ]));
    grid.render(width)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_in_a_table_with_totals() {
        let points = [
            (3600 * 5 + 61, 2.5, 80.0 * 1048576.0),
            (3600 * 5 + 62, 90.0, 81.0 * 1048576.0),
        ];
        let out = ui::with_look(false, &ui::UNICODE, || render(&points, 80));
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
│ MEM peak 81.0 MB             │
└──────────────────────────────┘
",
            "\n{out}"
        );
    }
}
