//! Metrics export, as `metrics { }` of `pm3.kdl` says:
//!
//! - `prometheus "127.0.0.1:9846"`: `GET /metrics` in the Prometheus text
//!   format (loopback unless written otherwise);
//! - `victoria "http://vm:8428"`: the same text pushed to
//!   `/api/v1/import/prometheus` every `interval`;
//! - `otlp "https://otel:4318"`: OTLP/HTTP JSON pushed to `/v1/metrics`.
//!
//! `headers-env` names a variable (in `~/.pm3/.env` or the daemon's
//! environment) of the form `key1=value1,key2=value2`, as
//! `OTEL_EXPORTER_OTLP_HEADERS`.

use pm3_common::watch::Push;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// One copy of an entity, as the runner saw it last.
#[derive(Debug, Clone)]
pub struct Sample {
    pub name: String,
    pub project: Option<String>,
    pub kind: String,
    pub instance: Option<String>,
    pub status: &'static str,
    pub up: bool,
    pub cpu: f64,
    pub mem: u64,
    pub restarts: u32,
    pub uptime_s: u64,
}

static SNAPSHOT: Mutex<Vec<Sample>> = Mutex::new(Vec::new());

/// Whether anything is exported: the runner takes snapshots only then.
pub fn wanted() -> bool {
    crate::daemon_config::settings().metrics.exports()
}

pub fn set_snapshot(all: Vec<Sample>) {
    if let Ok(mut g) = SNAPSHOT.lock() {
        *g = all;
    }
}

fn snapshot() -> Vec<Sample> {
    SNAPSHOT.lock().map(|g| g.clone()).unwrap_or_default()
}

fn esc(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

fn labels(s: &Sample) -> String {
    let mut l = format!("name=\"{}\"", esc(&s.name));
    if let Some(p) = &s.project {
        l.push_str(&format!(",project=\"{}\"", esc(p)));
    }
    l.push_str(&format!(",kind=\"{}\"", esc(&s.kind)));
    if let Some(i) = &s.instance {
        l.push_str(&format!(",instance_index=\"{}\"", esc(i)));
    }
    l
}

/// The database backups: (name, unix s of the newest good one).
fn backups() -> Vec<(String, i64)> {
    #[cfg(feature = "backups")]
    {
        crate::databases::runtimes()
            .into_iter()
            .filter(|rt| !rt.settings.backups.is_empty())
            .filter_map(|rt| {
                crate::databases::backup::records(&rt.state)
                    .into_iter()
                    .filter(|r| r.ok)
                    .map(|r| r.at)
                    .max()
                    .map(|at| (rt.name.clone(), at))
            })
            .collect()
    }
    #[cfg(not(feature = "backups"))]
    Vec::new()
}

/// The Prometheus text format.
pub fn prometheus_text() -> String {
    let all = snapshot();
    let mut out = String::new();
    let mut family = |name: &str, kind: &str, help: &str, rows: Vec<(String, String)>| {
        out.push_str(&format!("# HELP {name} {help}\n# TYPE {name} {kind}\n"));
        for (l, v) in rows {
            if l.is_empty() {
                out.push_str(&format!("{name} {v}\n"));
            } else {
                out.push_str(&format!("{name}{{{l}}} {v}\n"));
            }
        }
    };
    family(
        "pm3_info",
        "gauge",
        "The pm3 daemon.",
        vec![(
            format!("version=\"{}\"", env!("CARGO_PKG_VERSION")),
            "1".into(),
        )],
    );
    family(
        "pm3_up",
        "gauge",
        "1 when the entity runs (or the database is ready).",
        all.iter()
            .map(|s| (labels(s), (s.up as u8).to_string()))
            .collect(),
    );
    family(
        "pm3_status",
        "gauge",
        "1 for the status the entity is in.",
        all.iter()
            .map(|s| (format!("{},status=\"{}\"", labels(s), s.status), "1".into()))
            .collect(),
    );
    family(
        "pm3_cpu_percent",
        "gauge",
        "CPU of the process tree, percent of one core.",
        all.iter()
            .filter(|s| s.up)
            .map(|s| (labels(s), format!("{:.2}", s.cpu)))
            .collect(),
    );
    family(
        "pm3_memory_bytes",
        "gauge",
        "Resident memory of the process tree.",
        all.iter()
            .filter(|s| s.up)
            .map(|s| (labels(s), s.mem.to_string()))
            .collect(),
    );
    family(
        "pm3_restarts_total",
        "counter",
        "Restarts since the entity was created or reset.",
        all.iter()
            .map(|s| (labels(s), s.restarts.to_string()))
            .collect(),
    );
    family(
        "pm3_uptime_seconds",
        "gauge",
        "Seconds since the process started.",
        all.iter()
            .filter(|s| s.up)
            .map(|s| (labels(s), s.uptime_s.to_string()))
            .collect(),
    );
    family(
        "pm3_backup_last_success_timestamp_seconds",
        "gauge",
        "Unix time of the newest good backup of a database.",
        backups()
            .into_iter()
            .map(|(n, at)| (format!("name=\"{}\"", esc(&n)), at.to_string()))
            .collect(),
    );
    if let Some(server) = crate::metrics::server::snapshot() {
        family(
            "pm3_server_cpu_percent",
            "gauge",
            "CPU of the whole server: all cores make 100.",
            vec![(String::new(), format!("{:.2}", server.cpu_percent))],
        );
        family(
            "pm3_server_memory_bytes",
            "gauge",
            "Memory of the server in use (total less available), and its total.",
            vec![
                ("kind=\"used\"".into(), server.mem_used.to_string()),
                ("kind=\"total\"".into(), server.mem_total.to_string()),
            ],
        );
        family(
            "pm3_server_disk_used_bytes",
            "gauge",
            "Used space of each disk of the server.",
            server
                .disks
                .iter()
                .map(|d| (format!("mount=\"{}\"", esc(&d.mount)), d.used.to_string()))
                .collect(),
        );
        family(
            "pm3_server_disk_size_bytes",
            "gauge",
            "Size of each disk of the server.",
            server
                .disks
                .iter()
                .map(|d| (format!("mount=\"{}\"", esc(&d.mount)), d.total.to_string()))
                .collect(),
        );
    }
    let notices = crate::notices::active();
    family(
        "pm3_notices",
        "gauge",
        "What needs attention, by level (pm3 ls shows them).",
        ["info", "warn", "critical"]
            .iter()
            .map(|l| {
                (
                    format!("level=\"{l}\""),
                    notices
                        .iter()
                        .filter(|n| n.level.as_str() == *l)
                        .count()
                        .to_string(),
                )
            })
            .collect(),
    );
    out
}

/// OTLP/HTTP JSON of the snapshot.
fn otlp_json() -> String {
    let now = (pm3_common::time::now_unix_ms() as u128 * 1_000_000).to_string();
    let attrs = |s: &Sample| {
        let mut a = vec![
            serde_json::json!({"key": "pm3.name", "value": {"stringValue": s.name}}),
            serde_json::json!({"key": "pm3.kind", "value": {"stringValue": s.kind}}),
        ];
        if let Some(p) = &s.project {
            a.push(serde_json::json!({"key": "pm3.project", "value": {"stringValue": p}}));
        }
        if let Some(i) = &s.instance {
            a.push(serde_json::json!({"key": "pm3.instance", "value": {"stringValue": i}}));
        }
        a
    };
    let all = snapshot();
    let gauge = |name: &str, unit: &str, f: &dyn Fn(&Sample) -> Option<serde_json::Value>| {
        let points: Vec<_> = all
            .iter()
            .filter_map(|s| {
                let mut p = serde_json::json!({ "attributes": attrs(s), "timeUnixNano": now });
                let v = f(s)?;
                if v.is_f64() {
                    p["asDouble"] = v;
                } else {
                    p["asInt"] = serde_json::Value::String(v.to_string());
                }
                Some(p)
            })
            .collect();
        serde_json::json!({ "name": name, "unit": unit, "gauge": { "dataPoints": points } })
    };
    let restarts: Vec<_> = all
        .iter()
        .map(|s| {
            serde_json::json!({
                "attributes": attrs(s), "timeUnixNano": now, "asInt": s.restarts.to_string()
            })
        })
        .collect();
    let mut metrics = vec![
        gauge("pm3.up", "1", &|s| Some((s.up as u8).into())),
        gauge("pm3.cpu", "%", &|s| s.up.then(|| s.cpu.into())),
        gauge("pm3.memory", "By", &|s| s.up.then(|| s.mem.into())),
        gauge("pm3.uptime", "s", &|s| s.up.then(|| s.uptime_s.into())),
        serde_json::json!({
            "name": "pm3.restarts",
            "unit": "1",
            "sum": { "aggregationTemporality": 2, "isMonotonic": true, "dataPoints": restarts }
        }),
    ];
    if let Some(server) = crate::metrics::server::snapshot() {
        let one = |name: &str, unit: &str, v: serde_json::Value| {
            let mut p = serde_json::json!({ "timeUnixNano": now });
            if v.is_f64() {
                p["asDouble"] = v;
            } else {
                p["asInt"] = serde_json::Value::String(v.to_string());
            }
            serde_json::json!({ "name": name, "unit": unit, "gauge": { "dataPoints": [p] } })
        };
        metrics.push(one(
            "pm3.server.cpu",
            "%",
            (server.cpu_percent as f64).into(),
        ));
        metrics.push(one("pm3.server.memory.used", "By", server.mem_used.into()));
        metrics.push(one(
            "pm3.server.memory.total",
            "By",
            server.mem_total.into(),
        ));
        let disks: Vec<_> = server
            .disks
            .iter()
            .map(|d| {
                serde_json::json!({
                    "attributes": [{"key": "pm3.mount", "value": {"stringValue": d.mount}}],
                    "timeUnixNano": now,
                    "asInt": d.used.to_string(),
                })
            })
            .collect();
        metrics.push(serde_json::json!({
            "name": "pm3.server.disk.used", "unit": "By", "gauge": { "dataPoints": disks }
        }));
    }
    serde_json::json!({
        "resourceMetrics": [{
            "resource": { "attributes": [
                {"key": "service.name", "value": {"stringValue": "pm3"}},
                {"key": "host.name", "value": {"stringValue": crate::alerts::host()}},
            ]},
            "scopeMetrics": [{
                "scope": { "name": "pm3", "version": env!("CARGO_PKG_VERSION") },
                "metrics": metrics,
            }]
        }]
    })
    .to_string()
}

/// `key1=value1,key2=value2` from the variable `headers-env` names.
fn headers(p: &Push) -> Vec<(String, String)> {
    let Some(var) = &p.headers_env else {
        return Vec::new();
    };
    let Some(text) = crate::alerts::secret(var) else {
        eprintln!("[pm3] metrics: {var} is not set; pushing without headers");
        return Vec::new();
    };
    text.split(',')
        .filter_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            Some((k.trim().to_string(), v.trim().to_string()))
        })
        .collect()
}

fn endpoint(base: &str, path: &str) -> String {
    if base.trim_end_matches('/').ends_with(path) {
        base.to_string()
    } else {
        format!("{}{path}", base.trim_end_matches('/'))
    }
}

fn push_every(p: Push, what: &'static str) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(p.interval_ms.max(1000)));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // The first tick is now: the runner has no snapshot yet.
        tick.tick().await;
        let mut fails = 0u32;
        loop {
            tick.tick().await;
            let (url, ctype, body) = match what {
                "otlp" => (
                    endpoint(&p.url, "/v1/metrics"),
                    "application/json",
                    otlp_json(),
                ),
                _ => (
                    endpoint(&p.url, "/api/v1/import/prometheus"),
                    "text/plain",
                    prometheus_text(),
                ),
            };
            let r = crate::http::post(
                &url,
                ctype,
                &headers(&p),
                body.as_bytes(),
                Duration::from_secs(10),
            )
            .await;
            let error = match r {
                Ok(a) if a.ok() => None,
                Ok(a) => Some(format!("{} {}", a.status, a.body.trim())),
                Err(e) => Some(format!("{e:#}")),
            };
            let key = format!("metrics:{what}");
            match error {
                None => {
                    if fails >= 2 {
                        crate::notices::clear(&key);
                    }
                    fails = 0;
                }
                Some(e) => {
                    fails += 1;
                    if fails == 1 {
                        eprintln!("[pm3] metrics to {what} failed: {e}");
                    }
                    // One miss is a blip; two in a row is worth a notice.
                    if fails < 2 {
                        continue;
                    }
                    crate::notices::raise(
                        &key,
                        "pm3",
                        crate::notices::Level::Warn,
                        &format!("metrics are not reaching {what}: {e}"),
                        Some("check metrics { } in ~/.pm3/pm3.kdl"),
                    );
                }
            }
        }
    });
}

/// Serves `GET /metrics` on `addr`.
async fn serve(addr: String) {
    let listener = match tokio::net::TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(e) => {
            crate::notices::raise(
                "metrics:prometheus",
                "pm3",
                crate::notices::Level::Warn,
                &format!("cannot serve metrics on {addr}: {e}"),
                Some("choose another address: metrics { prometheus \"127.0.0.1:9846\" }"),
            );
            return;
        }
    };
    println!("[pm3] metrics for Prometheus: http://{addr}/metrics");
    loop {
        let Ok((mut s, _)) = listener.accept().await else {
            continue;
        };
        tokio::spawn(async move {
            let mut buf = vec![0u8; 2048];
            let n = match tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf)).await {
                Ok(Ok(n)) => n,
                _ => return,
            };
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req.split_whitespace().nth(1).unwrap_or("");
            let get = req.starts_with("GET ");
            let (status, ctype, body) =
                if get && (path == "/metrics" || path.starts_with("/metrics?")) {
                    (
                        "200 OK",
                        "text/plain; version=0.0.4; charset=utf-8",
                        prometheus_text(),
                    )
                } else {
                    ("404 Not Found", "text/plain", "GET /metrics\n".to_string())
                };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(head.as_bytes()).await;
            let _ = s.write_all(body.as_bytes()).await;
            let _ = s.shutdown().await;
        });
    }
}

/// Starts what `metrics { }` asks for (once, at daemon start).
pub fn start() {
    let m = crate::daemon_config::settings().metrics.clone();
    if let Some(addr) = m.prometheus {
        tokio::spawn(serve(addr));
    }
    if let Some(p) = m.victoria {
        push_every(p, "victoria");
    }
    if let Some(p) = m.otlp {
        push_every(p, "otlp");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_otlp() {
        set_snapshot(vec![Sample {
            name: "api".into(),
            project: Some("shop".into()),
            kind: "cluster".into(),
            instance: Some("1".into()),
            status: "running",
            up: true,
            cpu: 12.5,
            mem: 1024,
            restarts: 2,
            uptime_s: 60,
        }]);
        let t = prometheus_text();
        assert!(
            t.contains(r#"pm3_memory_bytes{name="api",project="shop",kind="cluster",instance_index="1"} 1024"#),
            "{t}"
        );
        assert!(t.contains("# TYPE pm3_restarts_total counter"), "{t}");
        let j: serde_json::Value = serde_json::from_str(&otlp_json()).unwrap();
        let m = &j["resourceMetrics"][0]["scopeMetrics"][0]["metrics"];
        assert_eq!(m[1]["gauge"]["dataPoints"][0]["asDouble"], 12.5);
        assert_eq!(m[4]["sum"]["dataPoints"][0]["asInt"], "2");
        assert_eq!(
            endpoint("http://vm:8428/", "/api/v1/import/prometheus"),
            "http://vm:8428/api/v1/import/prometheus"
        );
        assert_eq!(
            endpoint("https://o/v1/metrics", "/v1/metrics"),
            "https://o/v1/metrics"
        );
    }
}
