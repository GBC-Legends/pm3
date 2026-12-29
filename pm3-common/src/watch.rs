//! What the daemon watches and where it reports, as `pm3.kdl` (and a
//! project's `alerts` blocks) say: disk limits, the total size of logs,
//! alert channels, alert rules and the export of metrics.
//!
//! ```kdl
//! disk { warn 85; free 92; critical 97 }
//! logs-max-total "1G"
//! notify "telegram" token-env="TG_TOKEN" chat="-100123"
//! notify "slack" webhook-env="SLACK_URL"
//! notify "webhook" url-env="HOOK_URL"
//! metrics {
//!     prometheus "127.0.0.1:9846"
//!     otlp "https://otel.example.com:4318" headers-env="OTEL_HEADERS" interval="15s"
//!     victoria "http://vm.example.com:8428" interval="15s"
//! }
//! alerts {
//!     memory "900M" for="5m"
//!     cpu "90%" for="10m"
//!     restarts 5 in="10m"
//!     disk "90%"
//!     backup-age "26h"
//! }
//! ```
//!
//! Secrets (`*-env`) are names of variables, read from `~/.pm3/.env` (or
//! the daemon's environment) when a message is sent; never values here.

use crate::config::{parse_duration_ms, parse_size};
use crate::kdl_config::{Ctx, Problem};
use kdl::{KdlNode, KdlValue};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Disk use, in percent, at which pm3 warns, frees space, and stops
/// writing backups locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskLimits {
    pub warn: u8,
    pub free: u8,
    pub critical: u8,
}

impl Default for DiskLimits {
    fn default() -> Self {
        Self {
            warn: 85,
            free: 92,
            critical: 97,
        }
    }
}

/// The total of all pm3 logs, archives included, unless `logs-max-total`.
pub const DEFAULT_LOGS_MAX_TOTAL: u64 = 1 << 30;

/// One alert channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    /// `telegram`, `slack` or `webhook`.
    pub kind: String,
    /// `token-env`, `chat`, `webhook-env`, `url-env`.
    pub props: BTreeMap<String, String>,
}

pub const CHANNEL_KINDS: &[&str] = &["telegram", "slack", "webhook"];

impl Channel {
    fn required(kind: &str) -> &'static [&'static str] {
        match kind {
            "telegram" => &["token-env", "chat"],
            "slack" => &["webhook-env"],
            _ => &["url-env"],
        }
    }

    /// `telegram`, `slack #ops`: how it is named in messages and `pm3 notify test`.
    pub fn label(&self) -> String {
        match self.props.get("chat") {
            Some(c) => format!("{} {c}", self.kind),
            None => self.kind.clone(),
        }
    }
}

/// Where metrics are pushed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Push {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers_env: Option<String>,
    pub interval_ms: u64,
}

pub const DEFAULT_PUSH_INTERVAL_MS: u64 = 15_000;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetricsExport {
    /// `127.0.0.1:9846`: where `GET /metrics` is served.
    pub prometheus: Option<String>,
    pub otlp: Option<Push>,
    pub victoria: Option<Push>,
}

impl MetricsExport {
    pub fn is_empty(&self) -> bool {
        self.prometheus.is_none() && self.otlp.is_none() && self.victoria.is_none()
    }
}

/// Alert rules of the daemon, a project or one entity.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AlertRules {
    /// Bytes, for this long (ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<(u64, u64)>,
    /// Percent of one core, for this long (ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<(f64, u64)>,
    /// Restarts within this long (ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restarts: Option<(u32, u64)>,
    /// Percent of the disk a database's data is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<u8>,
    /// No good backup for this long (ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_age: Option<u64>,
}

pub const RULES: &[&str] = &["memory", "cpu", "restarts", "disk", "backup-age"];

impl AlertRules {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `self`, with what it does not say taken from `outer`.
    pub fn over(&self, outer: &AlertRules) -> AlertRules {
        AlertRules {
            memory: self.memory.or(outer.memory),
            cpu: self.cpu.or(outer.cpu),
            restarts: self.restarts.or(outer.restarts),
            disk: self.disk.or(outer.disk),
            backup_age: self.backup_age.or(outer.backup_age),
        }
    }

    /// As KDL, for the files pm3 writes.
    pub fn render(&self, indent: &str) -> String {
        let mut out = String::new();
        let dur = short_duration;
        if let Some((b, f)) = self.memory {
            out.push_str(&format!(
                "{indent}    memory \"{}M\" for=\"{}\"\n",
                (b >> 20).max(1),
                dur(f)
            ));
        }
        if let Some((p, f)) = self.cpu {
            out.push_str(&format!("{indent}    cpu \"{p}%\" for=\"{}\"\n", dur(f)));
        }
        if let Some((n, i)) = self.restarts {
            out.push_str(&format!("{indent}    restarts {n} in=\"{}\"\n", dur(i)));
        }
        if let Some(p) = self.disk {
            out.push_str(&format!("{indent}    disk \"{p}%\"\n"));
        }
        if let Some(a) = self.backup_age {
            out.push_str(&format!("{indent}    backup-age \"{}\"\n", dur(a)));
        }
        if out.is_empty() {
            return String::new();
        }
        format!("{indent}alerts {{\n{out}{indent}}}\n")
    }
}

/// `300000` → `5m`: the largest unit that divides it.
pub fn short_duration(ms: u64) -> String {
    for (unit, size) in [
        ("d", 86_400_000),
        ("h", 3_600_000),
        ("m", 60_000),
        ("s", 1_000),
    ] {
        if ms >= size && ms.is_multiple_of(size) {
            return format!("{}{unit}", ms / size);
        }
    }
    format!("{ms}ms")
}

fn text_of(v: &KdlValue) -> Option<String> {
    if let Some(s) = v.as_string() {
        return Some(s.to_string());
    }
    v.as_integer().map(|n| n.to_string())
}

fn percent(ctx: &Ctx, node: &KdlNode, v: &KdlValue, what: &str) -> Result<f64, Problem> {
    let t = text_of(v).ok_or_else(|| ctx.err(node, format!("{what} must be like \"90%\"")))?;
    let n: f64 = t.trim().trim_end_matches('%').parse().map_err(|_| {
        ctx.err(
            node,
            format!("{what}: '{t}' is not a percentage like \"90%\""),
        )
    })?;
    if !(1.0..=100.0).contains(&n) && what != "cpu" {
        return Err(ctx.err(node, format!("{what} must be from 1% to 100%")));
    }
    if n <= 0.0 {
        return Err(ctx.err(node, format!("{what} must be above 0%")));
    }
    Ok(n)
}

fn duration_prop(
    ctx: &Ctx,
    node: &KdlNode,
    key: &str,
    default: Option<u64>,
) -> Result<u64, Problem> {
    match Ctx::property(node, key) {
        Some(v) => {
            let t = v
                .as_string()
                .ok_or_else(|| ctx.err(node, format!("{key}= must be a duration like \"5m\"")))?;
            parse_duration_ms(t).map_err(|e| ctx.err(node, format!("{key}=: {e}")))
        }
        None => default
            .ok_or_else(|| ctx.err(node, format!("'{}' needs {key}=\"…\"", node.name().value()))),
    }
}

/// An `alerts { … }` block.
pub(crate) fn parse_rules(ctx: &Ctx, node: &KdlNode, problems: &mut Vec<Problem>) -> AlertRules {
    let mut r = AlertRules::default();
    if !node.entries().is_empty() {
        problems.push(ctx.err(
            node,
            "alerts takes a block: alerts { memory \"900M\" for=\"5m\" }",
        ));
    }
    let Some(children) = node.children() else {
        return r;
    };
    let mut seen = std::collections::HashSet::new();
    for c in children.nodes() {
        let key = c.name().value();
        if !seen.insert(key) {
            problems.push(ctx.err(c, format!("'{key}' is given twice")));
            continue;
        }
        let one = |props: &[&str]| -> Result<&KdlValue, Problem> {
            match ctx.args(c, props)?.as_slice() {
                [v] => Ok(*v),
                _ => Err(ctx.err(c, format!("'{key}' takes one value"))),
            }
        };
        let res: Result<(), Problem> = (|| {
            match key {
                "memory" => {
                    let v = one(&["for"])?;
                    let t = text_of(v)
                        .ok_or_else(|| ctx.err(c, "memory must be a size like \"900M\""))?;
                    let b = parse_size(&t).map_err(|e| ctx.err(c, format!("memory: {e}")))?;
                    r.memory = Some((b, duration_prop(ctx, c, "for", Some(0))?));
                }
                "cpu" => {
                    let v = one(&["for"])?;
                    r.cpu = Some((
                        percent(ctx, c, v, "cpu")?,
                        duration_prop(ctx, c, "for", Some(0))?,
                    ));
                }
                "restarts" => {
                    let v = one(&["in"])?;
                    let n = ctx.number::<u32>(c, v, "restarts")?;
                    if n == 0 {
                        return Err(ctx.err(c, "restarts must be 1 or more"));
                    }
                    r.restarts = Some((n, duration_prop(ctx, c, "in", None)?));
                }
                "disk" => {
                    let v = one(&[])?;
                    r.disk = Some(percent(ctx, c, v, "disk")? as u8);
                }
                "backup-age" => {
                    let v = one(&[])?;
                    let t = v
                        .as_string()
                        .ok_or_else(|| ctx.err(c, "backup-age must be a duration like \"26h\""))?;
                    r.backup_age = Some(
                        parse_duration_ms(t).map_err(|e| ctx.err(c, format!("backup-age: {e}")))?,
                    );
                }
                other => {
                    let mut msg = format!("alerts has no rule '{other}'");
                    if let Some(near) = crate::suggest::closest(other, RULES.iter().copied()) {
                        msg.push_str(&format!(" (did you mean '{near}'?)"));
                    }
                    msg.push_str(&format!("; rules: {}", RULES.join(", ")));
                    return Err(ctx.err(c, msg));
                }
            }
            Ok(())
        })();
        if let Err(e) = res {
            problems.push(e);
        }
    }
    r
}

/// `disk { warn 85; free 92; critical 97 }`.
pub(crate) fn parse_disk(ctx: &Ctx, node: &KdlNode, problems: &mut Vec<Problem>) -> DiskLimits {
    let mut d = DiskLimits::default();
    for c in node.children().map(|c| c.nodes()).unwrap_or_default() {
        let key = c.name().value();
        let v = match ctx.one(c).and_then(|v| percent(ctx, c, v, key)) {
            Ok(v) => v as u8,
            Err(e) => {
                problems.push(e);
                continue;
            }
        };
        match key {
            "warn" => d.warn = v,
            "free" => d.free = v,
            "critical" => d.critical = v,
            other => problems.push(ctx.err(
                c,
                format!("disk has no '{other}'; it has: warn, free, critical"),
            )),
        }
    }
    if !(d.warn < d.free && d.free < d.critical) {
        problems.push(ctx.err(
            node,
            format!(
                "disk: warn ({}) < free ({}) < critical ({}) is needed",
                d.warn, d.free, d.critical
            ),
        ));
    }
    d
}

/// `notify "telegram" token-env="TG_TOKEN" chat="…"`.
pub(crate) fn parse_channel(ctx: &Ctx, node: &KdlNode) -> Result<Channel, Problem> {
    let props = ["token-env", "chat", "webhook-env", "url-env"];
    let args = ctx.args(node, &props)?;
    let kind = match args.as_slice() {
        [v] => v
            .as_string()
            .ok_or_else(|| ctx.err(node, "notify takes the kind of channel as a string"))?,
        _ => {
            return Err(ctx.err(
                node,
                "notify takes one kind: \"telegram\", \"slack\" or \"webhook\"",
            ));
        }
    };
    if !CHANNEL_KINDS.contains(&kind) {
        return Err(ctx.err(
            node,
            format!("notify \"{kind}\": the kinds are telegram, slack and webhook"),
        ));
    }
    let mut out = BTreeMap::new();
    for e in node.entries() {
        if let Some(n) = e.name() {
            let v = text_of(e.value())
                .ok_or_else(|| ctx.err(node, format!("{}= must be a string", n.value())))?;
            if n.value().ends_with("-env") && !crate::database::valid_env_name(&v) {
                return Err(ctx.err(
                    node,
                    format!("{}=\"{v}\" must name a variable, like TG_TOKEN; the value goes in ~/.pm3/.env", n.value()),
                ));
            }
            out.insert(n.value().to_string(), v);
        }
    }
    for need in Channel::required(kind) {
        if !out.contains_key(*need) {
            return Err(ctx.err(node, format!("notify \"{kind}\" needs {need}=\"…\"")));
        }
    }
    for k in out.keys() {
        if !Channel::required(kind).contains(&k.as_str()) {
            return Err(ctx.err(node, format!("notify \"{kind}\" has no {k}=")));
        }
    }
    Ok(Channel {
        kind: kind.to_string(),
        props: out,
    })
}

/// `metrics { prometheus …; otlp …; victoria … }`.
pub(crate) fn parse_metrics(
    ctx: &Ctx,
    node: &KdlNode,
    problems: &mut Vec<Problem>,
) -> MetricsExport {
    let mut m = MetricsExport::default();
    for c in node.children().map(|c| c.nodes()).unwrap_or_default() {
        let key = c.name().value();
        let res: Result<(), Problem> = (|| {
            match key {
                "prometheus" => {
                    let a = ctx.string(c)?;
                    a.parse::<std::net::SocketAddr>().map_err(|_| {
                        ctx.err(
                            c,
                            format!(
                                "prometheus \"{a}\" must be an address like \"127.0.0.1:9846\""
                            ),
                        )
                    })?;
                    m.prometheus = Some(a);
                }
                "otlp" | "victoria" => {
                    let args = ctx.args(c, &["headers-env", "interval"])?;
                    let url = match args.as_slice() {
                        [v] => v.as_string().map(str::to_string),
                        _ => None,
                    }
                    .ok_or_else(|| ctx.err(c, format!("{key} takes one URL")))?;
                    if !(url.starts_with("https://") || url.starts_with("http://")) {
                        return Err(
                            ctx.err(c, format!("{key} \"{url}\" must be an http(s):// URL"))
                        );
                    }
                    let headers_env = match Ctx::property(c, "headers-env") {
                        Some(v) => Some(
                            v.as_string()
                                .filter(|s| crate::database::valid_env_name(s))
                                .ok_or_else(|| ctx.err(c, "headers-env= must name a variable"))?
                                .to_string(),
                        ),
                        None => None,
                    };
                    let interval_ms =
                        duration_prop(ctx, c, "interval", Some(DEFAULT_PUSH_INTERVAL_MS))?;
                    if interval_ms < 1000 {
                        return Err(ctx.err(c, "interval= must be 1s or more"));
                    }
                    let p = Push {
                        url,
                        headers_env,
                        interval_ms,
                    };
                    if key == "otlp" {
                        m.otlp = Some(p);
                    } else {
                        m.victoria = Some(p);
                    }
                }
                other => {
                    return Err(ctx.err(
                        c,
                        format!("metrics has no '{other}'; it has: prometheus, otlp, victoria"),
                    ));
                }
            }
            Ok(())
        })();
        if let Err(e) = res {
            problems.push(e);
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use crate::daemon_files::Settings;

    #[test]
    fn watch_settings_are_read() {
        let s = Settings::parse(
            r#"
disk { warn 80; free 90; critical 95 }
logs-max-total "2G"
notify "telegram" token-env="TG_TOKEN" chat="-100"
notify "webhook" url-env="HOOK"
metrics {
    prometheus "127.0.0.1:9846"
    otlp "https://otel.example.com:4318" headers-env="OTEL_HEADERS" interval="30s"
}
alerts {
    memory "900M" for="5m"
    cpu "90%" for="10m"
    restarts 5 in="10m"
    disk "90%"
    backup-age "26h"
}
"#,
        )
        .unwrap();
        assert_eq!(s.disk.critical, 95);
        assert_eq!(s.logs_max_total, Some(2 << 30));
        assert_eq!(s.notify.len(), 2);
        assert_eq!(s.metrics.prometheus.as_deref(), Some("127.0.0.1:9846"));
        assert_eq!(s.metrics.otlp.as_ref().unwrap().interval_ms, 30_000);
        assert_eq!(s.alerts.memory, Some((900 << 20, 300_000)));
        assert_eq!(s.alerts.restarts, Some((5, 600_000)));
        assert_eq!(s.alerts.backup_age, Some(26 * 3_600_000));
        let again = Settings::parse(&s.render()).unwrap();
        assert_eq!(again, s);

        for (bad, says) in [
            (
                "disk { warn 95; free 90; critical 97 }",
                "warn (95) < free (90)",
            ),
            ("notify \"telegram\" chat=\"1\"", "needs token-env"),
            ("notify \"sms\"", "the kinds are"),
            (
                "notify \"slack\" webhook-env=\"https://hooks\"",
                "must name a variable",
            ),
            (
                "alerts { memroy \"1G\" for=\"1m\" }",
                "did you mean 'memory'",
            ),
            ("alerts { restarts 5 }", "needs in="),
            ("metrics { otlp \"otel:4318\" }", "http(s)://"),
        ] {
            let e = Settings::parse(bad).unwrap_err();
            let all: Vec<String> = e.iter().map(|p| p.to_string()).collect();
            assert!(all.join(" ").contains(says), "{bad}: {all:?}");
        }
    }
}
