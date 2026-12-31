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
//!     tier "1s" keep="24h"
//!     tier "1m" keep="30d"
//!     tier "15m" keep="400d"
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

/// `metrics { }` of `pm3.kdl`: the tiers of the history and the export.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetricsExport {
    /// The tiers of every entity's history and the server's, unless an
    /// entity says otherwise; `None`: [`DEFAULT_TIERS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tiers: Option<Vec<Tier>>,
    /// `127.0.0.1:9846`: where `GET /metrics` is served.
    pub prometheus: Option<String>,
    pub otlp: Option<Push>,
    pub victoria: Option<Push>,
}

impl MetricsExport {
    pub fn is_empty(&self) -> bool {
        self.tiers.is_none() && !self.exports()
    }

    /// Whether metrics go anywhere.
    pub fn exports(&self) -> bool {
        self.prometheus.is_some() || self.otlp.is_some() || self.victoria.is_some()
    }

    pub fn tiers(&self) -> &[Tier] {
        self.tiers.as_deref().unwrap_or(&DEFAULT_TIERS)
    }
}

/// One tier of the metrics history: a point (average and maximum) every
/// `step_s` seconds, kept for `keep_s` seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tier {
    pub step_s: u32,
    pub keep_s: u64,
}

impl Tier {
    pub const fn slots(&self) -> u64 {
        self.keep_s / self.step_s as u64
    }

    /// Bytes it takes in a metrics file: 10 a point at 1 s, 18 above.
    pub const fn bytes(&self) -> u64 {
        self.slots() * if self.step_s == 1 { 10 } else { 18 }
    }

    /// `tier "1s" keep="24h"`.
    pub fn render(&self) -> String {
        format!(
            "tier \"{}\" keep=\"{}\"",
            short_duration(self.step_s as u64 * 1000),
            keep_text(self.keep_s)
        )
    }

    /// `1s/24h`.
    pub fn label(&self) -> String {
        format!(
            "{}/{}",
            short_duration(self.step_s as u64 * 1000),
            keep_text(self.keep_s)
        )
    }
}

/// `24h` rather than `1d`; `30d` from two days up.
fn keep_text(secs: u64) -> String {
    if secs <= 86_400 && secs.is_multiple_of(3600) {
        format!("{}h", secs / 3600)
    } else {
        short_duration(secs * 1000)
    }
}

/// Seconds for a day, minutes for 30 days, 15 minutes for 400 days.
pub const DEFAULT_TIERS: [Tier; 3] = [
    Tier {
        step_s: 1,
        keep_s: 86_400,
    },
    Tier {
        step_s: 60,
        keep_s: 30 * 86_400,
    },
    Tier {
        step_s: 900,
        keep_s: 400 * 86_400,
    },
];
pub const MAX_TIERS: usize = 4;
/// The largest step: a point counts its seconds in 16 bits.
pub const MAX_TIER_STEP_S: u32 = 43_200;
/// Points one tier keeps at most: 400 days of seconds.
pub const MAX_TIER_POINTS: u64 = 34_560_000;
/// A metrics file above this size per copy is worth a warning.
pub const LARGE_METRICS_FILE: u64 = 100 << 20;

/// The size of a metrics file with these tiers.
pub fn metrics_file_bytes(tiers: &[Tier]) -> u64 {
    64 + tiers.iter().map(Tier::bytes).sum::<u64>()
}

/// `1s/24h, 1m/30d, 15m/400d`.
pub fn tiers_label(tiers: &[Tier]) -> String {
    tiers.iter().map(Tier::label).collect::<Vec<_>>().join(", ")
}

/// The rules for a list of tiers.
pub fn validate_tiers(tiers: &[Tier]) -> Result<(), String> {
    if tiers.is_empty() || tiers.len() > MAX_TIERS {
        return Err(format!("metrics takes 1 to {MAX_TIERS} tiers"));
    }
    for (i, t) in tiers.iter().enumerate() {
        let name = t.label();
        if t.step_s == 0 || t.step_s > MAX_TIER_STEP_S {
            return Err(format!("tier {name}: the step must be from 1s to 12h"));
        }
        if t.keep_s < t.step_s as u64 || !t.keep_s.is_multiple_of(t.step_s as u64) {
            return Err(format!(
                "tier {name}: keep= must be a whole number of steps"
            ));
        }
        if t.slots() > MAX_TIER_POINTS {
            return Err(format!(
                "tier {name}: at most {MAX_TIER_POINTS} points a tier (400 days of seconds); use a longer step"
            ));
        }
        if let Some(prev) = i.checked_sub(1).map(|p| tiers[p]) {
            if t.step_s <= prev.step_s || !t.step_s.is_multiple_of(prev.step_s) {
                return Err(format!(
                    "tier {name}: each step must be a multiple of the one before ({})",
                    short_duration(prev.step_s as u64 * 1000)
                ));
            }
            if t.keep_s <= prev.keep_s {
                return Err(format!(
                    "tier {name}: each tier must keep longer than the one before ({})",
                    keep_text(prev.keep_s)
                ));
            }
            if prev.keep_s < t.step_s as u64 {
                return Err(format!(
                    "tier {}: keep at least one step of the next tier ({})",
                    prev.label(),
                    short_duration(t.step_s as u64 * 1000)
                ));
            }
        }
    }
    Ok(())
}

/// One `tier "1m" keep="30d"` line.
fn parse_tier(ctx: &Ctx, c: &KdlNode) -> Result<Tier, Problem> {
    let args = ctx.args(c, &["keep"])?;
    let step = match args.as_slice() {
        [v] => v.as_string(),
        _ => None,
    }
    .ok_or_else(|| {
        ctx.err(
            c,
            "tier takes a step and keep=, like tier \"1m\" keep=\"30d\"",
        )
    })?;
    let step_ms = parse_duration_ms(step).map_err(|e| ctx.err(c, format!("tier: {e}")))?;
    let keep_ms = duration_prop(ctx, c, "keep", None)?;
    if !step_ms.is_multiple_of(1000) || !keep_ms.is_multiple_of(1000) {
        return Err(ctx.err(c, "tier: whole seconds only"));
    }
    let step_s = u32::try_from(step_ms / 1000)
        .map_err(|_| ctx.err(c, "tier: the step must be from 1s to 12h"))?;
    Ok(Tier {
        step_s,
        keep_s: keep_ms / 1000,
    })
}

/// The `tier` lines of a `metrics { }` block, checked; `None` when it has none.
fn finish_tiers(
    ctx: &Ctx,
    node: &KdlNode,
    tiers: Vec<Tier>,
    problems: &mut Vec<Problem>,
) -> Option<Vec<Tier>> {
    if tiers.is_empty() {
        return None;
    }
    match validate_tiers(&tiers) {
        Ok(()) => Some(tiers),
        Err(e) => {
            problems.push(ctx.err(node, format!("metrics: {e}")));
            None
        }
    }
}

/// An entity's `metrics { tier … }`.
pub(crate) fn parse_entity_metrics(ctx: &Ctx, node: &KdlNode) -> Result<Vec<Tier>, Problem> {
    if !node.entries().is_empty() {
        return Err(ctx.err(
            node,
            "metrics takes a block: metrics { tier \"1s\" keep=\"24h\" }",
        ));
    }
    let mut tiers = Vec::new();
    for c in node.children().map(|c| c.nodes()).unwrap_or_default() {
        match c.name().value() {
            "tier" => tiers.push(parse_tier(ctx, c)?),
            other => {
                return Err(ctx.err(
                    c,
                    format!(
                        "an entity's metrics has no '{other}'; it has: tier (the export is set in pm3.kdl)"
                    ),
                ));
            }
        }
    }
    let mut problems = Vec::new();
    match finish_tiers(ctx, node, tiers, &mut problems) {
        Some(t) => Ok(t),
        None => Err(problems
            .pop()
            .unwrap_or_else(|| ctx.err(node, "metrics { } needs at least one tier"))),
    }
}

/// `metrics { tier "1s" keep="365d"; tier "15m" keep="400d" }`, on one line.
pub fn render_entity_metrics(tiers: &[Tier]) -> String {
    let inner: Vec<String> = tiers.iter().map(Tier::render).collect();
    format!("{{ {} }}", inner.join("; "))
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
    let mut tiers = Vec::new();
    for c in node.children().map(|c| c.nodes()).unwrap_or_default() {
        let key = c.name().value();
        let res: Result<(), Problem> = (|| {
            match key {
                "tier" => tiers.push(parse_tier(ctx, c)?),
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
                        format!(
                            "metrics has no '{other}'; it has: tier, prometheus, otlp, victoria"
                        ),
                    ));
                }
            }
            Ok(())
        })();
        if let Err(e) = res {
            problems.push(e);
        }
    }
    m.tiers = finish_tiers(ctx, node, tiers, problems);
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
    tier "1s" keep="365d"
    tier "1h" keep="400d"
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
        assert_eq!(
            s.metrics.tiers(),
            [
                super::Tier {
                    step_s: 1,
                    keep_s: 365 * 86_400
                },
                super::Tier {
                    step_s: 3600,
                    keep_s: 400 * 86_400
                }
            ]
        );
        assert_eq!(
            super::metrics_file_bytes(s.metrics.tiers()),
            64 + 315_360_000 + 9600 * 18
        );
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
            ("metrics { tier \"1m\" }", "needs keep="),
            (
                "metrics { tier \"1s\" keep=\"1d\"; tier \"1m\" keep=\"1d\" }",
                "1m/24h",
            ),
            (
                "metrics { tier \"1m\" keep=\"90s\" }",
                "whole number of steps",
            ),
            (
                "metrics { tier \"1m\" keep=\"1d\"; tier \"90s\" keep=\"2d\" }",
                "multiple of the one before",
            ),
            (
                "metrics { tier \"1s\" keep=\"1d\"; tier \"1m\" keep=\"1d\" }",
                "keep longer than the one before",
            ),
            (
                "metrics { tier \"1s\" keep=\"500d\" }",
                "400 days of seconds",
            ),
            ("metrics { tier \"1d\" keep=\"1000d\" }", "from 1s to 12h"),
            ("metrics { tier \"500ms\" keep=\"1h\" }", "whole seconds"),
            ("metrics { teir \"1s\" keep=\"1h\" }", "it has: tier"),
        ] {
            let e = Settings::parse(bad).unwrap_err();
            let all: Vec<String> = e.iter().map(|p| p.to_string()).collect();
            assert!(all.join(" ").contains(says), "{bad}: {all:?}");
        }
    }
}
