//! How `pm3 job` replies are shown.

use crate::tcp_connector::Result;
use crate::ui;
use crossterm::style::Color;
use pm3_common::protocol::{ErrorReport, JobAction};
use serde_json::Value;

pub fn render(action: JobAction, reply: &str) -> Result<()> {
    let v: Value = serde_json::from_str(reply)
        .map_err(|e| ErrorReport::new("unexpected reply from the daemon").detail("cause", e))?;
    let job = v["job"].as_str().unwrap_or("?");
    let g = ui::glyphs();
    match action {
        JobAction::Run => {
            let n = v["run"].as_u64().unwrap_or(0);
            println!("{} {job}: run #{n} started", ui::paint(g.ok, Color::Green));
            println!("  its output: pm3 logs {job} --run {n}");
        }
        JobAction::Cancel => {
            let n = v["cancelled"].as_u64().unwrap_or(0);
            let runs = if n == 1 { "run" } else { "runs" };
            println!(
                "{} {job}: {n} {runs} cancelled",
                ui::paint(g.ok, Color::Green)
            );
        }
        JobAction::History => print!("{}", history(&v)),
    }
    Ok(())
}

/// `2026-12-28 03:00:00` in the server's zone.
fn when(ms: i64) -> String {
    let c = pm3_common::time::local(ms.div_euclid(1000));
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        c.year, c.month, c.day, c.hour, c.minute, c.second
    )
}

fn took(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s {
        0 => format!("{}ms", ms.max(0)),
        1..60 => format!("{s}s"),
        60..3600 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, s / 60 % 60),
    }
}

fn history(v: &Value) -> String {
    let g = ui::glyphs();
    let job = v["job"].as_str().unwrap_or("?");
    let mut out = String::new();
    let mut head = format!("{job}  schedule {}", v["schedule"].as_str().unwrap_or("-"));
    if let Some(zone) = v["timezone"].as_str() {
        head.push_str(&format!(" · {zone}"));
    }
    match v["next"].as_i64() {
        Some(next) => head.push_str(&format!(" · next {}", when(next))),
        None => head.push_str(" · not scheduled (stopped)"),
    }
    out.push_str(&head);
    out.push('\n');
    let runs = v["runs"].as_array().cloned().unwrap_or_default();
    if runs.is_empty() {
        out.push_str(&format!("no runs yet; run it now: pm3 job run {job}\n"));
        return out;
    }
    let rows: Vec<[String; 5]> = runs
        .iter()
        .map(|r| {
            let start = r["start"].as_i64().unwrap_or(0);
            let took = match r["end"].as_i64() {
                Some(end) => took(end - start),
                None => took(pm3_common::time::now_unix_ms() - start),
            };
            let result = r["result"].as_str().unwrap_or("?");
            let detail = match (r["code"].as_i64(), r["signal"].as_i64()) {
                (_, Some(sig)) => format!(" (signal {sig})"),
                (Some(code), None) if code != 0 => format!(" (exit {code})"),
                _ => String::new(),
            };
            [
                format!("#{}", r["run"].as_u64().unwrap_or(0)),
                when(start),
                took,
                format!("{result}{detail}"),
                r["trigger"].as_str().unwrap_or("").to_string(),
            ]
        })
        .collect();
    let titles = ["RUN", "STARTED", "TOOK", "RESULT", "TRIGGER"];
    let widths: Vec<usize> = (0..5)
        .map(|i| {
            rows.iter()
                .map(|r| r[i].chars().count())
                .chain([titles[i].len()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |cells: [&str; 5]| {
        let mut s = String::new();
        for (i, c) in cells.iter().enumerate() {
            s.push_str(&format!("{c:<w$}", w = widths[i]));
            if i < 4 {
                s.push_str("  ");
            }
        }
        s.trim_end().to_string()
    };
    out.push_str(&ui::paint(
        line([titles[0], titles[1], titles[2], titles[3], titles[4]]),
        Color::DarkGrey,
    ));
    out.push('\n');
    for (r, json) in rows.iter().zip(&runs) {
        let (sym, color) = match json["result"].as_str().unwrap_or("") {
            "succeeded" => (g.ok, Color::Green),
            "running" => (g.restarting, Color::Magenta),
            "skipped" | "cancelled" => (g.stopped, Color::DarkGrey),
            _ => (g.fail, Color::Red),
        };
        let text = line([&r[0], &r[1], &r[2], &r[3], &r[4]]);
        out.push_str(&format!("{} {}\n", ui::paint(sym, color), text));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_lists_every_run() {
        let v = serde_json::json!({
            "job": "backup", "schedule": "0 3 * * *", "timezone": "UTC", "next": null,
            "runs": [
                {"run": 1, "trigger": "schedule", "start": 0, "end": 252_000, "result": "succeeded", "code": 0},
                {"run": 2, "trigger": "pm3 job run", "start": 1000, "end": 3000, "result": "failed", "code": 3},
            ]
        });
        let out = ui::with_look(false, &ui::ASCII, || history(&v));
        assert!(
            out.contains("backup  schedule 0 3 * * * · UTC · not scheduled"),
            "{out}"
        );
        assert!(out.contains("#1   "), "{out}");
        assert!(out.contains("4m 12s"), "{out}");
        assert!(out.contains("failed (exit 3)"), "{out}");
    }
}
