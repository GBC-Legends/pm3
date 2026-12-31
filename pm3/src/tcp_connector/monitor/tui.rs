use crate::models::process::ProcessStatus;
use crate::tcp_connector::{decode_reply_line, open_command_stream, send_command};
use pm3_common::protocol::{BatchReply, Command, ErrorReport, ServerSnapshot};

use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    symbols::Marker,
    text::{Line, Span},
    widgets::{Axis, Block, Borders, Chart, Clear, Dataset, GraphType, Paragraph},
};
use serde_json::Value;
use unicode_width::UnicodeWidthChar;

use std::{
    collections::{BTreeMap, HashSet},
    io::{BufRead, ErrorKind, Result, stdout},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self},
    time::{Duration, Instant},
};

// Palette. Truecolor, picked to stay readable on both pure black and dark grey terminals.
const BRAND: Color = Color::Rgb(151, 132, 255);
const BRAND_BG: Color = Color::Rgb(104, 83, 223);
const SELECTED_BG: Color = Color::Rgb(38, 34, 70);
const BORDER: Color = Color::Rgb(62, 66, 78);
const DIM: Color = Color::Rgb(127, 133, 146);
const FAINT: Color = Color::Rgb(84, 89, 101);
const TEXT: Color = Color::Rgb(214, 217, 224);
const CYAN: Color = Color::Rgb(103, 232, 249);
const GREEN: Color = Color::Rgb(74, 222, 128);
const AMBER: Color = Color::Rgb(251, 191, 36);
const RED: Color = Color::Rgb(248, 113, 113);

/// Colours for process names when logs of every process are shown together.
const NAME_COLORS: [Color; 6] = [
    BRAND,
    CYAN,
    GREEN,
    AMBER,
    Color::Rgb(244, 114, 182),
    Color::Rgb(96, 165, 250),
];

const MAX_LOG_ENTRIES: usize = 1000;
const LOG_BACKLOG_LINES: u64 = 200;
/// The key of the `server` row: the server's own history.
const SERVER_KEY: u64 = u64::MAX;
/// Columns that continuation rows of a wrapped log line are indented by.
const WRAP_INDENT: usize = 2;
/// How long a flash message stays in the footer.
const FLASH_OK: Duration = Duration::from_secs(4);
const FLASH_ERR: Duration = Duration::from_secs(8);

/// Footer hints, most important first; the ones that do not fit are dropped from the end.
const FOOTER_HINTS: [(&str, &str); 9] = [
    ("?", "help"),
    ("t", "window"),
    ("/", "filter"),
    ("e", "streams"),
    ("o", "sort"),
    ("s", "stop"),
    ("r", "restart"),
    ("d", "delete"),
    ("q", "quit"),
];

/// Rows of the help overlay: a key column and what it does. An empty key starts a section.
const HELP_ROWS: [(&str, &str); 22] = [
    ("", "Processes"),
    (
        "↑ k / ↓ j",
        "select the previous / next process (server is the first row)",
    ),
    ("Enter → ←", "show / hide the instances of a cluster"),
    ("o", "sort: id → cpu → memory → name"),
    ("s", "stop the selected process (asks y/n)"),
    ("r", "restart the selected process (asks y/n)"),
    ("d", "delete the selected process (asks y/n)"),
    ("t", "charts: live → hour → day → 30 days → year"),
    ("1 - 5", "charts: live, hour, day, 30 days, year"),
    ("", "Logs"),
    ("/", "filter lines (Enter applies, Esc clears)"),
    ("e", "streams: both → stdout only → stderr only"),
    ("a", "this process / all processes"),
    ("w", "wrap long lines on / off"),
    ("c", "clear the log buffer"),
    ("PgUp / PgDn", "scroll a page up / down"),
    ("g Home", "jump to the oldest line"),
    ("G End", "follow live output"),
    ("", "General"),
    ("?", "show / hide this help"),
    ("Esc", "clear the filter, or quit when none"),
    ("q  Ctrl+C", "quit"),
];

/// The time the charts cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Window {
    /// The last minute, second by second.
    #[default]
    Live,
    Hour,
    Day,
    Month,
    Year,
}

impl Window {
    const ALL: [Window; 5] = [
        Window::Live,
        Window::Hour,
        Window::Day,
        Window::Month,
        Window::Year,
    ];

    fn secs(self) -> u64 {
        match self {
            Window::Live => 60,
            Window::Hour => 3600,
            Window::Day => 86_400,
            Window::Month => 30 * 86_400,
            Window::Year => 365 * 86_400,
        }
    }

    /// Seconds a point: 60 to 150 points a chart. The daemon reads the
    /// tier that has them (seconds, minutes, 15 minutes) and groups them.
    fn step(self) -> u32 {
        match self {
            Window::Live => 1,
            Window::Hour => 30,
            Window::Day => 600,
            Window::Month => 6 * 3600,
            Window::Year => 3 * 86_400,
        }
    }

    /// How often the whole window is fetched again; live takes only the
    /// new seconds every second.
    fn refresh(self) -> Duration {
        Duration::from_secs(match self {
            Window::Live => 1,
            Window::Hour => 5,
            Window::Day => 30,
            Window::Month | Window::Year => 300,
        })
    }

    fn label(self) -> &'static str {
        match self {
            Window::Live => "live",
            Window::Hour => "1h",
            Window::Day => "24h",
            Window::Month => "30d",
            Window::Year => "1y",
        }
    }

    fn axis(self) -> [&'static str; 3] {
        match self {
            Window::Live => ["-60s", "-30s", "now"],
            Window::Hour => ["-1h", "-30m", "now"],
            Window::Day => ["-24h", "-12h", "now"],
            Window::Month => ["-30d", "-15d", "now"],
            Window::Year => ["-1y", "-6mo", "now"],
        }
    }

    fn next(self) -> Self {
        let i = Self::ALL.iter().position(|w| *w == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
}

/// Which output streams the log panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamView {
    Both,
    Stdout,
    Stderr,
}

impl StreamView {
    fn next(self) -> Self {
        match self {
            Self::Both => Self::Stdout,
            Self::Stdout => Self::Stderr,
            Self::Stderr => Self::Both,
        }
    }

    fn label(self) -> Option<&'static str> {
        match self {
            Self::Both => None,
            Self::Stdout => Some("stdout only"),
            Self::Stderr => Some("stderr only"),
        }
    }

    fn shows(self, entry: &LogEntry) -> bool {
        match self {
            Self::Both => true,
            Self::Stdout => !entry.stderr,
            Self::Stderr => entry.stderr,
        }
    }
}

/// Order of the process list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortKey {
    Id,
    Cpu,
    Mem,
    Name,
}

impl SortKey {
    fn next(self) -> Self {
        match self {
            Self::Id => Self::Cpu,
            Self::Cpu => Self::Mem,
            Self::Mem => Self::Name,
            Self::Name => Self::Id,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Id => "id",
            Self::Cpu => "cpu ↓",
            Self::Mem => "mem ↓",
            Self::Name => "name",
        }
    }
}

/// Sorts processes by `key`; CPU and memory put the busiest first and processes
/// that are not running last. Ties keep id order so rows do not jump around.
fn sort_processes(list: &mut [ProcessInfo], key: SortKey) {
    let live = |p: &ProcessInfo| matches!(p.status, ProcessStatus::Running);
    match key {
        SortKey::Id => list.sort_by_key(|p| p.id),
        SortKey::Cpu => list.sort_by(|a, b| {
            let cpu = |p: &ProcessInfo| if live(p) { p.cpu.unwrap_or(0.0) } else { -1.0 };
            cpu(b).total_cmp(&cpu(a)).then(a.id.cmp(&b.id))
        }),
        SortKey::Mem => list.sort_by(|a, b| {
            let mem = |p: &ProcessInfo| if live(p) { p.mem } else { None };
            mem(b).cmp(&mem(a)).then(a.id.cmp(&b.id))
        }),
        SortKey::Name => list.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.id.cmp(&b.id))
        }),
    }
}

/// An applied log filter: the text as typed, and its lowercase form for matching.
#[derive(Debug, Clone)]
struct LogFilter {
    text: String,
    lower: String,
}

impl LogFilter {
    /// `None` for an empty filter, which shows everything.
    fn new(text: &str) -> Option<Self> {
        let text = text.trim();
        (!text.is_empty()).then(|| Self {
            text: text.to_string(),
            lower: text.to_lowercase(),
        })
    }
}

/// Case-insensitive substring test; `needle_lower` must already be lowercase.
fn contains_ci(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let (h, n) = (haystack.as_bytes(), needle_lower.as_bytes());
        return h.len() >= n.len()
            && h.windows(n.len())
                .any(|w| w.iter().zip(n).all(|(a, b)| a.to_ascii_lowercase() == *b));
    }
    haystack.to_lowercase().contains(needle_lower)
}

/// Whether a log entry is shown under the current stream view and filter.
/// Notices from the monitor itself are always shown.
fn log_visible(entry: &LogEntry, view: StreamView, filter: Option<&LogFilter>) -> bool {
    entry.notice || (view.shows(entry) && filter.is_none_or(|f| contains_ci(&entry.text, &f.lower)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActionKind {
    Stop,
    Restart,
    Delete,
}

/// A stop/restart/delete waiting for its y/n answer, or running.
#[derive(Debug, Clone)]
struct PendingAction {
    kind: ActionKind,
    /// What the daemon is told: `3`, or `3:1` for one instance.
    target: String,
    /// How the prompt names it: `api (3)`, `web:1 (3:1)`.
    subject: String,
}

impl PendingAction {
    fn command(&self) -> Command {
        let targets = vec![self.target.clone()];
        match self.kind {
            ActionKind::Stop => Command::Stop { targets },
            ActionKind::Restart => Command::Restart { targets },
            ActionKind::Delete => Command::Delete { targets },
        }
    }

    fn subject(&self) -> String {
        self.subject.clone()
    }

    fn question(&self) -> String {
        let verb = match self.kind {
            ActionKind::Stop => "Stop",
            ActionKind::Restart => "Restart",
            ActionKind::Delete => "Delete",
        };
        format!("{verb} {}?", self.subject())
    }

    fn progress(&self) -> String {
        let verb = match self.kind {
            ActionKind::Stop => "stopping",
            ActionKind::Restart => "restarting",
            ActionKind::Delete => "deleting",
        };
        format!("{verb} {}...", self.subject())
    }

    fn done(&self) -> String {
        let past = match self.kind {
            ActionKind::Stop => "stopped",
            ActionKind::Restart => "restarted",
            ActionKind::Delete => "deleted",
        };
        format!("{} {past}", self.subject())
    }

    fn failed(&self, error: &str) -> String {
        let verb = match self.kind {
            ActionKind::Stop => "stop",
            ActionKind::Restart => "restart",
            ActionKind::Delete => "delete",
        };
        format!("{verb} {} failed: {error}", self.subject())
    }
}

/// What keys currently do.
#[derive(Debug, Clone)]
enum Mode {
    Normal,
    Help,
    /// Typing a log filter; holds the text typed so far.
    Filter(String),
    /// Waiting for y/n.
    Confirm(PendingAction),
}

/// Finds a failure in the reply of a stop/restart/delete: a target of the
/// `BatchReply` that carries an error, an `ERR` line, or (for replies in some
/// other JSON shape) an `"ok": false` or `error` field anywhere in the body.
fn reply_error(reply: &str) -> Option<ErrorReport> {
    let body = reply.trim();
    if let Some(rest) = body.strip_prefix("ERR") {
        return Some(ErrorReport::from_reply(rest));
    }
    let body = body.strip_prefix("OK").map_or(body, str::trim_start);
    if let Ok(batch) = serde_json::from_str::<BatchReply>(body) {
        return batch.results.into_iter().find_map(|r| r.error);
    }
    let value: Value = serde_json::from_str(body).ok()?;
    json_failure(&value, 0).map(ErrorReport::new)
}

/// Log panel lines for a failed action: what failed, then the report's facts and hints.
fn report_lines(headline: &str, report: &ErrorReport) -> Vec<String> {
    let mut lines = vec![format!("× {headline}")];
    lines.extend(report.details.iter().map(|(k, v)| format!("    {k}: {v}")));
    lines.extend(report.hints.iter().map(|h| format!("    hint: {h}")));
    lines
}

fn json_failure(value: &Value, depth: usize) -> Option<String> {
    if depth > 4 {
        return None;
    }
    match value {
        Value::Object(obj) => {
            let not_ok = obj.get("ok").and_then(Value::as_bool) == Some(false);
            let error = ["error", "err"].iter().find_map(|k| {
                obj.get(*k)
                    .filter(|v| !v.is_null() && v != &&Value::Bool(false))
            });
            if not_ok || error.is_some() {
                return Some(json_message(value).unwrap_or_else(|| "failed".to_string()));
            }
            obj.values().find_map(|v| json_failure(v, depth + 1))
        }
        Value::Array(items) => items.iter().find_map(|v| json_failure(v, depth + 1)),
        _ => None,
    }
}

/// The human-readable message of a JSON error object, if it has one.
fn json_message(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(first_line(s)).filter(|s| !s.is_empty()),
        Value::Object(obj) => ["error", "err", "message", "msg", "reason"]
            .iter()
            .find_map(|k| obj.get(*k).and_then(json_message)),
        _ => None,
    }
}

fn first_line(text: &str) -> String {
    text.trim().lines().next().unwrap_or("").trim().to_string()
}

#[derive(Debug, Clone, Default)]
struct ProcessInfo {
    id: u64,
    name: String,
    status: ProcessStatus,
    pid: Option<u32>,
    uptime: Option<u64>,
    cpu: Option<f32>,
    mem: Option<u64>,
    user: Option<String>,
    exit_code: Option<i32>,
    restarts: Option<u32>,
    /// process, job or cluster.
    kind: String,
    project: Option<String>,
    /// The instance of a cluster (0 otherwise) and how many it has.
    instance: u32,
    instances: u32,
    port: Option<u16>,
    health: Option<String>,
}

impl ProcessInfo {
    fn is_cluster(&self) -> bool {
        self.kind == "cluster" || self.instances > 1
    }

    /// The daemon's key for this copy: its metrics, its log lines.
    fn key(&self) -> u64 {
        instance_key(self.id, self.instance)
    }

    /// `web:2` for an instance of a cluster, the name otherwise.
    fn display_name(&self) -> String {
        if self.is_cluster() {
            format!("{}:{}", self.name, self.instance)
        } else {
            self.name.clone()
        }
    }

    /// Not running as it should: shown even inside a folded cluster.
    fn troubled(&self) -> bool {
        self.status != ProcessStatus::Running || self.health.as_deref() == Some("unhealthy")
    }

    fn failed(&self) -> bool {
        matches!(self.status, ProcessStatus::Errored)
            || (self.status == ProcessStatus::Exited && self.exit_code.is_some_and(|c| c != 0))
            || self.health.as_deref() == Some("unhealthy")
    }
}

/// The daemon's key of instance `k` of entity `id` (as `instance_key` there).
fn instance_key(id: u64, k: u32) -> u64 {
    if k == 0 {
        id
    } else {
        id | (u64::from(k) << 40)
    }
}

/// The selected row: its key, its process (or cluster summed up), and a
/// cluster's (running, total) instances.
type Selected<'a> = (RowKey, &'a ProcessInfo, Option<(usize, usize)>);

/// What a row of the list stands for: an entity (a whole cluster when
/// `instance` is None) or one instance of a cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct RowKey {
    id: u64,
    instance: Option<u32>,
}

impl RowKey {
    /// The target the daemon understands: `3` or `3:1`.
    fn target(&self) -> String {
        match self.instance {
            Some(k) => format!("{}:{k}", self.id),
            None => self.id.to_string(),
        }
    }
}

/// A row of the process list, drawn like `pm3 ls`: project headings, then
/// entities on branches, then the instances of a cluster one level down.
#[derive(Debug, Clone)]
enum Row {
    Heading {
        project: Option<String>,
        running: usize,
        total: usize,
        failed: bool,
    },
    Item {
        key: RowKey,
        /// `├─ `, `│  └─ `: the branches before the name.
        branch: String,
        /// The process, or a cluster's instances summed up.
        info: Box<ProcessInfo>,
        /// A cluster: (running, total) instances.
        copies: Option<(usize, usize)>,
    },
}

/// One entity's copies summed up: CPU, memory and restarts added, the
/// longest uptime, running when any copy runs.
fn summary(copies: &[&ProcessInfo]) -> ProcessInfo {
    let mut out = copies[0].clone();
    if copies.len() == 1 && !out.is_cluster() {
        return out;
    }
    let running: Vec<_> = copies
        .iter()
        .filter(|c| c.status == ProcessStatus::Running)
        .collect();
    out.instance = 0;
    out.pid = None;
    out.exit_code = None;
    out.port = copies.iter().filter_map(|c| c.port).min();
    out.restarts = Some(copies.iter().filter_map(|c| c.restarts).sum());
    out.uptime = running.iter().filter_map(|c| c.uptime).max();
    out.health = None;
    if running.is_empty() {
        out.cpu = None;
        out.mem = None;
        out.status = copies[0].status.clone();
    } else {
        out.cpu = Some(running.iter().filter_map(|c| c.cpu).sum());
        out.mem = Some(running.iter().filter_map(|c| c.mem).sum());
        out.status = ProcessStatus::Running;
    }
    out
}

/// The list's rows. Projects of two or more entities by name, each under
/// its heading; then, without a heading or branches, the entities of
/// one-entity projects (named `project/name` when the names differ) and
/// those without a project, as `pm3 ls` shows them. Entities by `sort`,
/// instances by number. A cluster's instances show when it is in
/// `expanded`, and always when in trouble.
fn tree_rows(procs: &[ProcessInfo], sort: SortKey, expanded: &HashSet<u64>) -> Vec<Row> {
    let mut entities: Vec<Vec<&ProcessInfo>> = Vec::new();
    for p in procs {
        match entities.iter_mut().find(|e| e[0].id == p.id) {
            Some(e) => e.push(p),
            None => entities.push(vec![p]),
        }
    }
    for e in &mut entities {
        e.sort_by_key(|p| p.instance);
    }
    let mut heads: Vec<ProcessInfo> = entities.iter().map(|e| summary(e)).collect();
    sort_processes(&mut heads, sort);

    // `None`: the plain rows after the projects with a heading.
    let group = |h: &ProcessInfo| -> Option<String> {
        let project = h.project.as_ref()?;
        let size = heads
            .iter()
            .filter(|o| o.project.as_ref() == Some(project))
            .count();
        (size > 1).then(|| project.clone())
    };
    let mut projects: Vec<Option<String>> = Vec::new();
    for h in &heads {
        let g = group(h);
        if !projects.contains(&g) {
            projects.push(g);
        }
    }
    projects.sort_by(|a, b| match (a, b) {
        (Some(a), Some(b)) => a.cmp(b),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });

    let mut rows = Vec::new();
    for project in projects {
        let members: Vec<&ProcessInfo> = heads.iter().filter(|h| group(h) == project).collect();
        let copies_of = |id: u64| entities.iter().find(|e| e[0].id == id).unwrap();
        let headings = project.is_some();
        if headings {
            let all: Vec<&&ProcessInfo> = members.iter().flat_map(|m| copies_of(m.id)).collect();
            rows.push(Row::Heading {
                project: project.clone(),
                running: all
                    .iter()
                    .filter(|c| c.status == ProcessStatus::Running)
                    .count(),
                total: all.len(),
                failed: all.iter().any(|c| c.failed()),
            });
        }
        for (i, head) in members.iter().enumerate() {
            let last = i + 1 == members.len();
            let (branch, below) = match (headings, last) {
                (false, _) => ("", ""),
                (true, false) => ("├─ ", "│  "),
                (true, true) => ("└─ ", "   "),
            };
            let copies = copies_of(head.id);
            let cluster = head.is_cluster();
            let mut info = (*head).clone();
            if !headings
                && let Some(p) = &head.project
                && *p != head.name
            {
                info.name = format!("{p}/{}", head.name);
            }
            rows.push(Row::Item {
                key: RowKey {
                    id: head.id,
                    instance: None,
                },
                branch: branch.to_string(),
                info: Box::new(info),
                copies: cluster.then(|| {
                    let up = copies
                        .iter()
                        .filter(|c| c.status == ProcessStatus::Running)
                        .count();
                    (up, (head.instances as usize).max(copies.len()))
                }),
            });
            if !cluster {
                continue;
            }
            let open = expanded.contains(&head.id);
            let shown: Vec<&&ProcessInfo> =
                copies.iter().filter(|c| open || c.troubled()).collect();
            for (j, c) in shown.iter().enumerate() {
                let twig = if j + 1 == shown.len() {
                    "└─ "
                } else {
                    "├─ "
                };
                let mut info = (**c).clone();
                info.name = c.display_name();
                rows.push(Row::Item {
                    key: RowKey {
                        id: c.id,
                        instance: Some(c.instance),
                    },
                    branch: format!("{below}{twig}"),
                    info: Box::new(info),
                    copies: None,
                });
            }
        }
    }
    rows
}

/// One log line as it arrived from the daemon, already stripped of ANSI escapes.
#[derive(Debug, Clone)]
struct LogEntry {
    id: Option<u64>,
    stderr: bool,
    /// A notice from the monitor itself (stream errors), not a line the process wrote.
    notice: bool,
    text: String,
}

impl LogEntry {
    fn notice(text: impl Into<String>) -> Self {
        Self {
            id: None,
            stderr: false,
            notice: true,
            text: text.into(),
        }
    }

    /// A notice about a failure, shown in red.
    fn error_notice(text: impl Into<String>) -> Self {
        Self {
            stderr: true,
            ..Self::notice(text)
        }
    }
}

/// What the background poller hands to the UI thread. All daemon requests run
/// off the UI thread, so a slow or stopped daemon never freezes the screen.
enum Update {
    Status(std::result::Result<Vec<ProcessInfo>, String>),
    Server(ServerSnapshot),
    /// New points of the copies `keys` (summed) for `window`; `reset`
    /// replaces what the charts had.
    Metrics {
        keys: Vec<u64>,
        window: Window,
        reset: bool,
        points: Vec<MetricPoint>,
    },
    /// Result of a stop/restart/delete started from the keyboard: the message
    /// to flash, whether it succeeded, and the full report when it did not.
    Action {
        text: String,
        ok: bool,
        report: Option<(String, ErrorReport)>,
    },
}

/// One point of a chart: the average and maximum of its step.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct MetricPoint {
    ts: u64,
    /// Percent.
    cpu: f64,
    cpu_max: f64,
    /// MiB.
    mem: f64,
    mem_max: f64,
}

/// One value of a point: its average or its peak.
type Measure = fn(&MetricPoint) -> f64;

/// What the poller fetches metrics for.
#[derive(Debug, Clone, Default, PartialEq)]
struct Sel {
    /// The copies (all of a cluster's, summed), or [`SERVER_KEY`].
    keys: Vec<u64>,
    window: Window,
    /// Changes with every selection, so the poller fetches the whole window again.
    generation: u64,
}

type Selection = Arc<Mutex<Sel>>;

struct Poller {
    selection: Selection,
    wake: Sender<()>,
    tx: Sender<Update>,
    updates: Receiver<Update>,
}

impl Poller {
    fn spawn() -> Self {
        let selection: Selection = Arc::new(Mutex::new(Sel::default()));
        let (wake, wake_rx) = mpsc::channel();
        let (tx, updates) = mpsc::channel();
        let (sel, out) = (Arc::clone(&selection), tx.clone());
        thread::spawn(move || poll_loop(sel, wake_rx, out));
        Self {
            selection,
            wake,
            tx,
            updates,
        }
    }

    fn select(&self, keys: Vec<u64>, window: Window) {
        if let Ok(mut sel) = self.selection.lock()
            && (sel.keys != keys || sel.window != window)
        {
            *sel = Sel {
                keys,
                window,
                generation: sel.generation.wrapping_add(1),
            };
        }
        let _ = self.wake.send(());
    }

    /// Runs a command that may wait for kill timeouts in its own thread. The
    /// reply body is not shown on success; a failure flashes the first line of
    /// the error and puts the whole report in the log panel.
    fn run_action(&self, action: PendingAction) {
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        thread::spawn(move || {
            let failure = match send_command(action.command()) {
                Ok(reply) => reply_error(&reply),
                Err(report) => Some(report),
            };
            let update = match failure {
                None => Update::Action {
                    text: action.done(),
                    ok: true,
                    report: None,
                },
                Some(report) => Update::Action {
                    text: action.failed(&first_line(&report.to_string())),
                    ok: false,
                    report: Some((action.failed(&report.message), report)),
                },
            };
            let _ = tx.send(update);
            let _ = wake.send(());
        });
    }
}

/// Once a second (or when woken): the process list, the server, then the
/// points of the selected row: live, only the seconds newer than the last
/// one received; a longer window, all of it again every [`Window::refresh`].
/// Ends when the UI goes away.
fn poll_loop(selection: Selection, wake: Receiver<()>, tx: Sender<Update>) {
    // The selection the points were last fetched for, and when.
    let mut fetched_for: Option<Sel> = None;
    let mut fetched_at = Instant::now();
    let mut last_ts = 0u64;
    loop {
        let status = fetch_status_snapshot().map_err(|e| e.to_string());
        if tx.send(Update::Status(status)).is_err() {
            return;
        }
        if let Ok(server) = fetch_server()
            && tx.send(Update::Server(server)).is_err()
        {
            return;
        }
        let sel = selection.lock().map(|s| s.clone()).unwrap_or_default();
        let fresh = fetched_for.as_ref() != Some(&sel);
        if !sel.keys.is_empty() && (fresh || fetched_at.elapsed() >= sel.window.refresh()) {
            let now = now_secs();
            let reset = fresh || sel.window != Window::Live;
            let since = if reset {
                now.saturating_sub(sel.window.secs())
            } else {
                last_ts + 1
            };
            if let Ok(points) = fetch_summed_points(&sel.keys, since, sel.window.step()) {
                last_ts = points.last().map_or(since.saturating_sub(1), |p| p.ts);
                fetched_at = Instant::now();
                fetched_for = Some(sel.clone());
                if (reset || !points.is_empty())
                    && tx
                        .send(Update::Metrics {
                            keys: sel.keys,
                            window: sel.window,
                            reset,
                            points,
                        })
                        .is_err()
                {
                    return;
                }
            }
        }

        match wake.recv_timeout(Duration::from_secs(1)) {
            Ok(()) => while wake.try_recv().is_ok() {},
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

struct LogStreamHandle {
    stop: Arc<AtomicBool>,
}

impl LogStreamHandle {
    fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

struct App {
    /// Every copy the daemon reported, as it reported them.
    processes: Vec<ProcessInfo>,
    /// What the list shows; `selected` indexes it and never rests on a heading.
    rows: Vec<Row>,
    /// Clusters whose instances are shown.
    expanded: HashSet<u64>,
    selected: usize,
    process_scroll: usize,
    logs: Vec<LogEntry>,
    stream: Option<LogStreamHandle>,
    log_rx: Option<Receiver<LogEntry>>,
    show_all_logs: bool,
    wrap_logs: bool,
    /// Rows scrolled up from the newest line; 0 follows new output.
    log_scroll: usize,
    log_view_height: usize,
    /// Width of the log text column at the last draw, used to keep the view still while scrolled up.
    log_text_width: usize,
    connected: bool,
    status_error: Option<String>,
    flash: Option<(String, bool, Instant)>,
    /// The points of the selected row in `window`, oldest first.
    series: Vec<MetricPoint>,
    window: Window,
    /// The server as the daemon sees it.
    server: Option<ServerSnapshot>,
    /// The list has been shown once: the first process is selected then.
    placed: bool,
    mode: Mode,
    sort: SortKey,
    stream_view: StreamView,
    filter: Option<LogFilter>,
}

impl App {
    fn new() -> Self {
        Self {
            processes: Vec::new(),
            rows: Vec::new(),
            expanded: HashSet::new(),
            selected: 0,
            process_scroll: 0,
            logs: Vec::new(),
            stream: None,
            log_rx: None,
            show_all_logs: false,
            wrap_logs: true,
            mode: Mode::Normal,
            sort: SortKey::Id,
            stream_view: StreamView::Both,
            filter: None,
            log_scroll: 0,
            log_view_height: 0,
            log_text_width: 80,
            connected: false,
            status_error: None,
            flash: None,
            series: Vec::new(),
            window: Window::Live,
            server: None,
            placed: false,
        }
    }

    fn selected_row(&self) -> Option<Selected<'_>> {
        match self.rows.get(self.selected)? {
            Row::Item {
                key, info, copies, ..
            } => Some((*key, info, *copies)),
            Row::Heading { .. } => None,
        }
    }

    fn selected_process(&self) -> Option<&ProcessInfo> {
        self.selected_row().map(|(_, info, _)| info)
    }

    fn selected_key(&self) -> Option<RowKey> {
        self.selected_row().map(|(key, _, _)| key)
    }

    /// The copies behind the selected row, for its metrics.
    fn selected_copies(&self) -> Vec<u64> {
        let Some(key) = self.selected_key() else {
            return Vec::new();
        };
        if key.id == SERVER_KEY {
            return vec![SERVER_KEY];
        }
        match key.instance {
            Some(k) => vec![instance_key(key.id, k)],
            None => self
                .processes
                .iter()
                .filter(|p| p.id == key.id)
                .map(ProcessInfo::key)
                .collect(),
        }
    }

    /// The name of the copy a log line came from (`web:2` in a cluster).
    fn process_name(&self, key: u64) -> Option<String> {
        self.processes
            .iter()
            .find(|p| p.key() == key)
            .map(ProcessInfo::display_name)
    }

    fn is_item(&self, idx: usize) -> bool {
        matches!(self.rows.get(idx), Some(Row::Item { .. }))
    }

    /// Keeps the selection inside the list and off the headings.
    fn clamp_selection(&mut self) {
        if !(0..self.rows.len()).any(|i| self.is_item(i)) {
            self.selected = 0;
            self.process_scroll = 0;
            return;
        }
        self.selected = self.selected.min(self.rows.len() - 1);
        if !self.is_item(self.selected) {
            self.selected = (self.selected..self.rows.len())
                .find(|&i| self.is_item(i))
                .or_else(|| (0..self.selected).rev().find(|&i| self.is_item(i)))
                .unwrap_or(0);
        }
    }

    fn move_selection(&mut self, delta: isize) -> bool {
        let old = self.selected;
        let mut at = self.selected;
        for _ in 0..delta.unsigned_abs() {
            let next = if delta < 0 {
                (0..at).rev().find(|&i| self.is_item(i))
            } else {
                (at + 1..self.rows.len()).find(|&i| self.is_item(i))
            };
            match next {
                Some(i) => at = i,
                None => break,
            }
        }
        self.selected = at;
        old != self.selected
    }

    /// Rebuilds the rows, keeping the same row selected (or, when its
    /// instance was folded away, its cluster).
    fn rebuild(&mut self) {
        let keep = self.selected_key();
        self.rows = tree_rows(&self.processes, self.sort, &self.expanded);
        if self.connected {
            self.rows.insert(0, server_row(self.server.as_ref()));
        }
        // At first the first process is selected, not the server.
        if !self.placed && self.rows.len() > 1 {
            self.placed = true;
            if keep.is_none_or(|k| k.id == SERVER_KEY) {
                self.selected = 1;
                self.clamp_selection();
                return;
            }
        }
        if let Some(key) = keep {
            let find = |k: RowKey| {
                self.rows
                    .iter()
                    .position(|r| matches!(r, Row::Item { key, .. } if *key == k))
            };
            if let Some(idx) = find(key).or_else(|| {
                find(RowKey {
                    instance: None,
                    ..key
                })
            }) {
                self.selected = idx;
            }
        }
        self.clamp_selection();
    }

    /// Shows (`Some(true)`), hides (`Some(false)`) or toggles the instances
    /// of the selected cluster. Returns whether the selection changed.
    fn expand(&mut self, open: Option<bool>) -> bool {
        let Some((key, _, copies)) = self.selected_row() else {
            return false;
        };
        let is_cluster = copies.is_some() || key.instance.is_some();
        if !is_cluster {
            return false;
        }
        let open = open.unwrap_or(!self.expanded.contains(&key.id));
        if open {
            self.expanded.insert(key.id);
        } else {
            self.expanded.remove(&key.id);
        }
        let before = self.selected_key();
        if !open && key.instance.is_some() {
            // Hiding from an instance: go up to its cluster.
            if let Some(idx) = self.rows.iter().position(
                |r| matches!(r, Row::Item { key: k, .. } if *k == RowKey { id: key.id, instance: None }),
            ) {
                self.selected = idx;
            }
        }
        self.rebuild();
        before != self.selected_key()
    }

    fn set_flash(&mut self, text: impl Into<String>, ok: bool) {
        self.flash = Some((text.into(), ok, Instant::now()));
    }

    fn log_visible(&self, entry: &LogEntry) -> bool {
        log_visible(entry, self.stream_view, self.filter.as_ref())
    }

    fn set_filter(&mut self, text: &str) {
        self.filter = LogFilter::new(text);
        self.log_scroll = 0;
    }

    fn cycle_stream_view(&mut self) {
        self.stream_view = self.stream_view.next();
        self.log_scroll = 0;
    }

    fn cycle_sort(&mut self) {
        self.sort = self.sort.next();
        self.resort();
    }

    /// Sorts the list by the current key, keeping the same process selected.
    fn resort(&mut self) {
        self.rebuild();
    }

    /// The selected process as the target of `kind`, for the y/n prompt.
    fn pending_action(&self, kind: ActionKind) -> Option<PendingAction> {
        self.selected_row()
            .filter(|(key, _, _)| key.id != SERVER_KEY)
            .map(|(key, p, _)| PendingAction {
                kind,
                target: key.target(),
                subject: format!("{} ({})", p.name, key.target()),
            })
    }

    fn push_log(&mut self, entry: LogEntry) {
        if self.log_scroll > 0 && self.log_visible(&entry) {
            // Keep the lines the user is reading in place while new output arrives below.
            let prefix = if self.all_logs() {
                self.name_column_width() + 1
            } else {
                0
            };
            let width = self.log_text_width.saturating_sub(prefix).max(1);
            self.log_scroll += if self.wrap_logs && !entry.notice {
                wrapped_rows(&entry.text, width)
            } else {
                1
            };
        }

        self.logs.push(entry);

        if self.logs.len() > MAX_LOG_ENTRIES {
            let overflow = self.logs.len() - MAX_LOG_ENTRIES;
            self.logs.drain(0..overflow);
        }
    }

    fn name_column_width(&self) -> usize {
        self.processes
            .iter()
            .map(|p| text_width(&p.display_name()))
            .max()
            .unwrap_or(4)
            .clamp(4, 16)
    }

    fn clear_logs(&mut self) {
        self.logs.clear();
        self.log_scroll = 0;
    }

    fn clear_metrics(&mut self) {
        self.series.clear();
    }

    /// Shows another time span in the charts.
    fn set_window(&mut self, window: Window) -> bool {
        if self.window == window {
            return false;
        }
        self.window = window;
        self.series.clear();
        true
    }

    /// Takes a new look at the server; its row follows.
    fn apply_server(&mut self, server: ServerSnapshot) {
        if let Some(Row::Item { key, info, .. }) = self.rows.first_mut()
            && key.id == SERVER_KEY
        {
            **info = server_info(Some(&server));
        }
        self.server = Some(server);
    }

    fn stop_stream(&mut self) {
        if let Some(stream) = self.stream.take() {
            stream.stop();
        }
        self.log_rx = None;
    }

    /// Logs of every process: `a`, or the server row.
    fn all_logs(&self) -> bool {
        self.show_all_logs || self.selected_key().is_some_and(|k| k.id == SERVER_KEY)
    }

    fn start_stream_for_current_selection(&mut self) {
        self.stop_stream();
        self.log_scroll = 0;

        // The server row shows the logs of every process.
        let all = self.all_logs();
        let target = if all {
            None
        } else {
            self.selected_key().map(|k| k.target())
        };

        if !all && target.is_none() {
            return;
        }

        let (tx, rx) = mpsc::channel();
        self.stream = Some(spawn_logs_stream(target, tx));
        self.log_rx = Some(rx);
    }

    /// Returns whether any line arrived.
    fn drain_logs(&mut self) -> bool {
        let mut pending = Vec::new();

        if let Some(rx) = &self.log_rx {
            while let Ok(entry) = rx.try_recv() {
                pending.push(entry);
            }
        }

        let any = !pending.is_empty();
        for entry in pending {
            self.push_log(entry);
        }
        any
    }

    /// Takes a new process list. Returns whether the selected process changed.
    fn apply_status(&mut self, result: std::result::Result<Vec<ProcessInfo>, String>) -> bool {
        let prev_selected_id = self.selected_key();

        let mut next = match result {
            Ok(next) => next,
            Err(e) => {
                self.connected = false;
                self.status_error = Some(e);
                return false;
            }
        };

        self.connected = true;
        self.status_error = None;

        next.sort_by_key(|p| (p.id, p.instance));
        self.processes = next;
        self.rebuild();

        let changed = prev_selected_id != self.selected_key();
        if changed {
            self.clear_metrics();
        }
        changed
    }

    fn apply_metrics(
        &mut self,
        keys: Vec<u64>,
        window: Window,
        reset: bool,
        points: Vec<MetricPoint>,
    ) {
        if self.selected_copies() != keys || self.window != window {
            return;
        }
        if reset {
            self.series = points;
        } else {
            let last = self.series.last().map_or(0, |p| p.ts);
            self.series
                .extend(points.into_iter().filter(|p| p.ts > last));
        }
        let oldest = now_secs().saturating_sub(window.secs());
        self.series.retain(|p| p.ts >= oldest);
    }
}

pub fn run() -> Result<()> {
    enable_raw_mode()?;
    let mut out = stdout();
    execute!(out, EnterAlternateScreen)?;

    // Leave the alternate screen before a panic message is printed, or it is lost.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), LeaveAlternateScreen);
        default_hook(info);
    }));

    let backend = CrosstermBackend::new(out);
    let mut terminal = Terminal::new(backend)?;

    let app_result = run_app(&mut terminal);

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    app_result
}

fn run_app(terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>) -> Result<()> {
    let mut app = App::new();
    let poller = Poller::spawn();

    let mut last_selection_change = Instant::now();
    let mut pending_restart = false;
    // Draw only when something changed, plus once a second for the clocks.
    let mut dirty = true;
    let mut last_draw = Instant::now();

    loop {
        while let Ok(update) = poller.updates.try_recv() {
            dirty = true;
            match update {
                Update::Status(result) => {
                    if app.apply_status(result) {
                        poller.select(app.selected_copies(), app.window);
                        if !app.show_all_logs {
                            app.clear_logs();
                            app.start_stream_for_current_selection();
                        }
                    }
                }
                Update::Server(server) => app.apply_server(server),
                Update::Metrics {
                    keys,
                    window,
                    reset,
                    points,
                } => app.apply_metrics(keys, window, reset, points),
                Update::Action { text, ok, report } => {
                    app.set_flash(text, ok);
                    if let Some((headline, report)) = report {
                        for line in report_lines(&headline, &report) {
                            app.push_log(LogEntry::error_notice(line));
                        }
                    }
                }
            }
        }

        dirty |= app.drain_logs();

        if app
            .flash
            .as_ref()
            .is_some_and(|(_, ok, at)| at.elapsed() > if *ok { FLASH_OK } else { FLASH_ERR })
        {
            app.flash = None;
            dirty = true;
        }

        if dirty || last_draw.elapsed() >= Duration::from_secs(1) {
            terminal.draw(|f| draw(f, &mut app))?;
            dirty = false;
            last_draw = Instant::now();
        }

        if pending_restart && last_selection_change.elapsed() >= Duration::from_millis(90) {
            app.clear_logs();
            app.start_stream_for_current_selection();
            pending_restart = false;
            dirty = true;
        }

        if !event::poll(Duration::from_millis(30))? {
            continue;
        }

        dirty = true;
        let Event::Key(key) = event::read()? else {
            continue;
        };

        if key.kind != KeyEventKind::Press {
            continue;
        }

        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            app.stop_stream();
            return Ok(());
        }

        // Help, the filter prompt and y/n questions take the key before the normal bindings.
        match std::mem::replace(&mut app.mode, Mode::Normal) {
            Mode::Normal => {}
            Mode::Help => continue,
            Mode::Filter(input) => {
                app.mode = filter_key(&mut app, input, key);
                continue;
            }
            Mode::Confirm(action) => {
                if matches!(key.code, KeyCode::Char('y') | KeyCode::Char('Y')) {
                    app.set_flash(action.progress(), true);
                    poller.run_action(action);
                } else {
                    app.set_flash("cancelled", true);
                }
                continue;
            }
        }

        let page = app.log_view_height.saturating_sub(1).max(1);

        match key.code {
            KeyCode::Esc if app.filter.is_some() => app.set_filter(""),
            KeyCode::Char('q') | KeyCode::Esc => {
                app.stop_stream();
                return Ok(());
            }
            KeyCode::Char('?') => app.mode = Mode::Help,
            KeyCode::Char('/') => {
                let current = app.filter.as_ref().map(|f| f.text.clone());
                app.mode = Mode::Filter(current.unwrap_or_default());
            }
            KeyCode::Char('e') => app.cycle_stream_view(),
            KeyCode::Char('t') => {
                app.set_window(app.window.next());
                poller.select(app.selected_copies(), app.window);
            }
            KeyCode::Char(c @ '1'..='5') => {
                if app.set_window(Window::ALL[c as usize - '1' as usize]) {
                    poller.select(app.selected_copies(), app.window);
                }
            }
            KeyCode::Char('o') => app.cycle_sort(),
            KeyCode::Up | KeyCode::Char('k') | KeyCode::Down | KeyCode::Char('j') => {
                let delta = if matches!(key.code, KeyCode::Up | KeyCode::Char('k')) {
                    -1
                } else {
                    1
                };
                if app.move_selection(delta) {
                    app.clear_metrics();
                    poller.select(app.selected_copies(), app.window);
                    if !app.show_all_logs {
                        last_selection_change = Instant::now();
                        pending_restart = true;
                    }
                }
            }
            KeyCode::Enter | KeyCode::Right | KeyCode::Left => {
                let open = match key.code {
                    KeyCode::Right => Some(true),
                    KeyCode::Left => Some(false),
                    _ => None,
                };
                if app.expand(open) {
                    app.clear_metrics();
                    poller.select(app.selected_copies(), app.window);
                    if !app.show_all_logs {
                        last_selection_change = Instant::now();
                        pending_restart = true;
                    }
                }
            }
            KeyCode::PageUp => app.log_scroll = app.log_scroll.saturating_add(page),
            KeyCode::PageDown => app.log_scroll = app.log_scroll.saturating_sub(page),
            KeyCode::Home | KeyCode::Char('g') => app.log_scroll = usize::MAX,
            KeyCode::End | KeyCode::Char('G') => app.log_scroll = 0,
            KeyCode::Char('a') => {
                app.show_all_logs = !app.show_all_logs;
                app.clear_logs();
                app.start_stream_for_current_selection();
            }
            KeyCode::Char('w') => {
                app.wrap_logs = !app.wrap_logs;
                app.log_scroll = 0;
            }
            KeyCode::Char('c') => app.clear_logs(),
            KeyCode::Char(c @ ('s' | 'r' | 'd')) => {
                let kind = match c {
                    's' => ActionKind::Stop,
                    'r' => ActionKind::Restart,
                    _ => ActionKind::Delete,
                };
                if let Some(action) = app.pending_action(kind) {
                    app.flash = None;
                    app.mode = Mode::Confirm(action);
                } else if app.selected_key().is_some_and(|k| k.id == SERVER_KEY) {
                    app.set_flash("the server row is for watching; select a process", false);
                }
            }
            _ => {}
        }
    }
}

/// Handles a key while the filter prompt is open and returns the next mode.
/// Enter applies the typed text, Esc cancels and clears the filter.
fn filter_key(app: &mut App, mut input: String, key: KeyEvent) -> Mode {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Enter => {
            app.set_filter(&input);
            return Mode::Normal;
        }
        KeyCode::Esc => {
            app.set_filter("");
            return Mode::Normal;
        }
        KeyCode::Backspace => {
            input.pop();
        }
        KeyCode::Char('u') if ctrl => input.clear(),
        KeyCode::Char(c) if !ctrl => input.push(c),
        _ => {}
    }
    Mode::Filter(input)
}

fn draw(f: &mut ratatui::Frame<'_>, app: &mut App) {
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(8),
        Constraint::Length(1),
    ])
    .areas(f.area());

    let left_width = (body.width * 27 / 100).clamp(30.min(body.width), 44);
    let [left, right] =
        Layout::horizontal([Constraint::Length(left_width), Constraint::Min(20)]).areas(body);

    let [processes, details] =
        Layout::vertical([Constraint::Min(4), Constraint::Length(10)]).areas(left);

    let chart_height = (body.height / 3).clamp(7, 14);
    let [charts, logs] =
        Layout::vertical([Constraint::Length(chart_height), Constraint::Min(5)]).areas(right);
    let [cpu, mem] =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(charts);

    draw_header(f, header, app);
    draw_process_list(f, processes, app);
    draw_details_panel(f, details, app);
    draw_cpu_chart(f, cpu, app);
    draw_mem_chart(f, mem, app);
    draw_logs_panel(f, logs, app);
    draw_footer(f, footer, app);

    if matches!(app.mode, Mode::Help) {
        draw_help(f, f.area());
    }
}

/// A rectangle of at most `width` x `height` in the middle of `area`.
fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let (width, height) = (width.min(area.width), height.min(area.height));
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

fn draw_help(f: &mut ratatui::Frame<'_>, area: Rect) {
    let key_width = HELP_ROWS
        .iter()
        .map(|(k, _)| text_width(k))
        .max()
        .unwrap_or(0);
    let text_cols = HELP_ROWS
        .iter()
        .map(|(_, d)| text_width(d))
        .max()
        .unwrap_or(0);

    let mut lines = Vec::new();
    for (i, (key, what)) in HELP_ROWS.iter().enumerate() {
        if key.is_empty() {
            if i > 0 {
                lines.push(Line::default());
            }
            lines.push(Line::from(Span::styled(
                format!(" {what}"),
                Style::new().fg(DIM).add_modifier(Modifier::BOLD),
            )));
            continue;
        }
        lines.push(Line::from(vec![
            Span::styled(
                format!("   {}", pad_to(key, key_width + 2)),
                Style::new().fg(BRAND).add_modifier(Modifier::BOLD),
            ),
            Span::styled(*what, Style::new().fg(TEXT)),
        ]));
    }
    lines.push(Line::default());
    lines.push(
        Line::from(Span::styled(
            "any key closes this help",
            Style::new().fg(FAINT).add_modifier(Modifier::ITALIC),
        ))
        .centered(),
    );

    let width = (3 + key_width + 2 + text_cols + 3) as u16;
    let height = lines.len() as u16 + 2;
    let popup = centered(area, width, height);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::new().fg(BRAND))
        .title(title("Keys"));

    f.render_widget(Clear, popup);
    f.render_widget(Paragraph::new(lines).block(block), popup);
}

fn panel(title: Line<'static>) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(Style::new().fg(BORDER))
        .title(title)
}

fn title(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        format!(" {text} "),
        Style::new().fg(TEXT).add_modifier(Modifier::BOLD),
    ))
}

fn draw_header(f: &mut ratatui::Frame<'_>, area: Rect, app: &App) {
    let left = Line::from(vec![
        Span::styled(
            " pm3 ",
            Style::new()
                .fg(Color::White)
                .bg(BRAND_BG)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" monit", Style::new().fg(DIM)),
    ]);

    let right = if let Some(err) = &app.status_error {
        Line::from(Span::styled(
            format!("daemon unreachable: {err} "),
            Style::new().fg(RED),
        ))
    } else if !app.connected {
        Line::from(Span::styled("connecting... ", Style::new().fg(DIM)))
    } else {
        let running = app
            .processes
            .iter()
            .filter(|p| matches!(p.status, ProcessStatus::Running))
            .count();
        let total = app.processes.len();
        let mut spans = server_summary(app.server.as_ref());
        // Only what fits beside the title.
        let room = (area.width as usize).saturating_sub(12 + 40);
        if spans.iter().map(Span::width).sum::<usize>() > room {
            spans.clear();
        }
        spans.extend([
            Span::styled("• ", Style::new().fg(GREEN)),
            Span::styled("daemon connected", Style::new().fg(DIM)),
            Span::styled("   ", Style::new()),
            Span::styled(
                format!("{running}/{total}"),
                Style::new().fg(TEXT).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" running ", Style::new().fg(DIM)),
        ]);
        Line::from(spans)
    }
    .right_aligned();

    f.render_widget(Paragraph::new(left), area);
    f.render_widget(Paragraph::new(right), area);
}

fn draw_process_list(f: &mut ratatui::Frame<'_>, area: Rect, app: &mut App) {
    let block = panel(Line::from(vec![
        Span::styled(
            " Processes ",
            Style::new().fg(TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("by {} ", app.sort.label()), Style::new().fg(DIM)),
    ]));
    let inner = block.inner(area);
    f.render_widget(block, area);

    if inner.height == 0 || inner.width < 8 {
        return;
    }

    if app.rows.is_empty() {
        let lines = vec![
            Line::from(Span::styled(" No processes yet.", Style::new().fg(DIM))),
            Line::from(Span::styled(" pm3 start app.js", Style::new().fg(BRAND))),
        ];
        f.render_widget(Paragraph::new(lines), inner);
        return;
    }

    let width = inner.width as usize;
    let show_metrics = width >= 30;
    // marker + dot + spaces, then name, then CPU and memory columns.
    let metrics_width = if show_metrics { 7 + 10 } else { 0 };
    let name_width = width.saturating_sub(5 + metrics_width).max(1);

    let mut lines = Vec::new();

    if show_metrics {
        lines.push(Line::from(Span::styled(
            format!("     {:<name_width$}{:>7}{:>10}", "NAME", "CPU", "MEM"),
            Style::new().fg(FAINT),
        )));
    }

    let rows = (inner.height as usize).saturating_sub(lines.len()).max(1);

    if app.selected >= app.process_scroll + rows {
        app.process_scroll = app.selected + 1 - rows;
    }
    if app.selected < app.process_scroll {
        app.process_scroll = app.selected;
    }
    // Keep the project heading above the first entity in view.
    if app.process_scroll == app.selected
        && app.selected > 0
        && matches!(app.rows.get(app.selected - 1), Some(Row::Heading { .. }))
    {
        app.process_scroll -= 1;
    }
    app.process_scroll = app.process_scroll.min(app.rows.len().saturating_sub(rows));

    for (idx, row) in app
        .rows
        .iter()
        .enumerate()
        .skip(app.process_scroll)
        .take(rows)
    {
        let (key, branch, p, copies) = match row {
            Row::Heading {
                project,
                running,
                total,
                failed,
            } => {
                let name = project.as_deref().unwrap_or("no project");
                let counts = format!("{running}/{total} up ");
                let room = width.saturating_sub(1 + text_width(&counts));
                let style = if *failed {
                    Style::new().fg(RED).add_modifier(Modifier::BOLD)
                } else {
                    Style::new().fg(TEXT).add_modifier(Modifier::BOLD)
                };
                lines.push(Line::from(vec![
                    Span::styled(format!(" {}", pad_to(name, room)), style),
                    Span::styled(counts, Style::new().fg(if *failed { RED } else { DIM })),
                ]));
                continue;
            }
            Row::Item {
                key,
                branch,
                info,
                copies,
            } => (key, branch, info, copies),
        };
        let selected = idx == app.selected;
        let row_style = if selected {
            Style::new().bg(SELECTED_BG)
        } else {
            Style::new()
        };
        let name_style = if selected {
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(TEXT)
        };
        let dot = match copies {
            Some((up, total)) if *up == *total && *total > 0 => GREEN,
            Some((up, _)) if *up > 0 => AMBER,
            _ => status_color(&p.status),
        };
        let mut name = p.name.clone();
        if let Some((_, total)) = copies {
            let folded = !app.expanded.contains(&key.id);
            name.push_str(&format!(" ×{total}{}", if folded { " +" } else { "" }));
        }
        let branch_width = text_width(branch);

        let mut spans = vec![
            Span::styled(
                if selected { " > " } else { "   " },
                Style::new().fg(BRAND).add_modifier(Modifier::BOLD),
            ),
            Span::styled("• ", Style::new().fg(dot)),
            Span::styled(branch.clone(), Style::new().fg(FAINT)),
            Span::styled(
                pad_to(&name, name_width.saturating_sub(branch_width).max(1)),
                name_style,
            ),
        ];

        if show_metrics {
            let running = matches!(p.status, ProcessStatus::Running);
            let (cpu, mem) = if running {
                (fmt_cpu_short(p.cpu), fmt_mem(p.mem))
            } else {
                (String::new(), status_label(&p.status).to_lowercase())
            };
            let mem_style = if running {
                Style::new().fg(DIM)
            } else {
                Style::new().fg(status_color(&p.status))
            };
            spans.push(Span::styled(format!("{cpu:>7}"), Style::new().fg(DIM)));
            spans.push(Span::styled(format!("{mem:>10}"), mem_style));
        }

        lines.push(Line::from(spans).style(row_style));
    }

    f.render_widget(Paragraph::new(lines), inner);
}

/// Colour of a disk by the levels of the disk guard.
fn disk_color(pct: u8, limits: &pm3_common::watch::DiskLimits) -> Color {
    if pct >= limits.free {
        RED
    } else if pct >= limits.warn {
        AMBER
    } else {
        GREEN
    }
}

fn load_color(pct: f64) -> Color {
    if pct >= 90.0 {
        RED
    } else if pct >= 70.0 {
        AMBER
    } else {
        GREEN
    }
}

/// `cpu 23% · mem 5.1/15.6 GiB · disk 41%  ` for the header.
fn server_summary(server: Option<&ServerSnapshot>) -> Vec<Span<'static>> {
    let Some(s) = server else {
        return Vec::new();
    };
    let dim = Style::new().fg(DIM);
    let cpu = s.cpu_percent as f64;
    let mem_pct = s.mem_used as f64 * 100.0 / s.mem_total.max(1) as f64;
    let mut spans = vec![
        Span::styled("cpu ", dim),
        Span::styled(format!("{cpu:.0}%"), Style::new().fg(load_color(cpu))),
        Span::styled(" · mem ", dim),
        Span::styled(
            format!(
                "{}/{}",
                fmt_mib_short(s.mem_used as f64 / 1048576.0),
                fmt_mib(s.mem_total as f64 / 1048576.0)
            ),
            Style::new().fg(load_color(mem_pct)),
        ),
    ];
    if let Some(d) = s.disks.iter().find(|d| d.home) {
        spans.push(Span::styled(" · disk ", dim));
        spans.push(Span::styled(
            format!("{}%", d.pct),
            Style::new().fg(disk_color(d.pct, &s.limits)),
        ));
    }
    spans.push(Span::raw("   "));
    spans
}

/// `5.1` of `5.1 GiB`, the unit left to the total after it.
fn fmt_mib_short(mib: f64) -> String {
    let full = fmt_mib(mib);
    match full.split_once(' ') {
        Some((n, "GiB")) => n.to_string(),
        _ => full,
    }
}

/// The server's details: host, CPU, load, memory, swap, uptime, disks.
fn draw_server_details(f: &mut ratatui::Frame<'_>, area: Rect, app: &App) {
    let block = panel(title("Server"));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let Some(s) = &app.server else {
        f.render_widget(
            Paragraph::new(Span::styled(
                " waiting for the daemon...",
                Style::new().fg(DIM),
            )),
            inner,
        );
        return;
    };
    let plain = Style::new().fg(TEXT);
    let gib = |b: u64| fmt_mib(b as f64 / 1048576.0);
    let cpu = s.cpu_percent as f64;
    let mem_pct = s.mem_used as f64 * 100.0 / s.mem_total.max(1) as f64;
    let mut fields = vec![
        ("host", s.host.clone(), plain),
        (
            "cpu",
            format!("{cpu:.1}% of {} cores", s.cores),
            Style::new().fg(load_color(cpu)),
        ),
        (
            "load",
            format!("{:.2} {:.2} {:.2}", s.load[0], s.load[1], s.load[2]),
            plain,
        ),
        (
            "memory",
            format!(
                "{} of {} ({mem_pct:.0}%)",
                gib(s.mem_used),
                gib(s.mem_total)
            ),
            Style::new().fg(load_color(mem_pct)),
        ),
    ];
    if s.swap_total > 0 {
        fields.push((
            "swap",
            format!("{} of {}", gib(s.swap_used), gib(s.swap_total)),
            plain,
        ));
    }
    fields.push(("uptime", fmt_uptime(Some(s.uptime_s)), plain));
    let rows = inner.height as usize;
    for d in &s.disks {
        if fields.len() >= rows {
            break;
        }
        let mark = if d.home { " ~/.pm3" } else { "" };
        fields.push((
            "disk",
            format!("{} {}% of {}{mark}", d.mount, d.pct, gib(d.total)),
            Style::new().fg(disk_color(d.pct, &s.limits)),
        ));
    }
    let value_width = (inner.width as usize).saturating_sub(10);
    let lines: Vec<Line> = fields
        .into_iter()
        .map(|(name, value, style)| {
            Line::from(vec![
                Span::styled(format!(" {name:<9}"), Style::new().fg(DIM)),
                Span::styled(pad_to(&value, value_width), style),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_details_panel(f: &mut ratatui::Frame<'_>, area: Rect, app: &App) {
    let Some((key, p, copies)) = app.selected_row() else {
        f.render_widget(panel(title("Details")), area);
        return;
    };
    if key.id == SERVER_KEY {
        draw_server_details(f, area, app);
        return;
    }

    let heading = Line::from(vec![
        Span::styled(
            format!(" {} ", p.name),
            Style::new().fg(TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("#{} ", key.target()), Style::new().fg(DIM)),
    ]);
    let block = panel(heading);
    let inner = block.inner(area);
    f.render_widget(block, area);

    let plain = Style::new().fg(TEXT);
    let restarts = p.restarts.unwrap_or(0);
    let exit = p
        .exit_code
        .map(|c| c.to_string())
        .unwrap_or_else(|| "-".to_string());
    let status_style = Style::new()
        .fg(status_color(&p.status))
        .add_modifier(Modifier::BOLD);
    let restarts_style = if restarts > 0 {
        Style::new().fg(AMBER)
    } else {
        plain
    };
    let exit_style = if p.exit_code.is_some_and(|c| c != 0) {
        Style::new().fg(RED)
    } else {
        plain
    };

    let status = match copies {
        Some((up, total)) => format!("{up}/{total} running"),
        None => match p.health.as_deref() {
            Some(h) if p.status == ProcessStatus::Running => h.to_string(),
            _ => status_label(&p.status).to_string(),
        },
    };
    let mut fields = vec![("status", status, status_style)];
    if p.kind != "process" && !p.kind.is_empty() && key.instance.is_none() {
        fields.push(("type", p.kind.clone(), plain));
    }
    if let Some(project) = &p.project {
        fields.push(("project", project.clone(), plain));
    }
    if let Some(port) = p.port {
        let port = match copies {
            Some((_, total)) if total > 1 => {
                format!("{port}-{}", u32::from(port) + total as u32 - 1)
            }
            _ => port.to_string(),
        };
        fields.push(("port", port, plain));
    }
    fields.extend([
        ("pid", fmt_pid(p.pid), plain),
        ("uptime", fmt_uptime(p.uptime), plain),
        ("restarts", restarts.to_string(), restarts_style),
        ("cpu", fmt_cpu(p.cpu), plain),
        ("memory", fmt_mem(p.mem), plain),
        (
            "user",
            p.user.clone().unwrap_or_else(|| "-".to_string()),
            plain,
        ),
        ("exit", exit, exit_style),
    ]);

    let value_width = (inner.width as usize).saturating_sub(10);
    let lines: Vec<Line> = fields
        .into_iter()
        .map(|(name, value, style)| {
            Line::from(vec![
                Span::styled(format!(" {name:<9}"), Style::new().fg(DIM)),
                Span::styled(pad_to(&value, value_width), style),
            ])
        })
        .collect();

    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_logs_panel(f: &mut ratatui::Frame<'_>, area: Rect, app: &mut App) {
    let source = if app.all_logs() {
        "all processes".to_string()
    } else {
        app.selected_process()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "-".to_string())
    };

    let height = area.height.saturating_sub(2) as usize;
    let inner_width = area.width.saturating_sub(2) as usize;
    // "│ " gutter on the left, one column of breathing room on the right.
    let text_width = inner_width.saturating_sub(3).max(1);
    app.log_view_height = height;
    app.log_text_width = text_width;

    let name_width = app.name_column_width();
    let prefix_width = if app.all_logs() { name_width + 1 } else { 0 };
    let body_width = text_width.saturating_sub(prefix_width).max(1);

    let mut rows: Vec<Line<'static>> = Vec::new();
    // Process lines in the buffer, and how many of them pass the stream view and filter.
    let (mut total, mut shown) = (0usize, 0usize);

    for entry in &app.logs {
        if !entry.notice {
            total += 1;
        }
        if !app.log_visible(entry) {
            continue;
        }
        if entry.notice {
            let style = if entry.stderr {
                Style::new().fg(RED)
            } else {
                Style::new().fg(DIM).add_modifier(Modifier::ITALIC)
            };
            rows.push(Line::from(Span::styled(format!("  {}", entry.text), style)));
            continue;
        }
        shown += 1;

        let gutter = Span::styled(
            "│ ",
            Style::new().fg(if entry.stderr {
                Color::Rgb(185, 70, 70)
            } else {
                FAINT
            }),
        );

        let prefix = if app.all_logs() {
            let id = entry.id.unwrap_or(0);
            let name = entry
                .id
                .and_then(|id| app.process_name(id))
                .unwrap_or_else(|| entry.id.map(|id| id.to_string()).unwrap_or_default());
            Some(Span::styled(
                format!("{} ", pad_to(&name, name_width)),
                Style::new().fg(NAME_COLORS[id as usize % NAME_COLORS.len()]),
            ))
        } else {
            None
        };

        let segments = highlight_log(&entry.text);
        let wrapped = wrap_segments(segments, body_width, WRAP_INDENT);
        let total = wrapped.len();

        for (i, mut row) in wrapped.into_iter().enumerate() {
            if !app.wrap_logs && i > 0 {
                break;
            }
            if !app.wrap_logs && total > 1 {
                row.push(Span::styled("…", Style::new().fg(DIM)));
            }

            let mut spans = vec![gutter.clone()];
            match (&prefix, i) {
                (Some(p), 0) => spans.push(p.clone()),
                (Some(_), _) => spans.push(Span::raw(" ".repeat(prefix_width))),
                _ => {}
            }
            if i > 0 {
                spans.push(Span::raw(" ".repeat(WRAP_INDENT)));
            }
            spans.extend(row);
            rows.push(Line::from(spans));
        }
    }

    let max_scroll = rows.len().saturating_sub(height);
    app.log_scroll = app.log_scroll.min(max_scroll);
    let end = rows.len() - app.log_scroll;
    let start = end.saturating_sub(height);

    let follow = if app.log_scroll == 0 {
        Line::from(vec![
            Span::styled(" • ", Style::new().fg(GREEN)),
            Span::styled("live ", Style::new().fg(DIM)),
        ])
    } else {
        Line::from(vec![
            Span::styled(
                format!(" paused, {} rows below ", app.log_scroll),
                Style::new().fg(AMBER),
            ),
            Span::styled("End ", Style::new().fg(BRAND)),
            Span::styled("to follow ", Style::new().fg(DIM)),
        ])
    }
    .right_aligned();

    let mut heading = vec![
        Span::styled(" Logs ", Style::new().fg(TEXT).add_modifier(Modifier::BOLD)),
        Span::styled(format!("{source} "), Style::new().fg(BRAND)),
    ];
    if let Some(view) = app.stream_view.label() {
        let color = if app.stream_view == StreamView::Stderr {
            RED
        } else {
            GREEN
        };
        heading.push(Span::styled(format!("· {view} "), Style::new().fg(color)));
    }
    if !app.wrap_logs {
        heading.push(Span::styled("· no wrap ", Style::new().fg(DIM)));
    }
    match (&app.mode, &app.filter) {
        (Mode::Filter(input), _) => heading.push(Span::styled(
            format!("· /{input}│ "),
            Style::new().fg(CYAN).add_modifier(Modifier::BOLD),
        )),
        (_, Some(filter)) => {
            heading.push(Span::styled(
                format!("· \"{}\" ", filter.text),
                Style::new().fg(CYAN).add_modifier(Modifier::BOLD),
            ));
            heading.push(Span::styled(
                format!("{shown}/{total} "),
                Style::new().fg(DIM),
            ));
        }
        _ if app.stream_view != StreamView::Both => {
            heading.push(Span::styled(
                format!("{shown}/{total} "),
                Style::new().fg(DIM),
            ));
        }
        _ => {}
    }

    let block = panel(Line::from(heading)).title_top(follow);

    let mut visible: Vec<Line<'static>> = rows.drain(start..end).collect();

    if visible.is_empty() {
        let hint = if let Some(filter) = app.filter.as_ref().filter(|_| total > 0) {
            format!(
                "  No lines match \"{}\".  Esc clears the filter.",
                filter.text
            )
        } else if total > 0 && app.stream_view != StreamView::Both {
            "  Nothing on this stream yet.  e switches streams.".to_string()
        } else if app.all_logs() || app.selected_process().is_some() {
            "  Waiting for output...".to_string()
        } else {
            "  Nothing selected.".to_string()
        };
        visible.push(Line::from(Span::styled(
            hint,
            Style::new().fg(DIM).add_modifier(Modifier::ITALIC),
        )));
    }

    f.render_widget(Paragraph::new(visible).block(block), area);
}

/// Splits a log line into styled pieces: timestamps and logger targets dimmed,
/// level words coloured, the message itself in the normal text colour.
fn highlight_log(text: &str) -> Vec<(String, Style)> {
    let base = Style::new().fg(TEXT);
    let mut out: Vec<(String, Style)> = Vec::new();
    let mut word_index = 0;

    for piece in split_keep_whitespace(text) {
        let style = if piece.trim().is_empty() || word_index >= 6 {
            base
        } else {
            word_index += 1;
            classify_word(piece).unwrap_or(base)
        };

        match out.last_mut() {
            Some((last, last_style)) if *last_style == style => last.push_str(piece),
            _ => out.push((piece.to_string(), style)),
        }
    }

    out
}

fn classify_word(word: &str) -> Option<Style> {
    let core = word.trim_matches(|c: char| matches!(c, '[' | ']' | '(' | ')' | ':' | ',' | '|'));

    let level = match core {
        "ERROR" | "ERR" | "FATAL" | "PANIC" | "CRITICAL" | "CRIT" | "error" | "fatal" => Some(RED),
        "WARN" | "WARNING" | "warn" | "warning" => Some(AMBER),
        "INFO" | "info" | "NOTICE" => Some(GREEN),
        "DEBUG" | "TRACE" | "debug" | "trace" => Some(Color::Rgb(96, 165, 250)),
        _ => None,
    };
    if let Some(color) = level {
        return Some(Style::new().fg(color).add_modifier(Modifier::BOLD));
    }

    let starts_with_digit = core.chars().next().is_some_and(|c| c.is_ascii_digit());
    let looks_like_time = starts_with_digit
        && (core.contains(':') || (core.len() >= 10 && core.as_bytes().get(4) == Some(&b'-')));
    if looks_like_time {
        return Some(Style::new().fg(DIM));
    }

    if core.contains("::") || (word.starts_with('[') && word.ends_with(']')) {
        return Some(Style::new().fg(Color::Rgb(110, 116, 130)));
    }

    None
}

fn split_keep_whitespace(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut in_space = None;

    for (i, c) in text.char_indices() {
        let space = c == ' ';
        if in_space.is_some_and(|s| s != space) {
            out.push(&text[start..i]);
            start = i;
        }
        in_space = Some(space);
    }

    if start < text.len() {
        out.push(&text[start..]);
    }

    out
}

/// Breaks styled text into rows no wider than `width` terminal columns, at spaces where it can.
/// Rows after the first are `indent` columns narrower, so the caller can indent them.
fn wrap_segments(
    segments: Vec<(String, Style)>,
    width: usize,
    indent: usize,
) -> Vec<Vec<Span<'static>>> {
    let rest = width.saturating_sub(indent).max(1);
    let mut limit = width.max(1);
    let mut rows = Vec::new();
    let mut row: Vec<Span<'static>> = Vec::new();
    let mut used = 0;

    for (text, style) in segments {
        for piece in split_keep_whitespace(&text) {
            let w = text_width(piece);

            if used + w <= limit {
                row.push(Span::styled(piece.to_string(), style));
                used += w;
                continue;
            }

            // Spaces at a break are dropped; a word that fits on a fresh row moves there whole.
            if piece.starts_with(' ') || (w <= rest && used > 0) {
                end_row(&mut rows, &mut row);
                used = 0;
                limit = rest;
                if piece.starts_with(' ') {
                    continue;
                }
                row.push(Span::styled(piece.to_string(), style));
                used = w;
                continue;
            }

            // A word longer than a whole row is cut wherever the row ends.
            let mut buf = String::new();
            for ch in piece.chars() {
                let cw = ch.width().unwrap_or(0);
                if used + cw > limit && used > 0 {
                    if !buf.is_empty() {
                        row.push(Span::styled(std::mem::take(&mut buf), style));
                    }
                    end_row(&mut rows, &mut row);
                    used = 0;
                    limit = rest;
                }
                buf.push(ch);
                used += cw;
            }
            if !buf.is_empty() {
                row.push(Span::styled(buf, style));
            }
        }
    }

    rows.push(row);
    rows
}

/// Closes a wrapped row, dropping the space it ended on.
fn end_row(rows: &mut Vec<Vec<Span<'static>>>, row: &mut Vec<Span<'static>>) {
    if row.last().is_some_and(|s| s.content.trim().is_empty()) {
        row.pop();
    }
    rows.push(std::mem::take(row));
}

fn wrapped_rows(text: &str, width: usize) -> usize {
    wrap_segments(vec![(text.to_string(), Style::new())], width, WRAP_INDENT).len()
}

fn text_width(text: &str) -> usize {
    text.chars().map(|c| c.width().unwrap_or(0)).sum()
}

/// Pads or cuts `text` to exactly `width` columns, marking a cut with an ellipsis.
fn pad_to(text: &str, width: usize) -> String {
    let out = cut_to(text, width);
    let used = text_width(&out);
    format!("{out}{}", " ".repeat(width.saturating_sub(used)))
}

/// Cuts `text` to at most `width` columns, marking a cut with an ellipsis.
fn cut_to(text: &str, width: usize) -> String {
    if text_width(text) <= width {
        return text.to_string();
    }
    if width == 0 {
        return String::new();
    }

    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > width - 1 {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    out
}

/// The end of `text` that fits in `width` columns, with an ellipsis in front when cut.
fn tail_to(text: &str, width: usize) -> String {
    if text_width(text) <= width {
        return text.to_string();
    }
    let mut out: Vec<char> = Vec::new();
    let mut used = 1;
    for c in text.chars().rev() {
        let w = c.width().unwrap_or(0);
        if used + w > width {
            break;
        }
        out.push(c);
        used += w;
    }
    std::iter::once('…').chain(out.into_iter().rev()).collect()
}

/// Drops ANSI escape sequences and control characters, and expands tabs.
fn sanitize_log_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => {
                    for n in chars.by_ref() {
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    while let Some(n) = chars.next() {
                        if n == '\x07' {
                            break;
                        }
                        if n == '\x1b' {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }

    out.trim_end().to_string()
}

fn x_axis(window: Window, now: f64) -> Axis<'static> {
    Axis::default()
        .bounds([now - window.secs() as f64, now])
        .style(Style::new().fg(FAINT))
        .labels(window.axis().map(|l| Span::styled(l, Style::new().fg(DIM))))
}

/// Runs of points without a gap (a point missing for more than two steps),
/// as (x, y) for a line each.
fn runs(
    points: &[MetricPoint],
    step: u32,
    y: impl Fn(&MetricPoint) -> f64,
) -> Vec<Vec<(f64, f64)>> {
    let mut out: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut last: Option<u64> = None;
    for p in points {
        if last.is_none_or(|l| p.ts > l + 2 * step.max(1) as u64) {
            out.push(Vec::new());
        }
        if let Some(run) = out.last_mut() {
            run.push((p.ts as f64, y(p)));
        }
        last = Some(p.ts);
    }
    out
}

/// The title of a chart: the value now, and over a longer window its
/// average and peak.
fn chart_title(
    name: &str,
    app: &App,
    color: Color,
    value: impl Fn(&MetricPoint) -> f64,
    peak: impl Fn(&MetricPoint) -> f64,
    fmt: impl Fn(f64) -> String,
) -> Block<'static> {
    let now = now_secs();
    let current = app
        .series
        .last()
        .filter(|p| p.ts + 2 * app.window.step() as u64 + 1 >= now)
        .map(|p| fmt(value(p)))
        .unwrap_or_default();
    let mut spans = vec![
        Span::styled(
            format!(" {name} "),
            Style::new().fg(TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{current} "),
            Style::new().fg(color).add_modifier(Modifier::BOLD),
        ),
    ];
    if app.window != Window::Live && !app.series.is_empty() {
        let avg = app.series.iter().map(&value).sum::<f64>() / app.series.len() as f64;
        let top = app.series.iter().map(&peak).fold(0.0, f64::max);
        spans.push(Span::styled(
            format!("avg {} · max {} ", fmt(avg), fmt(top)),
            Style::new().fg(DIM),
        ));
    }
    spans.push(Span::styled(
        format!("{} ", app.window.label()),
        Style::new().fg(FAINT),
    ));
    panel(Line::from(spans))
}

/// A chart of the average (bright) and, over a longer window, the peak of
/// each point (faint).
fn draw_series_chart(
    f: &mut ratatui::Frame<'_>,
    area: Rect,
    app: &App,
    block: Block<'static>,
    color: Color,
    (avg, peak): (Measure, Measure),
    (top, labels): (f64, [String; 3]),
) {
    let step = app.window.step();
    let averages = runs(&app.series, step, avg);
    let peaks = if app.window == Window::Live {
        Vec::new()
    } else {
        runs(&app.series, step, peak)
    };
    let mut sets: Vec<Dataset> = peaks
        .iter()
        .map(|run| {
            Dataset::default()
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::new().fg(FAINT))
                .data(run)
        })
        .collect();
    sets.extend(averages.iter().map(|run| {
        Dataset::default()
            .marker(Marker::HalfBlock)
            .graph_type(GraphType::Line)
            .style(Style::new().fg(color))
            .data(run)
    }));
    let chart = Chart::new(sets)
        .block(block)
        .x_axis(x_axis(app.window, now_secs() as f64))
        .y_axis(
            Axis::default()
                .bounds([0.0, top])
                .style(Style::new().fg(FAINT))
                .labels(labels.map(|l| Span::styled(l, Style::new().fg(DIM)))),
        );
    f.render_widget(chart, area);
}

fn is_server(app: &App) -> bool {
    app.selected_key().is_some_and(|k| k.id == SERVER_KEY)
}

fn draw_cpu_chart(f: &mut ratatui::Frame<'_>, area: Rect, app: &App) {
    let shown = |p: &MetricPoint| {
        if app.window == Window::Live {
            p.cpu
        } else {
            p.cpu_max
        }
    };
    let high = app.series.iter().map(shown).fold(5.0, f64::max);
    // The server's CPU is of all cores together: at most 100%.
    let top = if is_server(app) {
        100.0
    } else {
        round_axis_top(high * 1.2)
    };
    let name = if is_server(app) {
        "CPU all cores"
    } else {
        "CPU"
    };
    let block = chart_title(
        name,
        app,
        BRAND,
        |p| p.cpu,
        |p| p.cpu_max,
        |v| format!("{v:.1}%"),
    );
    let labels = [
        "0%".to_string(),
        format!("{:.0}%", top / 2.0),
        format!("{top:.0}%"),
    ];
    draw_series_chart(
        f,
        area,
        app,
        block,
        BRAND,
        (|p| p.cpu, |p| p.cpu_max),
        (top, labels),
    );
}

fn draw_mem_chart(f: &mut ratatui::Frame<'_>, area: Rect, app: &App) {
    let shown = |p: &MetricPoint| {
        if app.window == Window::Live {
            p.mem
        } else {
            p.mem_max
        }
    };
    let high = app.series.iter().map(shown).fold(50.0, f64::max);
    // The server's memory against all of it.
    let top = match (&app.server, is_server(app)) {
        (Some(s), true) if s.mem_total > 0 => s.mem_total as f64 / 1048576.0,
        _ => round_mem_axis(high * 1.1),
    };
    let block = chart_title("RAM", app, CYAN, |p| p.mem, |p| p.mem_max, fmt_mib);
    let labels = ["0".to_string(), fmt_mib(top / 2.0), fmt_mib(top)];
    draw_series_chart(
        f,
        area,
        app,
        block,
        CYAN,
        (|p| p.mem, |p| p.mem_max),
        (top, labels),
    );
}

fn round_axis_top(value: f64) -> f64 {
    if value <= 10.0 {
        return 10.0;
    }

    let magnitude = 10f64.powf(value.log10().floor());
    let normalized = value / magnitude;

    let rounded = if normalized <= 2.0 {
        2.0
    } else if normalized <= 5.0 {
        5.0
    } else {
        10.0
    };

    rounded * magnitude
}

/// Rounds a memory axis top (MiB) up to a step that reads well in MiB or GiB.
fn round_mem_axis(mib: f64) -> f64 {
    let step = if mib <= 50.0 {
        5.0
    } else if mib <= 200.0 {
        10.0
    } else if mib <= 1024.0 {
        50.0
    } else if mib <= 8192.0 {
        512.0
    } else {
        1024.0
    };
    ((mib / step).ceil() * step).max(step)
}

/// Formats a size given in MiB, switching to GiB from 1 GiB up.
fn fmt_mib(mib: f64) -> String {
    if mib >= 1024.0 {
        let gib = mib / 1024.0;
        if gib >= 10.0 {
            format!("{gib:.0} GiB")
        } else {
            format!("{gib:.1} GiB")
        }
    } else if mib >= 10.0 || mib == 0.0 {
        format!("{mib:.0} MiB")
    } else {
        format!("{mib:.1} MiB")
    }
}

fn draw_footer(f: &mut ratatui::Frame<'_>, area: Rect, app: &App) {
    let width = area.width as usize;
    let key = |k: String| Span::styled(k, Style::new().fg(BRAND).add_modifier(Modifier::BOLD));
    let label = |l: String| Span::styled(l, Style::new().fg(DIM));

    match &app.mode {
        Mode::Filter(input) => {
            let right = Line::from(vec![
                key("Enter".into()),
                label(" apply  ".into()),
                key("Esc".into()),
                label(" clear ".into()),
            ]);
            let right_width = right.width();
            // Show the end of a long filter, where the cursor is.
            let room = width.saturating_sub(4 + right_width + 1).max(1);
            let tail = tail_to(input, room);
            f.render_widget(
                Paragraph::new(Line::from(vec![
                    key(" / ".into()),
                    Span::styled(tail.clone(), Style::new().fg(TEXT)),
                    Span::styled("│", Style::new().fg(BRAND)),
                ])),
                area,
            );
            if text_width(&tail) + 4 + right_width < width {
                f.render_widget(Paragraph::new(right.right_aligned()), area);
            }
            return;
        }
        Mode::Confirm(action) => {
            let question = Style::new()
                .fg(Color::Black)
                .bg(AMBER)
                .add_modifier(Modifier::BOLD);
            let text = cut_to(&action.question(), width.saturating_sub(7).max(1));
            let mut spans = vec![
                Span::styled(format!(" {text} "), question),
                key("y".into()),
                label("/n".into()),
            ];
            if text_width(&text) + 7 + 25 <= width {
                spans.push(label("   any other key cancels".into()));
            }
            f.render_widget(Paragraph::new(Line::from(spans)), area);
            return;
        }
        Mode::Normal | Mode::Help => {}
    }

    let mut flash_width = 0;
    if let Some((text, ok, _)) = &app.flash {
        let text = cut_to(first_line(text).as_str(), width.saturating_sub(2).max(1));
        flash_width = text_width(&text) + 2;
        let flash = Line::from(Span::styled(
            format!(" {text} "),
            Style::new()
                .fg(Color::Black)
                .bg(if *ok { GREEN } else { RED }),
        ))
        .right_aligned();
        f.render_widget(Paragraph::new(flash), area);
    }

    let room = width.saturating_sub(flash_width + 1);
    let mut spans = vec![Span::raw(" ")];
    let mut used = 1;
    for (k, what) in FOOTER_HINTS {
        let piece = text_width(k) + 1 + text_width(what) + 2;
        if used + piece - 2 > room {
            break;
        }
        spans.push(key(k.to_string()));
        spans.push(label(format!(" {what}  ")));
        used += piece;
    }
    if spans.len() > 1 {
        f.render_widget(Paragraph::new(Line::from(spans)), area);
    }
}

fn fetch_status_snapshot() -> std::result::Result<Vec<ProcessInfo>, ErrorReport> {
    let reply = send_command(Command::List)?;
    let mut lines = reply.lines();

    let first = lines.next().unwrap_or("");
    let mut count_hint = 0usize;

    if let Ok(n) = first
        .strip_prefix("OK")
        .unwrap_or(first)
        .trim()
        .parse::<usize>()
    {
        count_hint = n;
    }

    let mut processes = Vec::with_capacity(count_hint);

    for line in lines {
        if let Some(p) = parse_process(line.as_bytes()) {
            processes.push(p);
        }
    }

    Ok(processes)
}

fn fetch_metric_points(
    key: u64,
    since: u64,
    step: u32,
) -> std::result::Result<Vec<MetricPoint>, ErrorReport> {
    send_command(Command::Metrics {
        id: (key != SERVER_KEY).then_some(key),
        since: since as i64,
        until: None,
        step,
    })
    .map(|reply| parse_metrics(&reply))
}

/// The points of every copy in `keys` since `since`, added up per point.
fn fetch_summed_points(
    keys: &[u64],
    since: u64,
    step: u32,
) -> std::result::Result<Vec<MetricPoint>, ErrorReport> {
    if let [key] = keys {
        return fetch_metric_points(*key, since, step);
    }
    let mut sums: BTreeMap<u64, MetricPoint> = BTreeMap::new();
    for key in keys {
        for p in fetch_metric_points(*key, since, step)? {
            let e = sums.entry(p.ts).or_insert(MetricPoint {
                ts: p.ts,
                ..MetricPoint::default()
            });
            e.cpu += p.cpu;
            e.cpu_max += p.cpu_max;
            e.mem += p.mem;
            e.mem_max += p.mem_max;
        }
    }
    Ok(sums.into_values().collect())
}

fn fetch_server() -> std::result::Result<ServerSnapshot, ErrorReport> {
    let reply = send_command(Command::Server)?;
    serde_json::from_str(&reply)
        .map_err(|e| ErrorReport::new("unexpected reply from the daemon").detail("cause", e))
}

/// The daemon's `metrics` reply as chart points.
fn parse_metrics(text: &str) -> Vec<MetricPoint> {
    pm3_common::protocol::parse_metrics(text)
        .1
        .into_iter()
        .map(|r| MetricPoint {
            ts: r.ts.max(0) as u64,
            cpu: r.cpu_avg,
            cpu_max: r.cpu_max,
            mem: r.mem_avg as f64 / 1048576.0,
            mem_max: r.mem_max as f64 / 1048576.0,
        })
        .collect()
}

fn now_secs() -> u64 {
    pm3_common::protocol::now_unix_secs()
}

/// The `server` row's process: CPU and memory of the whole machine.
fn server_info(server: Option<&ServerSnapshot>) -> ProcessInfo {
    ProcessInfo {
        id: SERVER_KEY,
        name: server
            .map(|s| format!("server {}", s.host))
            .unwrap_or_else(|| "server".into())
            .trim()
            .to_string(),
        status: ProcessStatus::Running,
        uptime: server.map(|s| s.uptime_s),
        cpu: server.map(|s| s.cpu_percent),
        mem: server.map(|s| s.mem_used),
        kind: "server".into(),
        ..ProcessInfo::default()
    }
}

fn server_row(server: Option<&ServerSnapshot>) -> Row {
    Row::Item {
        key: RowKey {
            id: SERVER_KEY,
            instance: None,
        },
        branch: String::new(),
        info: Box::new(server_info(server)),
        copies: None,
    }
}

/// Parses one `LOG <id> <stream>[@<ms>] <text>` message from the daemon. The text
/// can hold several lines when the process wrote them in one go, so each becomes
/// its own entry.
fn parse_log_message(rest: &str) -> Vec<LogEntry> {
    let Some(log) = pm3_common::protocol::parse_log_line(rest) else {
        return Vec::new();
    };
    let (id, stderr) = (Some(log.id), log.stderr);

    log.text
        .split('\n')
        .map(sanitize_log_text)
        .filter(|text| !text.trim().is_empty())
        .map(|text| LogEntry {
            id,
            stderr,
            notice: false,
            text,
        })
        .collect()
}

fn spawn_logs_stream(target: Option<String>, tx: Sender<LogEntry>) -> LogStreamHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_for_thread = Arc::clone(&stop);

    thread::spawn(move || {
        let targets = target.into_iter().collect();
        let (mut reader, key) = match open_command_stream(Command::Logs {
            targets,
            lines: LOG_BACKLOG_LINES,
            follow: true,
        }) {
            Ok(pair) => pair,
            Err(e) => {
                let _ = tx.send(LogEntry::notice(format!(
                    "could not open the log stream: {e}"
                )));
                return;
            }
        };

        while !stop_for_thread.load(Ordering::Relaxed) {
            let mut wire_line = String::new();

            match reader.read_line(&mut wire_line) {
                Ok(0) => {
                    let _ = tx.send(LogEntry::notice("log stream closed by the daemon"));
                    break;
                }
                Ok(_) => {
                    let Ok(mut msg) = decode_reply_line(&key, &wire_line) else {
                        let _ = tx.send(LogEntry::notice("could not decrypt a log message"));
                        continue;
                    };

                    if let Some(rest) = msg.strip_prefix("OK ") {
                        msg = rest.to_string();
                    }

                    if msg == "LOGS" || msg == "PING" {
                        continue;
                    }

                    if msg == "EOF" {
                        break;
                    }

                    if let Some(rest) = msg.strip_prefix("LOG ") {
                        for entry in parse_log_message(rest) {
                            let _ = tx.send(entry);
                        }
                        continue;
                    }

                    if let Some(err) = msg.strip_prefix("ERR ") {
                        let _ = tx.send(LogEntry::notice(format!("log stream error: {err}")));
                        continue;
                    }

                    let _ = tx.send(LogEntry::notice(msg));
                }

                Err(e) => match e.kind() {
                    ErrorKind::TimedOut | ErrorKind::WouldBlock => {}
                    _ => {
                        let _ = tx.send(LogEntry::notice(format!("log stream read error: {e}")));
                        break;
                    }
                },
            }
        }
    });

    LogStreamHandle { stop }
}

fn parse_process(line: &[u8]) -> Option<ProcessInfo> {
    let mut id = 0;
    let mut name: Option<String> = None;
    let mut status = ProcessStatus::Stopped;
    let mut pid = None;
    let mut uptime = None;
    let mut cpu = None;
    let mut mem = None;
    let mut user = None;
    let mut exit_code = None;
    let mut restarts = None;
    let mut kind = String::new();
    let mut project = None;
    let mut instance = 0;
    let mut instances = 1;
    let mut port = None;
    let mut health = None;
    let text = |v: &[u8]| {
        String::from_utf8_lossy(&crate::tcp_connector::status::percent_decode(v)).into_owned()
    };

    for field in line.split(|b| *b == b'&') {
        let eq = match memchr::memchr(b'=', field) {
            Some(p) => p,
            None => continue,
        };

        let (key, value) = (&field[..eq], &field[eq + 1..]);

        match key {
            b"id" => id = atoi(value),
            b"name" => name = Some(text(value)),
            b"status" => {
                status = match value {
                    b"running" => ProcessStatus::Running,
                    b"exited" => ProcessStatus::Exited,
                    b"restarting" => ProcessStatus::Restarting,
                    b"errored" => ProcessStatus::Errored,
                    _ => ProcessStatus::Stopped,
                };
            }
            b"pid" => pid = Some(atoi(value) as u32),
            b"uptime" => uptime = Some(atoi(value)),
            b"cpu" => cpu = fast_atof(value),
            b"mem" => mem = Some(atoi(value)),
            b"user" => user = Some(String::from_utf8_lossy(value).into_owned()),
            b"exit_code" => exit_code = std::str::from_utf8(value).ok()?.parse::<i32>().ok(),
            b"restarts" => restarts = Some(atoi(value) as u32),
            b"kind" => kind = text(value),
            b"project" if !value.is_empty() => project = Some(text(value)),
            b"inst" => instance = atoi(value) as u32,
            b"insts" => instances = atoi(value) as u32,
            b"port" if !value.is_empty() => port = Some(atoi(value) as u16),
            b"health" if !value.is_empty() => health = Some(text(value)),
            _ => {}
        }
    }

    Some(ProcessInfo {
        id,
        name: name?,
        status,
        pid,
        uptime,
        cpu,
        mem,
        user,
        exit_code,
        restarts,
        kind,
        project,
        instance,
        instances,
        port,
        health,
    })
}

#[inline]
fn atoi(bytes: &[u8]) -> u64 {
    let mut n = 0u64;
    for &b in bytes {
        if !b.is_ascii_digit() {
            break;
        }
        n = n * 10 + (b - b'0') as u64;
    }
    n
}

#[inline]
fn fast_atof(bytes: &[u8]) -> Option<f32> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
}

fn status_label(s: &ProcessStatus) -> &'static str {
    match s {
        ProcessStatus::Running => "RUNNING",
        ProcessStatus::Stopped => "STOPPED",
        ProcessStatus::Exited => "EXITED",
        ProcessStatus::Restarting => "RESTARTING",
        ProcessStatus::Errored => "ERRORED",
        ProcessStatus::Ready => "READY",
    }
}

fn status_color(s: &ProcessStatus) -> Color {
    match s {
        ProcessStatus::Running => GREEN,
        ProcessStatus::Stopped => DIM,
        ProcessStatus::Exited => RED,
        ProcessStatus::Restarting => AMBER,
        ProcessStatus::Errored => RED,
        ProcessStatus::Ready => GREEN,
    }
}

fn fmt_uptime(sec: Option<u64>) -> String {
    let mut s = match sec {
        Some(v) => v,
        None => return "-".into(),
    };

    const MIN: u64 = 60;
    const HOUR: u64 = 60 * MIN;
    const DAY: u64 = 24 * HOUR;

    let days = s / DAY;
    s %= DAY;
    let hours = s / HOUR;
    s %= HOUR;
    let minutes = s / MIN;
    let seconds = s % MIN;

    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {seconds}s")
    } else {
        format!("{seconds}s")
    }
}

fn fmt_mem(mem: Option<u64>) -> String {
    let bytes = match mem {
        Some(v) => v as f64,
        None => return "-".into(),
    };

    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * KB;
    const GB: f64 = 1024.0 * MB;

    if bytes >= GB {
        format!("{:.2} GiB", bytes / GB)
    } else if bytes >= MB {
        format!("{:.1} MiB", bytes / MB)
    } else if bytes >= KB {
        format!("{:.1} KiB", bytes / KB)
    } else {
        format!("{} B", bytes as u64)
    }
}

fn fmt_cpu(cpu: Option<f32>) -> String {
    cpu.map(|v| format!("{v:.2}%"))
        .unwrap_or_else(|| "-".to_string())
}

fn fmt_cpu_short(cpu: Option<f32>) -> String {
    cpu.map(|v| format!("{v:.1}%"))
        .unwrap_or_else(|| "-".to_string())
}

fn fmt_pid(pid: Option<u32>) -> String {
    pid.map(|p| p.to_string())
        .unwrap_or_else(|| "-".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tcp_metrics_reply() {
        let points =
            parse_metrics("2 60\n120 125 2048 300 4096 60\n180 7 1024 7 1024 1\nbad line\n");
        assert_eq!(
            points,
            vec![
                MetricPoint {
                    ts: 120,
                    cpu: 12.5,
                    cpu_max: 30.0,
                    mem: 2.0,
                    mem_max: 4.0
                },
                MetricPoint {
                    ts: 180,
                    cpu: 0.7,
                    cpu_max: 0.7,
                    mem: 1.0,
                    mem_max: 1.0
                }
            ]
        );
        assert!(parse_metrics("0 1").is_empty());
    }

    #[test]
    fn windows_cycle_with_their_steps() {
        let mut w = Window::Live;
        let mut seen = Vec::new();
        for _ in 0..5 {
            seen.push((w.label(), w.secs() / w.step() as u64));
            w = w.next();
        }
        assert_eq!(w, Window::Live);
        assert_eq!(
            seen,
            [
                ("live", 60),
                ("1h", 120),
                ("24h", 144),
                ("30d", 120),
                ("1y", 121)
            ]
        );
    }

    #[test]
    fn gaps_split_the_lines() {
        let p = |ts| MetricPoint {
            ts,
            cpu: ts as f64,
            ..MetricPoint::default()
        };
        let all = [p(100), p(130), p(160), p(400), p(430)];
        let lines = runs(&all, 30, |p| p.cpu);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1], [(400.0, 400.0), (430.0, 430.0)]);
    }

    #[test]
    fn strips_ansi_and_expands_tabs() {
        assert_eq!(sanitize_log_text("\x1b[32mok\x1b[0m\tdone\r"), "ok    done");
        assert_eq!(sanitize_log_text("\x1b]0;title\x07text"), "text");
    }

    #[test]
    fn parses_log_messages() {
        let e = &parse_log_message("3 stderr   at main (app.js:1)")[0];
        assert_eq!(e.id, Some(3));
        assert!(e.stderr);
        assert_eq!(e.text, "  at main (app.js:1)");
        assert!(parse_log_message("3 stdout ").is_empty());

        let joined = parse_log_message("1 stdout@1700000000000 first line\r\nsecond line\n");
        let texts: Vec<_> = joined.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, vec!["first line", "second line"]);
    }

    #[test]
    fn stderr_lines_are_not_painted_red_by_default() {
        let parts =
            highlight_log("[2026-12-23T04:37:09Z INFO  actix_web::middleware::logger] GET /");
        let styles: Vec<_> = parts
            .iter()
            .map(|(t, s)| (t.trim().to_string(), s.fg))
            .collect();
        assert!(styles.contains(&("[2026-12-23T04:37:09Z".to_string(), Some(DIM))));
        assert!(styles.contains(&("INFO".to_string(), Some(GREEN))));
        assert_eq!(styles.last().unwrap().1, Some(TEXT));
    }

    #[test]
    fn wraps_by_display_width() {
        let text = |rows: Vec<Vec<Span<'static>>>| -> Vec<String> {
            rows.iter()
                .map(|r| r.iter().map(|s| s.content.to_string()).collect())
                .collect()
        };
        let plain = |s: &str| vec![(s.to_string(), Style::new())];

        assert_eq!(
            text(wrap_segments(plain("abcdefgh"), 3, 0)),
            vec!["abc", "def", "gh"]
        );
        assert_eq!(
            text(wrap_segments(plain("one two three"), 8, 0)),
            vec!["one two", "three"]
        );
        assert_eq!(
            text(wrap_segments(plain("aaaa bbbb cccc"), 9, 2)),
            vec!["aaaa bbbb", "cccc"]
        );
        assert_eq!(
            text(wrap_segments(plain("abcdefghij"), 6, 2)),
            vec!["abcdef", "ghij"]
        );
        assert_eq!(wrapped_rows("one two three", 8), 2);
    }

    #[test]
    fn pads_and_cuts_names() {
        assert_eq!(pad_to("api", 5), "api  ");
        assert_eq!(pad_to("market_ingestor", 8), "market_…");
        assert_eq!(cut_to("market_ingestor", 8), "market_…");
        assert_eq!(cut_to("api", 8), "api");
        assert_eq!(tail_to("market_ingestor", 8), "…ngestor");
        assert_eq!(tail_to("api", 8), "api");
    }

    fn line(text: &str, stderr: bool) -> LogEntry {
        LogEntry {
            id: Some(1),
            stderr,
            notice: false,
            text: text.to_string(),
        }
    }

    fn process(id: u64, name: &str, running: bool, cpu: f32, mem: u64) -> ProcessInfo {
        ProcessInfo {
            id,
            name: name.to_string(),
            status: if running {
                ProcessStatus::Running
            } else {
                ProcessStatus::Stopped
            },
            pid: None,
            uptime: None,
            cpu: Some(cpu),
            mem: Some(mem),
            kind: "process".into(),
            instances: 1,
            ..Default::default()
        }
    }

    fn copy(id: u64, name: &str, project: &str, k: u32, running: bool) -> ProcessInfo {
        ProcessInfo {
            kind: "cluster".into(),
            project: Some(project.into()),
            instance: k,
            instances: 3,
            port: Some(3000 + k as u16),
            ..process(id, name, running, 1.0, 100)
        }
    }

    fn labels(app: &App) -> Vec<String> {
        app.rows
            .iter()
            .map(|r| match r {
                Row::Heading {
                    project,
                    running,
                    total,
                    ..
                } => format!("# {} {running}/{total}", project.as_deref().unwrap_or("-")),
                Row::Item { branch, info, .. } => format!("{branch}{}", info.name),
            })
            .collect()
    }

    #[test]
    fn the_list_is_the_project_tree_with_folded_clusters() {
        let mut app = App::new();
        let mut api = process(1, "api", true, 2.0, 50);
        api.project = Some("shop".into());
        let list = vec![
            process(9, "scratch", true, 0.0, 10),
            copy(2, "web", "shop", 0, true),
            copy(2, "web", "shop", 1, false),
            copy(2, "web", "shop", 2, true),
            api,
        ];
        app.apply_status(Ok(list));
        // Folded, but the stopped instance shows.
        assert_eq!(
            labels(&app),
            vec![
                "server",
                "# shop 3/4",
                "├─ api",
                "└─ web",
                "   └─ web:1",
                "scratch"
            ]
        );
        // The server row is first; the first process is selected, past the heading.
        assert_eq!(app.selected, 2);
        assert!(app.move_selection(1));
        let (key, web, copies) = app.selected_row().unwrap();
        assert_eq!(
            key,
            RowKey {
                id: 2,
                instance: None
            }
        );
        assert_eq!(copies, Some((2, 3)));
        assert_eq!(
            (web.cpu, web.mem, web.port),
            (Some(2.0), Some(200), Some(3000))
        );
        assert_eq!(app.selected_copies(), vec![2, 2 | 1 << 40, 2 | 2 << 40]);
        let action = app.pending_action(ActionKind::Restart).unwrap();
        assert!(matches!(action.command(), Command::Restart { targets } if targets == ["2"]));

        assert!(!app.expand(Some(true)));
        assert_eq!(app.rows.len(), 8);
        assert!(app.move_selection(2));
        assert_eq!(
            app.selected_key(),
            Some(RowKey {
                id: 2,
                instance: Some(1)
            })
        );
        assert_eq!(
            app.pending_action(ActionKind::Stop).unwrap().question(),
            "Stop web:1 (2:1)?"
        );
        assert_eq!(app.selected_copies(), vec![2 | 1 << 40]);
        assert_eq!(app.process_name(2 | 2 << 40).as_deref(), Some("web:2"));
        assert!(app.move_selection(1));
        // Folding from an instance goes up to its cluster.
        assert!(app.expand(Some(false)));
        assert_eq!(
            app.selected_key(),
            Some(RowKey {
                id: 2,
                instance: None
            })
        );
        assert_eq!(app.rows.len(), 6);
        // Past the last entity the selection stays put.
        assert!(app.move_selection(5));
        assert_eq!(
            app.selected_key(),
            Some(RowKey {
                id: 9,
                instance: None
            })
        );
        assert!(!app.move_selection(1));
    }

    #[test]
    fn the_server_row_watches_and_acts_on_nothing() {
        let mut app = App::new();
        app.apply_status(Ok(vec![process(1, "api", true, 1.0, 10)]));
        assert_eq!(app.selected_key().map(|k| k.id), Some(1));
        assert!(app.move_selection(-1));
        assert_eq!(app.selected_copies(), vec![SERVER_KEY]);
        assert!(app.pending_action(ActionKind::Restart).is_none());
        assert!(app.all_logs());
        app.apply_server(ServerSnapshot {
            host: "eternal".into(),
            cores: 8,
            cpu_percent: 12.5,
            load: [0.5, 0.4, 0.3],
            mem_total: 16 << 30,
            mem_used: 5 << 30,
            swap_total: 0,
            swap_used: 0,
            uptime_s: 3600,
            disks: Vec::new(),
            limits: pm3_common::watch::DiskLimits::default(),
        });
        let (_, info, _) = app.selected_row().unwrap();
        assert_eq!(info.name, "server eternal");
        assert_eq!(info.cpu, Some(12.5));
        let summary: String = server_summary(app.server.as_ref())
            .iter()
            .map(|s| s.content.to_string())
            .collect();
        assert_eq!(summary.trim_end(), "cpu 12% · mem 5.0/16 GiB");
        // A process selected again keeps it: the server stays first.
        assert!(app.move_selection(1));
        app.apply_status(Ok(vec![process(1, "api", true, 1.0, 10)]));
        assert_eq!(app.selected_key().map(|k| k.id), Some(1));
    }

    #[test]
    fn a_one_entity_project_is_a_plain_row() {
        let mut app = App::new();
        let mut bot = process(4, "bot", true, 1.0, 10);
        bot.project = Some("solo".into());
        let mut bus = process(5, "bus_times", false, 0.0, 0);
        bus.project = Some("bus_times".into());
        app.apply_status(Ok(vec![process(9, "scratch", true, 0.0, 10), bot, bus]));
        let mut got = labels(&app);
        got.sort();
        assert_eq!(got, vec!["bus_times", "scratch", "server", "solo/bot"]);
    }

    #[test]
    fn parses_instances_and_projects() {
        let p = parse_process(
            b"id=4&name=web&status=running&kind=cluster&project=shop&inst=2&insts=4&port=3002&health=healthy",
        )
        .unwrap();
        assert_eq!((p.instance, p.instances, p.port), (2, 4, Some(3002)));
        assert_eq!(p.project.as_deref(), Some("shop"));
        assert_eq!(p.health.as_deref(), Some("healthy"));
        assert_eq!(p.key(), 4 | 2 << 40);
        assert_eq!(p.display_name(), "web:2");
    }

    #[test]
    fn filter_matches_case_insensitively() {
        assert!(contains_ci("GET /api 500 Internal Error", "error"));
        assert!(contains_ci("GET /api", ""));
        assert!(!contains_ci("GET /api", "post"));
        assert!(!contains_ci("ab", "abc"));
        assert!(contains_ci("Ошибка соединения", "ошибка"));

        assert!(LogFilter::new("   ").is_none());
        let filter = LogFilter::new(" Timeout ").unwrap();
        assert_eq!(filter.text, "Timeout");

        let both = StreamView::Both;
        assert!(log_visible(
            &line("db TIMEOUT after 5s", false),
            both,
            Some(&filter)
        ));
        assert!(!log_visible(&line("all good", false), both, Some(&filter)));
        assert!(log_visible(&line("all good", false), both, None));
        // Notices from the monitor are never filtered away.
        let notice = LogEntry::notice("log stream closed by the daemon");
        assert!(log_visible(&notice, StreamView::Stderr, Some(&filter)));
    }

    #[test]
    fn stream_view_cycles_and_filters() {
        let view = StreamView::Both;
        assert_eq!(view.next(), StreamView::Stdout);
        assert_eq!(view.next().next(), StreamView::Stderr);
        assert_eq!(view.next().next().next(), StreamView::Both);
        assert_eq!(StreamView::Both.label(), None);

        let (out, err) = (line("out", false), line("err", true));
        assert!(log_visible(&out, StreamView::Stdout, None));
        assert!(!log_visible(&err, StreamView::Stdout, None));
        assert!(log_visible(&err, StreamView::Stderr, None));
        assert!(!log_visible(&out, StreamView::Stderr, None));

        let mut app = App::new();
        app.log_scroll = 7;
        app.cycle_stream_view();
        assert_eq!(app.stream_view, StreamView::Stdout);
        assert_eq!(app.log_scroll, 0);
    }

    #[test]
    fn sorts_and_keeps_the_selected_process() {
        let mut app = App::new();
        let list = vec![
            process(3, "web", true, 1.0, 300),
            process(1, "Worker", true, 50.0, 100),
            process(2, "api", false, 90.0, 900),
            process(4, "cron", true, 20.0, 500),
        ];
        app.apply_status(Ok(list));
        let ids = |app: &App| {
            app.rows
                .iter()
                .filter_map(|r| match r {
                    Row::Item { info, .. } if info.id != SERVER_KEY => Some(info.id),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&app), vec![1, 2, 3, 4]);

        app.selected = 3; // web (3), after the server row
        app.cycle_sort();
        assert_eq!(app.sort, SortKey::Cpu);
        // Busiest first; the stopped process sinks to the bottom despite its stale cpu.
        assert_eq!(ids(&app), vec![1, 4, 3, 2]);
        assert_eq!(app.selected_key().map(|k| k.id), Some(3));

        app.cycle_sort();
        assert_eq!(app.sort, SortKey::Mem);
        assert_eq!(ids(&app), vec![4, 3, 1, 2]);
        assert_eq!(app.selected_key().map(|k| k.id), Some(3));

        app.cycle_sort();
        assert_eq!(app.sort, SortKey::Name);
        assert_eq!(ids(&app), vec![2, 4, 3, 1]);
        assert_eq!(app.selected_key().map(|k| k.id), Some(3));

        // A fresh status keeps the current order and the selection.
        let changed = app.apply_status(Ok(vec![
            process(1, "Worker", true, 50.0, 100),
            process(3, "web", true, 1.0, 300),
            process(5, "beta", true, 0.0, 10),
        ]));
        assert!(!changed);
        assert_eq!(ids(&app), vec![5, 3, 1]);
        assert_eq!(app.selected_key().map(|k| k.id), Some(3));

        app.cycle_sort();
        assert_eq!(app.sort, SortKey::Id);
        assert_eq!(ids(&app), vec![1, 3, 5]);
        assert_eq!(app.selected_key().map(|k| k.id), Some(3));
    }

    #[test]
    fn actions_describe_themselves() {
        let action = PendingAction {
            kind: ActionKind::Delete,
            target: "3".into(),
            subject: "api (3)".into(),
        };
        assert_eq!(action.question(), "Delete api (3)?");
        assert_eq!(action.done(), "api (3) deleted");
        assert!(matches!(action.command(), Command::Delete { targets } if targets == ["3"]));
        assert_eq!(
            action.failed("not found"),
            "delete api (3) failed: not found"
        );
    }

    #[test]
    fn finds_errors_in_replies() {
        let msg = |reply: &str| reply_error(reply).map(|r| r.message);

        assert_eq!(msg("stopped 1"), None);
        assert_eq!(
            msg(r#"{"action":"stopped","results":[{"target":"3","id":3,"ms":12}]}"#),
            None
        );
        let failed = reply_error(
            r#"OK {"action":"stopped","results":[{"target":"1","ms":3},
            {"target":"3","id":3,"name":"api","ms":5,"error":{"message":"cannot stop api",
            "details":[["cause","access denied"]],"hints":["run as the owner"]}}]}"#,
        )
        .unwrap();
        assert_eq!(failed.message, "cannot stop api");
        assert_eq!(failed.to_string(), "cannot stop api; cause: access denied");
        assert_eq!(
            report_lines("stop api (3) failed: cannot stop api", &failed),
            vec![
                "× stop api (3) failed: cannot stop api",
                "    cause: access denied",
                "    hint: run as the owner",
            ]
        );

        assert_eq!(
            msg(r#"ERR {"message":"no process 9"}"#),
            Some("no process 9".into())
        );
        assert_eq!(
            msg("ERR process not found"),
            Some("process not found".into())
        );
        // Some other JSON shape still gives its error away.
        assert_eq!(msg(r#"{"ok":true,"errors":[]}"#), None);
        assert_eq!(
            msg(r#"{"ok":false,"error":"permission denied\nstack"}"#),
            Some("permission denied".into())
        );
    }

    #[test]
    fn memory_axis_uses_binary_units() {
        assert_eq!(fmt_mib(340.4), "340 MiB");
        assert_eq!(fmt_mib(2.5), "2.5 MiB");
        assert_eq!(fmt_mib(1536.0), "1.5 GiB");
        assert_eq!(fmt_mib(20480.0), "20 GiB");
        assert_eq!(round_mem_axis(55.0), 60.0);
        assert_eq!(round_mem_axis(374.0), 400.0);
        assert_eq!(round_mem_axis(1100.0), 1536.0);
        assert_eq!(fmt_mem(Some(340 * 1024 * 1024)), "340.0 MiB");
    }
}
