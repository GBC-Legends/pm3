use crate::tcp_connector::{Result, send_command};
use crate::ui;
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
    let max_mem = points.iter().map(|p| p.2).fold(0.0, f64::max);
    println!(
        "{}",
        ui::paint(
            "TIME (UTC)   CPU            MEM",
            crossterm::style::Color::Cyan
        )
    );
    for (ts, cpu, mem) in &points {
        let day = ts % 86_400;
        println!(
            "{:02}:{:02}:{:02}     {} {:>6.1}%   {} {:>9}",
            day / 3600,
            day / 60 % 60,
            day % 60,
            ui::paint(
                ui::spark(*cpu, 100.0).to_string(),
                ui::load_color(*cpu, 50.0, 85.0)
            ),
            cpu,
            ui::spark(*mem, max_mem),
            ui::fmt_bytes(*mem as u64)
        );
    }
    let avg = points.iter().map(|p| p.1).sum::<f64>() / points.len() as f64;
    let peak = points.iter().map(|p| p.1).fold(0.0, f64::max);
    println!(
        "{}",
        ui::dim(format!(
            "{} samples · CPU avg {avg:.1}% peak {peak:.1}% · MEM peak {}",
            points.len(),
            ui::fmt_bytes(max_mem as u64)
        ))
    );
    Ok(())
}
