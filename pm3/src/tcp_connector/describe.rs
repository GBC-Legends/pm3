use crate::tcp_connector::{Result, send_command};
use crate::ui;
use pm3_common::protocol::{Command, ErrorReport};
use serde_json::Value;

/// `pm3 describe <id|name>`: status, definition and log locations of one process.
pub fn describe_program(target: String) -> Result<()> {
    let reply = send_command(Command::Describe { target })?;
    let info: Value = serde_json::from_str(&reply)
        .map_err(|e| ErrorReport::new("unexpected reply from the daemon").detail("cause", e))?;
    if ui::json() {
        println!("{info}");
    } else {
        println!("{}", render(&info));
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

fn since(unix: &Value) -> String {
    let Some(start) = unix.as_u64() else {
        return "-".into();
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(start);
    let ago = now.saturating_sub(start);
    let ago = match ago {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {}s", s / 60, s % 60),
        s if s < 86_400 => format!("{}h {}m", s / 3600, s / 60 % 60),
        s => format!("{}d {}h", s / 86_400, s / 3600 % 24),
    };
    format!("{start} (unix), {ago} ago")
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

fn render(info: &Value) -> String {
    let cfg = &info["config"];
    let logs = &info["logs"];
    let mut rows: Vec<(&str, String)> = Vec::new();

    let mut status = text(&info["status"]);
    if let Some(code) = info["exit_code"].as_i64() {
        status.push_str(&format!(" (code {code})"));
    }
    rows.push(("name", text(&info["name"])));
    rows.push(("id", text(&info["id"])));
    rows.push(("status", status));
    rows.push(("pid", text(&info["pid"])));
    rows.push(("started", since(&info["started_at"])));
    rows.push(("restarts", text(&info["restarts"])));
    rows.push(("last exit code", text(&info["last_exit"])));
    if let Some(cpu) = info["cpu"].as_f64() {
        rows.push(("cpu", format!("{cpu:.1}%")));
    }
    if let Some(mem) = info["mem"].as_u64() {
        rows.push(("memory", format!("{:.1} MiB", mem as f64 / 1024.0 / 1024.0)));
    }
    rows.push(("user", text(&info["user"])));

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
    rows.push((
        "autorestart",
        format!(
            "{} (max {} quick restarts, min uptime {} ms)",
            text(&cfg["restart"]["autorestart"]),
            text(&cfg["restart"]["max_restarts"]),
            text(&cfg["restart"]["min_uptime_ms"])
        ),
    ));
    rows.push((
        "kill timeout",
        format!("{} ms", text(&cfg["kill_timeout_ms"])),
    ));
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

    let width = rows.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
    rows.iter()
        .map(|(k, v)| format!("{}  {v}", ui::dim(format!("{k:>width$}"))))
        .collect::<Vec<_>>()
        .join("\n")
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
        let out = render(&info);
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
    }
}
