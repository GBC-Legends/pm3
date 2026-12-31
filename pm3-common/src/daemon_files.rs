//! The daemon's own files in `~/.pm3`, both KDL:
//!
//! - `daemon.kdl`, written by the daemon at start, read by the CLI to find
//!   it (readable by the owner only):
//!   ```kdl
//!   port 8046
//!   token "…"
//!   ```
//! - `pm3.kdl`, the daemon's settings, written by people (optional):
//!   ```kdl
//!   port 8046
//!   env {
//!       NODE_ENV "production"
//!   }
//!   ```
//!   `env` goes into the `.env` of each process created afterwards.
//!   `api-ip` and `api-port` are read by daemons built with `http-api`.

use crate::kdl_config::{Ctx, Problem, parse_document, quote};
use std::collections::BTreeMap;

/// `daemon.kdl`.
#[derive(Debug, Clone, PartialEq)]
pub struct DaemonFile {
    pub port: u16,
    /// The base64 key of the encrypted channel.
    pub token: String,
}

impl DaemonFile {
    pub fn render(&self) -> String {
        format!(
            "// Written by the pm3 daemon at start: how the CLI finds it. Do not edit.\nport {}\ntoken {}\n",
            self.port,
            quote(&self.token)
        )
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let doc = parse_document(text).map_err(|e| e.to_string())?;
        let ctx = Ctx { text };
        let mut port = None;
        let mut token = None;
        for node in doc.nodes() {
            match node.name().value() {
                "port" => {
                    port = Some(
                        ctx.number::<u16>(node, ctx.one(node).map_err(|e| e.to_string())?, "port")
                            .map_err(|e| e.to_string())?,
                    )
                }
                "token" => token = Some(ctx.string(node).map_err(|e| e.to_string())?),
                // Written by daemons built with `http-api`.
                "api" => {}
                other => return Err(format!("unknown setting '{other}'")),
            }
        }
        Ok(Self {
            port: port.filter(|p| *p != 0).ok_or("no port")?,
            token: token.ok_or("no token")?,
        })
    }
}

/// `pm3.kdl`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settings {
    /// The CLI channel's port on 127.0.0.1; default 8046, or any free one.
    pub port: Option<u16>,
    pub api_ip: Option<String>,
    pub api_port: Option<u16>,
    /// Variables every new process starts with.
    pub env: BTreeMap<String, String>,
    pub disk: crate::watch::DiskLimits,
    /// All logs of pm3 together, archives included (bytes).
    pub logs_max_total: Option<u64>,
    pub notify: Vec<crate::watch::Channel>,
    pub metrics: crate::watch::MetricsExport,
    /// Rules for every entity, unless its project or itself says otherwise.
    pub alerts: crate::watch::AlertRules,
}

pub(crate) const KEYS: &[&str] = &[
    "port",
    "api-ip",
    "api-port",
    "env",
    "disk",
    "logs-max-total",
    "notify",
    "metrics",
    "alerts",
];

impl Settings {
    pub fn parse(text: &str) -> Result<Self, Vec<Problem>> {
        let doc = parse_document(text).map_err(|e| vec![e])?;
        let ctx = Ctx { text };
        let mut out = Settings::default();
        let mut problems = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for node in doc.nodes() {
            let key = node.name().value();
            if !KEYS.contains(&key) {
                let mut msg = format!("unknown setting '{key}'");
                if let Some(near) = crate::suggest::closest(key, KEYS.iter().copied()) {
                    msg.push_str(&format!(" (did you mean '{near}'?)"));
                }
                msg.push_str(&format!("; settings: {}", KEYS.join(", ")));
                problems.push(ctx.err(node, msg));
                continue;
            }
            if key != "notify" && !seen.insert(key) {
                problems.push(ctx.err(node, format!("'{key}' is given twice")));
                continue;
            }
            let result = match key {
                "disk" => {
                    out.disk = crate::watch::parse_disk(&ctx, node, &mut problems);
                    Ok(())
                }
                "logs-max-total" => ctx.string(node).and_then(|t| {
                    crate::config::parse_size(&t)
                        .map(|b| out.logs_max_total = Some(b))
                        .map_err(|e| ctx.err(node, format!("logs-max-total: {e}")))
                }),
                "notify" => crate::watch::parse_channel(&ctx, node).map(|c| out.notify.push(c)),
                "metrics" => {
                    out.metrics = crate::watch::parse_metrics(&ctx, node, &mut problems);
                    Ok(())
                }
                "alerts" => {
                    out.alerts = crate::watch::parse_rules(&ctx, node, &mut problems);
                    Ok(())
                }
                "port" | "api-port" => ctx
                    .one(node)
                    .and_then(|v| ctx.number::<u16>(node, v, key))
                    .map(|p| {
                        if key == "port" {
                            out.port = Some(p);
                        } else {
                            out.api_port = Some(p);
                        }
                    }),
                "api-ip" => ctx.string(node).map(|ip| out.api_ip = Some(ip)),
                _ => {
                    for var in node.children().map(|c| c.nodes()).unwrap_or_default() {
                        match ctx.string(var) {
                            Ok(v) => {
                                let k = var.name().value().to_string();
                                if let Err(e) = crate::config::validate_env(&k, &v) {
                                    problems.push(ctx.err(var, e));
                                }
                                out.env.insert(k, v);
                            }
                            Err(e) => problems.push(e),
                        }
                    }
                    Ok(())
                }
            };
            if let Err(e) = result {
                problems.push(e);
            }
        }
        if problems.is_empty() {
            Ok(out)
        } else {
            Err(problems)
        }
    }

    /// What `pm3.env` (pm3 0.6 and before) said, in this form.
    pub fn from_dotenv(vars: &BTreeMap<String, String>) -> Result<Self, String> {
        let mut out = Settings::default();
        for (k, v) in vars {
            let port = || {
                v.trim()
                    .parse::<u16>()
                    .map_err(|_| format!("{k}={v} is not a port"))
            };
            match k.as_str() {
                "PM3_PORT" => out.port = Some(port()?),
                "PM3_API_PORT" => out.api_port = Some(port()?),
                "PM3_IP" => out.api_ip = Some(v.clone()),
                k if k.starts_with("PM3_") => {}
                _ => {
                    out.env.insert(k.clone(), v.clone());
                }
            }
        }
        Ok(out)
    }

    pub fn render(&self) -> String {
        let mut out = String::from(
            "// Settings of this account's pm3 daemon; restart it after a change.\n\
             // port: the CLI channel on 127.0.0.1. env: variables every new process starts with.\n",
        );
        if let Some(p) = self.port {
            out.push_str(&format!("port {p}\n"));
        }
        if let Some(ip) = &self.api_ip {
            out.push_str(&format!("api-ip {}\n", quote(ip)));
        }
        if let Some(p) = self.api_port {
            out.push_str(&format!("api-port {p}\n"));
        }
        if !self.env.is_empty() {
            out.push_str("env {\n");
            for (k, v) in &self.env {
                out.push_str(&format!("    {} {}\n", quote(k), quote(v)));
            }
            out.push_str("}\n");
        }
        if self.disk != crate::watch::DiskLimits::default() {
            out.push_str(&format!(
                "disk {{ warn {}; free {}; critical {} }}\n",
                self.disk.warn, self.disk.free, self.disk.critical
            ));
        }
        if let Some(b) = self.logs_max_total {
            out.push_str(&format!("logs-max-total \"{}M\"\n", (b >> 20).max(1)));
        }
        for c in &self.notify {
            out.push_str(&format!("notify {}", quote(&c.kind)));
            for (k, v) in &c.props {
                out.push_str(&format!(" {k}={}", quote(v)));
            }
            out.push('\n');
        }
        if !self.metrics.is_empty() {
            out.push_str("metrics {\n");
            for t in self.metrics.tiers.iter().flatten() {
                out.push_str(&format!("    {}\n", t.render()));
            }
            if let Some(a) = &self.metrics.prometheus {
                out.push_str(&format!("    prometheus {}\n", quote(a)));
            }
            for (k, p) in [
                ("otlp", &self.metrics.otlp),
                ("victoria", &self.metrics.victoria),
            ] {
                if let Some(p) = p {
                    out.push_str(&format!("    {k} {}", quote(&p.url)));
                    if let Some(h) = &p.headers_env {
                        out.push_str(&format!(" headers-env={}", quote(h)));
                    }
                    out.push_str(&format!(
                        " interval=\"{}\"\n",
                        crate::watch::short_duration(p.interval_ms)
                    ));
                }
            }
            out.push_str("}\n");
        }
        out.push_str(&self.alerts.render(""));
        out
    }
}

/// `~/.pm3/projects/NAME.kdl`: what a project had at its last `pm3 up`.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectManifest {
    pub name: String,
    pub file: std::path::PathBuf,
    pub entities: Vec<String>,
    /// The instances of each cluster, as the file says.
    pub instances: Vec<(String, u32)>,
}

impl ProjectManifest {
    pub fn render(&self) -> String {
        let entities: Vec<String> = self.entities.iter().map(|e| quote(e)).collect();
        let mut out = format!(
            "// Written by `pm3 up`: the project as it was last brought up.\nproject {} {{\n    file {}\n    entities {}\n",
            quote(&self.name),
            quote(&self.file.to_string_lossy()),
            entities.join(" ")
        );
        for (name, n) in &self.instances {
            out.push_str(&format!("    instances {} {n}\n", quote(name)));
        }
        out.push_str("}\n");
        out
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let doc = parse_document(text).map_err(|e| e.to_string())?;
        let ctx = Ctx { text };
        let [node] = doc.nodes() else {
            return Err("a project file of ~/.pm3/projects holds one project".into());
        };
        let name = ctx
            .entries(node, &[])
            .map_err(|e| e.to_string())?
            .first()
            .and_then(|v| v.as_string())
            .ok_or("the project has no name")?
            .to_string();
        let mut file = None;
        let mut entities = Vec::new();
        let mut instances = Vec::new();
        for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
            match child.name().value() {
                "instances" => {
                    let args = ctx.args(child, &[]).map_err(|e| e.to_string())?;
                    match (
                        args.first().and_then(|v| v.as_string()),
                        args.get(1).and_then(|v| v.as_integer()),
                    ) {
                        (Some(name), Some(n)) if args.len() == 2 => instances.push((
                            name.to_string(),
                            u32::try_from(n).map_err(|_| "instances out of range")?,
                        )),
                        _ => return Err("instances takes a name and a number".into()),
                    }
                }
                "file" => file = Some(ctx.string(child).map_err(|e| e.to_string())?.into()),
                "entities" => {
                    entities = ctx
                        .args(child, &[])
                        .map_err(|e| e.to_string())?
                        .iter()
                        .filter_map(|v| v.as_string().map(str::to_string))
                        .collect()
                }
                other => return Err(format!("unknown setting '{other}'")),
            }
        }
        Ok(Self {
            name,
            file: file.ok_or("the project has no file")?,
            entities,
            instances,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn manifests_round_trip() {
        let m = ProjectManifest {
            name: "shop".into(),
            file: "/srv/shop/infra.pm3.kdl".into(),
            entities: vec!["api".into(), "web".into()],
            instances: vec![("web".into(), 4)],
        };
        assert_eq!(ProjectManifest::parse(&m.render()).unwrap(), m);
    }

    use super::*;

    #[test]
    fn daemon_file_round_trips() {
        let f = DaemonFile {
            port: 8046,
            token: "AAAA".into(),
        };
        assert_eq!(DaemonFile::parse(&f.render()).unwrap(), f);
        assert!(DaemonFile::parse("port 0\ntoken \"x\"").is_err());
        assert!(DaemonFile::parse("port 1").is_err());
    }

    #[test]
    fn settings_from_pm3_env_and_back() {
        let vars: BTreeMap<String, String> = [
            ("PM3_PORT", "9000"),
            ("NODE_ENV", "production"),
            ("A B", "x"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let s = Settings::from_dotenv(&vars).unwrap();
        assert_eq!(s.port, Some(9000));
        assert_eq!(s.env["NODE_ENV"], "production");
        assert_eq!(Settings::parse(&s.render()).unwrap(), s);
        let err = Settings::parse("prt 1\nport 2\nport 3\n").unwrap_err();
        assert_eq!(err.len(), 2, "{err:?}");
        assert!(err[0].message.contains("did you mean 'port'"), "{err:?}");
    }
}
