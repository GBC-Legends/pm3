use crate::tcp_connector::{Result, send_command};
use crate::ui;
use crate::utils::grid::{Cell, Column, Give, Grid};
use crossterm::style::Color;
use pm3_common::protocol::{Command, ErrorReport};
use serde_json::Value;

/// `pm3 describe <id|name>`: status, definition and log locations of one
/// process, job or cluster; `pm3 describe @project`: the project's tree.
pub fn describe_program(target: String) -> Result<()> {
    if target.starts_with('@') {
        return super::status::list(super::status::ListOptions {
            targets: vec![target],
            compact: false,
            flat: false,
            projects: false,
        });
    }
    let reply = send_command(Command::Describe { target })?;
    let info: Value = serde_json::from_str(&reply)
        .map_err(|e| ErrorReport::new("unexpected reply from the daemon").detail("cause", e))?;
    if ui::json() {
        println!("{info}");
    } else {
        println!("{}", render(&info, ui::width()));
    }
    Ok(())
}

fn text(v: &Value) -> String {
    match v {
        Value::Null => "-".into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn span(s: u64) -> String {
    match s {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {}s", s / 60, s % 60),
        s if s < 86_400 => format!("{}h {}m", s / 3600, s / 60 % 60),
        s => format!("{}d {}h", s / 86_400, s / 3600 % 24),
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Local time of a Unix second: `2026-12-27 14:03`.
fn local_time(unix: u64) -> String {
    let c = pm3_common::time::local(unix as i64);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        c.year, c.month, c.day, c.hour, c.minute
    )
}

fn since(unix: &Value) -> String {
    let Some(start) = unix.as_u64() else {
        return "-".into();
    };
    let ago = now_secs().saturating_sub(start);
    format!("{} ({} ago)", local_time(start), span(ago))
}

fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / 1024.0 / 1024.0)
}

fn quote(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:,@%+".contains(c));
    if plain {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

/// What a database adds: its build, where it listens, its data, who uses
/// it, backups, updates and logs.
fn database_rows(db: &Value, rows: &mut Vec<(&str, String)>) {
    let mut engine = text(&db["engine"]);
    if let Some(v) = db["version"].as_str() {
        engine.push_str(&format!(" {v}"));
    }
    if let Some(asked) = db["asked"].as_str() {
        engine.push_str(&format!(" (the file: {asked})"));
    }
    rows.push(("engine", engine));
    if let Some(b) = db["build"].as_str() {
        let source = db["source"].as_str().unwrap_or_default();
        rows.push(("build", format!("{b} · {source}")));
    }
    if let Some(x) = db["extensions"].as_array().filter(|x| !x.is_empty()) {
        let x: Vec<&str> = x.iter().filter_map(Value::as_str).collect();
        rows.push(("extensions", x.join(", ")));
    }
    if let Some(port) = db["port"].as_u64() {
        let listen: Vec<&str> = db["listen"]
            .as_array()
            .map(|l| l.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let tls = if db["tls"].as_bool() == Some(true) {
            " · tls"
        } else {
            ""
        };
        rows.push(("listens", format!("{} port {port}{tls}", listen.join(", "))));
    }
    let size = db["data_bytes"]
        .as_u64()
        .map(|b| format!(" ({})", mib(b)))
        .unwrap_or_default();
    rows.push(("data", format!("{}{size}", text(&db["data"]))));
    if let Some(old) = db["old_data"].as_str() {
        rows.push((
            "kept data",
            format!("{old} · drop it: pm3 db upgrade NAME --finish"),
        ));
    }
    rows.push(("os user", text(&db["os_user"])));
    let users: Vec<String> = db["used_by"]
        .as_array()
        .map(|u| {
            u.iter()
                .map(|u| {
                    let vars: Vec<&str> = u["vars"]
                        .as_array()
                        .map(|v| v.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    format!("{} ({})", text(&u["name"]), vars.join(", "))
                })
                .collect()
        })
        .unwrap_or_default();
    rows.push((
        "used by",
        if users.is_empty() {
            "- (no uses in the file)".into()
        } else {
            users.join("; ")
        },
    ));
    let backups = db["backups"].as_array().cloned().unwrap_or_default();
    if backups.is_empty() {
        rows.push((
            "backups",
            "none · add one: backup \"0 3 * * *\" in its block".into(),
        ));
    }
    for b in &backups {
        let mut row = format!("{} · {}", text(&b["schedule"]), text(&b["block"]));
        match b["last"].as_object() {
            Some(last) => {
                let at = last.get("at").and_then(Value::as_u64).unwrap_or(0);
                let ok = last.get("ok").and_then(Value::as_bool) == Some(true);
                row.push_str(&format!(
                    " · last {} {}",
                    if ok { "ok" } else { "failed" },
                    local_time(at)
                ));
                if let Some(e) = last.get("error").and_then(Value::as_str) {
                    row.push_str(&format!(": {e}"));
                }
                for s in last
                    .get("sent")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let ok = s["ok"].as_bool() == Some(true);
                    row.push_str(&format!(
                        " · → {} {}",
                        text(&s["to"]),
                        if ok { "ok" } else { "failed" }
                    ));
                }
            }
            None => row.push_str(" · not run yet"),
        }
        if b["encrypted"].as_bool() == Some(true) {
            row.push_str(" · encrypted");
        }
        rows.push(("backup", row));
    }
    rows.push((
        "update",
        format!(
            "{} · {}",
            text(&db["update"]["mode"]),
            text(&db["update"]["schedule"])
        ),
    ));
    if let Some(logs) = db["logs"].as_array() {
        let logs: Vec<&str> = logs.iter().filter_map(Value::as_str).collect();
        rows.push(("db logs", logs.join(", ")));
    }
}

fn render(info: &Value, width: usize) -> String {
    let cfg = &info["config"];
    let logs = &info["logs"];
    let mut rows: Vec<(&str, String)> = Vec::new();

    let mut status = text(&info["status"]);
    if let Some(code) = info["exit_code"].as_i64() {
        status.push_str(&format!(" (code {code})"));
    }
    rows.push(("name", text(&info["name"])));
    rows.push(("id", text(&info["id"])));
    let kind = cfg["kind"].as_str().unwrap_or("process");
    rows.push(("type", kind.to_string()));
    if let Some(project) = cfg["project"].as_str() {
        rows.push(("project", project.to_string()));
    }
    if let Some(deps) = cfg["depends_on"].as_array().filter(|d| !d.is_empty()) {
        let deps: Vec<&str> = deps.iter().filter_map(Value::as_str).collect();
        rows.push(("depends on", deps.join(", ")));
    }
    rows.push(("status", status));
    if info["database"].is_object() {
        database_rows(&info["database"], &mut rows);
    }
    rows.push(("pid", text(&info["pid"])));
    rows.push(("started", since(&info["started_at"])));
    rows.push(("restarts", text(&info["restarts"])));
    let mut last_exit = text(&info["last_exit"]);
    if let Some(sig) = info["last_signal"].as_i64() {
        last_exit = format!("killed by signal {sig}");
    }
    rows.push(("last exit", last_exit));
    if let Some(r) = info["last_restart"].as_object() {
        let at = r.get("at").and_then(Value::as_u64).unwrap_or(0);
        rows.push((
            "last restart",
            format!(
                "{} · {} ago",
                r.get("reason").and_then(Value::as_str).unwrap_or("?"),
                span(now_secs().saturating_sub(at))
            ),
        ));
    }
    let procs = info["procs"].as_u64().unwrap_or(1);
    if let Some(cpu) = info["cpu"].as_f64() {
        let mut row = format!("{cpu:.1}%");
        if procs > 1 {
            row.push_str(&format!(
                " (first process {:.1}%)",
                info["root_cpu"].as_f64().unwrap_or(0.0)
            ));
        }
        rows.push(("cpu", row));
    }
    if let Some(mem) = info["mem"].as_u64() {
        let mut row = mib(mem);
        if procs > 1 {
            row.push_str(&format!(
                " for {procs} processes (first one {})",
                mib(info["root_mem"].as_u64().unwrap_or(0))
            ));
        }
        rows.push(("memory", row));
    }
    rows.push(("user", text(&info["user"])));
    if let Some(port) = cfg["port"].as_u64() {
        let n = cfg["instances"].as_u64().unwrap_or(1);
        rows.push((
            "port",
            if kind == "cluster" && n > 1 {
                format!("{port}-{} (instance k: PORT = {port} + k)", port + n - 1)
            } else {
                port.to_string()
            },
        ));
    }
    if let Some(note) = info["port_note"].as_str() {
        rows.push(("", note.to_string()));
    }
    if let Some(instances) = info["instances"].as_array() {
        let lines: Vec<String> = instances
            .iter()
            .map(|i| {
                let k = i["facts"]["inst"].as_str().unwrap_or("0");
                let mut line = format!("{}:{k}  {}", text(&info["name"]), text(&i["status"]));
                if let Some(pid) = i["pid"].as_u64() {
                    line.push_str(&format!("  pid {pid}"));
                }
                if let Some(port) = i["facts"]["port"].as_str() {
                    line.push_str(&format!("  port {port}"));
                }
                if let Some(h) = i["facts"]["health"].as_str() {
                    line.push_str(&format!("  {h}"));
                }
                line
            })
            .collect();
        rows.push(("instances", lines.join("\n")));
    }
    if let Some(spec) = info["health_spec"].as_str() {
        let mut row = spec.to_string();
        if let Some(state) = info["facts"]["health"].as_str().filter(|s| !s.is_empty()) {
            row.push_str(&format!(" · {state}"));
        }
        if let Some(note) = info["health_note"].as_str() {
            row.push_str(&format!(" · last: {note}"));
        }
        rows.push(("health", row));
    }
    if let Some(job) = cfg["job"].as_object() {
        let get = |k: &str| job.get(k).map(text).unwrap_or_default();
        rows.push((
            "schedule",
            format!(
                "{} ({})",
                get("schedule"),
                job.get("timezone")
                    .and_then(Value::as_str)
                    .unwrap_or("server time")
            ),
        ));
        rows.push((
            "runs",
            format!(
                "{} · retries {} · concurrency {} · keeps {} runs",
                match job.get("timeout_ms").and_then(Value::as_u64) {
                    Some(ms) => format!("timeout {ms} ms"),
                    None => "no timeout".into(),
                },
                get("retries"),
                get("concurrency"),
                get("keep_runs")
            ),
        ));
    }
    if cfg["job"].is_object() {
        let facts = &info["facts"];
        let secs = |k: &str| facts[k].as_str().and_then(|s| s.parse::<u64>().ok());
        if let (Some(last), Some(at)) = (facts["job_last"].as_str(), secs("job_at")) {
            rows.push(("last run", format!("{last} · {}", local_time(at))));
        }
        let name = text(&info["name"]);
        rows.push((
            "next run",
            match secs("job_next") {
                Some(next) => local_time(next),
                None => "not scheduled (stopped)".into(),
            },
        ));
        rows.push((
            "history",
            format!("pm3 job history {name} · pm3 logs {name} --run last"),
        ));
    }
    if let Some(w) = info["timezone_warning"].as_str() {
        rows.push(("time zone", w.to_string()));
    }

    let mut command = vec![quote(&text(&cfg["exec_name"]))];
    if let Some(args) = cfg["exec_args"].as_array() {
        command.extend(args.iter().map(|a| quote(a.as_str().unwrap_or_default())));
    }
    rows.push(("command", command.join(" ")));
    rows.push(("cwd", text(&cfg["exec_dir"])));
    // Values can be secrets; show only the names.
    let env: Vec<&str> = info["env_keys"]
        .as_array()
        .map(|keys| keys.iter().filter_map(|k| k.as_str()).collect())
        .unwrap_or_default();
    rows.push((
        "env",
        if env.is_empty() {
            "- (empty environment)".into()
        } else {
            env.join(", ")
        },
    ));
    rows.push(("env file", text(&info["env_file"])));
    if let Some(file) = cfg["infra_file"].as_str() {
        rows.push(("infra file", file.into()));
        rows.push((
            "variables from",
            cfg["env_file"]
                .as_str()
                .unwrap_or("- (no env-file)")
                .to_string(),
        ));
    }
    let mut restart = format!(
        "{} (max {} quick restarts, min uptime {} ms",
        text(&cfg["restart"]["autorestart"]),
        text(&cfg["restart"]["max_restarts"]),
        text(&cfg["restart"]["min_uptime_ms"])
    );
    if let Some(ms) = cfg["restart"]["delay_ms"].as_u64().filter(|ms| *ms > 0) {
        restart.push_str(&format!(", {ms} ms before each restart"));
    }
    restart.push(')');
    rows.push(("autorestart", restart));
    if let Some(codes) = cfg["stop_exit_codes"].as_array().filter(|c| !c.is_empty()) {
        let codes: Vec<String> = codes.iter().map(|c| c.to_string()).collect();
        rows.push(("stop exit codes", codes.join(" ")));
    }
    if let Some(bytes) = cfg["max_memory"].as_u64() {
        rows.push((
            "max memory",
            format!(
                "{} (restart after 3 samples in a row above it)",
                pm3_common::config::format_size(bytes)
            ),
        ));
    }
    if let Some(cron) = cfg["cron"].as_str() {
        let next = info["next_cron"]
            .as_u64()
            .map(|t| format!(" · next {}", local_time(t)))
            .unwrap_or_default();
        rows.push(("cron", format!("{cron}{next}")));
    }
    rows.push((
        "kill timeout",
        format!("{} ms", text(&cfg["kill_timeout_ms"])),
    ));
    if cfg["log_timestamps"].as_bool() == Some(true) {
        rows.push((
            "log timestamps",
            "yes (local time at the start of each line)".into(),
        ));
    }
    rows.push(("stdout log", text(&logs["stdout"])));
    rows.push(("stderr log", text(&logs["stderr"])));
    if let Some(bytes) = logs["rotate_bytes"].as_u64() {
        rows.push((
            "log rotation",
            format!(
                "at {} MiB, keeps {} gzip archives",
                bytes / 1024 / 1024,
                text(&logs["archives"])
            ),
        ));
    }

    let mut grid =
        Grid::new(vec![Column::left(""), Column::left("").give(Give::Wrap)]).without_header();
    for (k, v) in rows {
        let value = Cell::new(v);
        let value = match k {
            "name" => value.bold(),
            "status" => value.color(match text(&info["status"]).as_str() {
                "running" => Color::Green,
                "restarting" => Color::Magenta,
                "errored" => Color::Red,
                "exited" if info["exit_code"].as_i64() != Some(0) => Color::Red,
                _ => Color::DarkGrey,
            }),
            _ => value,
        };
        grid.row(vec![Cell::new(k).color(Color::DarkGrey), value]);
    }
    grid.render(width).trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_without_env_values() {
        let info = serde_json::json!({
            "id": 3, "name": "api", "status": "running", "exit_code": null,
            "restarts": 1, "last_exit": 1, "started_at": null, "pid": 42,
            "cpu": 1.5, "mem": 10485760, "user": "app",
            "env_keys": ["PATH", "TOKEN"], "env_file": "/h/.pm3/processes/api/.env",
            "logs": {"stdout": "/h/stdout.log", "stderr": "/h/stderr.log", "rotate_bytes": 10485760, "archives": 5},
            "config": {"exec_name": "/usr/bin/node", "exec_args": ["server.js", "a b"],
                       "exec_dir": "/srv",
                       "restart": {"autorestart": true, "max_restarts": 15, "min_uptime_ms": 1000},
                       "kill_timeout_ms": 5000}
        });
        let out = ui::with_look(false, &ui::UNICODE, || render(&info, 120));
        let out = flat(&out);
        assert!(
            out.contains("command  /usr/bin/node server.js 'a b'"),
            "{out}"
        );
        assert!(
            out.contains("env  PATH, TOKEN")
                && out.contains("env file  /h/.pm3/processes/api/.env"),
            "{out}"
        );
        assert!(out.contains("at 10 MiB, keeps 5 gzip archives"), "{out}");
        assert!(out.contains("memory  10.0 MiB"), "{out}");
        let mut tree = info.clone();
        tree["procs"] = serde_json::json!(3);
        tree["root_mem"] = serde_json::json!(1048576);
        tree["last_restart"] = serde_json::json!({"reason": "cron \"0 3 * * *\"", "at": 0});
        tree["config"]["max_memory"] = serde_json::json!(524288000);
        tree["config"]["stop_exit_codes"] = serde_json::json!([0, 2]);
        let framed = ui::with_look(false, &ui::UNICODE, || render(&tree, 120));
        assert!(framed.starts_with("┌─"), "{framed}");
        let out = flat(&framed);
        for want in [
            "memory  10.0 MiB for 3 processes (first one 1.0 MiB)",
            "last restart  cron \"0 3 * * *\" · ",
            "max memory  500M",
            "stop exit codes  0 2",
        ] {
            assert!(out.contains(want), "{want} in\n{out}");
        }
    }

    /// The table as `key  value` lines, for matching.
    fn flat(table: &str) -> String {
        table
            .lines()
            .filter(|l| l.starts_with('│'))
            .map(|l| {
                let cells: Vec<&str> = l.trim_matches('│').split('│').map(str::trim).collect();
                cells.join("  ")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn long_values_wrap_inside_the_frame() {
        let info = serde_json::json!({
            "id": 1, "name": "api", "status": "running", "logs": {},
            "config": {"exec_name": "/usr/bin/python3", "exec_args": ["-m", "service.main", "--config", "/etc/service/production-settings.toml", "--workers", "8"]}
        });
        let out = ui::with_look(false, &ui::UNICODE, || render(&info, 60));
        assert!(
            out.lines()
                .all(|l| unicode_width::UnicodeWidthStr::width(l) == 60),
            "{out}"
        );
        assert!(out.contains("│ command"), "{out}");
    }
}
