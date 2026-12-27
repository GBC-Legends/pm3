use crate::models::process::ProcessStatus;
use crate::tcp_connector::{decode_reply_line, open_command_stream, send_command};
use pm3_common::protocol::Command;

use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind},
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
    widgets::{Axis, Block, Borders, Chart, Dataset, GraphType, Paragraph},
};
use unicode_width::UnicodeWidthChar;

use std::{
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
const HISTORY_POINTS: usize = 30;
/// Columns that continuation rows of a wrapped log line are indented by.
const WRAP_INDENT: usize = 2;

#[derive(Debug, Clone)]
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
}

/// What the background poller hands to the UI thread. All daemon requests run
/// off the UI thread, so a slow or stopped daemon never freezes the screen.
enum Update {
    Status(std::result::Result<Vec<ProcessInfo>, String>),
    /// New samples of process `id`; `reset` replaces the chart's history.
    Metrics {
        id: u64,
        reset: bool,
        points: Vec<MetricPoint>,
    },
    /// Result of a stop/restart started from the keyboard.
    Action {
        text: String,
        ok: bool,
    },
}

/// (unix seconds, CPU %, memory MiB)
type MetricPoint = (u64, f64, f64);

/// The process whose metrics the poller fetches, and a counter that changes
/// with every selection so the poller knows to fetch the full history again.
type Selection = Arc<Mutex<(Option<u64>, u64)>>;

struct Poller {
    selection: Selection,
    wake: Sender<()>,
    tx: Sender<Update>,
    updates: Receiver<Update>,
}

impl Poller {
    fn spawn() -> Self {
        let selection: Selection = Arc::new(Mutex::new((None, 0)));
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

    fn select(&self, id: Option<u64>) {
        if let Ok(mut sel) = self.selection.lock()
            && sel.0 != id
        {
            *sel = (id, sel.1.wrapping_add(1));
        }
        let _ = self.wake.send(());
    }

    /// Runs a command that may wait for kill timeouts in its own thread.
    fn run_action(&self, cmd: Command) {
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        thread::spawn(move || {
            let (text, ok) = match send_command(cmd) {
                Ok(reply) => {
                    let first = reply.lines().next().unwrap_or("").trim();
                    let ok = !first.starts_with("ERR");
                    let text = first
                        .trim_start_matches("OK ")
                        .trim_start_matches("ERR ")
                        .to_string();
                    (text, ok)
                }
                Err(e) => (e.to_string(), false),
            };
            let _ = tx.send(Update::Action { text, ok });
            let _ = wake.send(());
        });
    }
}

/// Once a second (or when woken): the process list, then only the metric
/// samples newer than the last one received. Ends when the UI goes away.
fn poll_loop(selection: Selection, wake: Receiver<()>, tx: Sender<Update>) {
    // (process, selection counter) the history was last fetched for.
    let mut fetched_for: Option<(u64, u64)> = None;
    let mut last_ts = 0u64;
    loop {
        let status = fetch_status_snapshot().map_err(|e| e.to_string());
        let (selected, generation) = selection.lock().map(|s| *s).unwrap_or((None, 0));
        let running = selected.filter(|id| {
            status.as_ref().is_ok_and(|ps| {
                ps.iter()
                    .any(|p| p.id == *id && p.status == ProcessStatus::Running)
            })
        });
        if tx.send(Update::Status(status)).is_err() {
            return;
        }

        match running {
            Some(id) => {
                let reset = fetched_for != Some((id, generation));
                let since = if reset { current_since() } else { last_ts + 1 };
                if let Ok(points) = fetch_metric_points(id, since) {
                    last_ts = points.last().map_or(since.saturating_sub(1), |p| p.0);
                    fetched_for = Some((id, generation));
                    if (reset || !points.is_empty())
                        && tx.send(Update::Metrics { id, reset, points }).is_err()
                    {
                        return;
                    }
                }
            }
            None => fetched_for = None,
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
    processes: Vec<ProcessInfo>,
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
    cpu_history: Vec<(f64, f64)>,
    mem_history: Vec<(f64, f64)>,
    tick: f64,
}

impl App {
    fn new() -> Self {
        Self {
            processes: Vec::new(),
            selected: 0,
            process_scroll: 0,
            logs: Vec::new(),
            stream: None,
            log_rx: None,
            show_all_logs: false,
            wrap_logs: true,
            log_scroll: 0,
            log_view_height: 0,
            log_text_width: 80,
            connected: false,
            status_error: None,
            flash: None,
            cpu_history: Vec::new(),
            mem_history: Vec::new(),
            tick: 0.0,
        }
    }

    fn selected_process(&self) -> Option<&ProcessInfo> {
        self.processes.get(self.selected)
    }

    fn selected_process_id(&self) -> Option<u64> {
        self.selected_process().map(|p| p.id)
    }

    fn process_name(&self, id: u64) -> Option<&str> {
        self.processes
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.name.as_str())
    }

    fn clamp_selection(&mut self) {
        if self.processes.is_empty() {
            self.selected = 0;
            self.process_scroll = 0;
        } else if self.selected >= self.processes.len() {
            self.selected = self.processes.len() - 1;
        }
    }

    fn move_selection(&mut self, delta: isize) -> bool {
        if self.processes.is_empty() {
            return false;
        }
        let old = self.selected;
        let last = self.processes.len() - 1;
        self.selected = self.selected.saturating_add_signed(delta).min(last);
        old != self.selected
    }

    fn set_flash(&mut self, text: impl Into<String>, ok: bool) {
        self.flash = Some((text.into(), ok, Instant::now()));
    }

    fn push_log(&mut self, entry: LogEntry) {
        if self.log_scroll > 0 {
            // Keep the lines the user is reading in place while new output arrives below.
            let prefix = if self.show_all_logs {
                self.name_column_width() + 1
            } else {
                0
            };
            let width = self.log_text_width.saturating_sub(prefix).max(1);
            self.log_scroll += if self.wrap_logs {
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
            .map(|p| text_width(&p.name))
            .max()
            .unwrap_or(4)
            .clamp(4, 16)
    }

    fn clear_logs(&mut self) {
        self.logs.clear();
        self.log_scroll = 0;
    }

    fn clear_metrics(&mut self) {
        self.cpu_history.clear();
        self.mem_history.clear();
        self.tick = 0.0;
    }

    fn stop_stream(&mut self) {
        if let Some(stream) = self.stream.take() {
            stream.stop();
        }
        self.log_rx = None;
    }

    fn start_stream_for_current_selection(&mut self) {
        self.stop_stream();
        self.log_scroll = 0;

        let target = if self.show_all_logs {
            None
        } else {
            self.selected_process_id()
        };

        if !self.show_all_logs && target.is_none() {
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

    fn push_sample(&mut self, cpu: f64, mem: f64) {
        self.tick += 1.0;
        self.cpu_history.push((self.tick, cpu));
        self.mem_history.push((self.tick, mem));

        if self.cpu_history.len() > HISTORY_POINTS {
            self.cpu_history.remove(0);
        }
        if self.mem_history.len() > HISTORY_POINTS {
            self.mem_history.remove(0);
        }
    }

    /// Takes a new process list. Returns whether the selected process changed.
    fn apply_status(&mut self, result: std::result::Result<Vec<ProcessInfo>, String>) -> bool {
        let prev_selected_id = self.selected_process_id();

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

        next.sort_by_key(|p| p.id);
        self.processes = next;

        if let Some(prev_id) = prev_selected_id
            && let Some(idx) = self.processes.iter().position(|p| p.id == prev_id)
        {
            self.selected = idx;
        }

        self.clamp_selection();

        let changed = prev_selected_id != self.selected_process_id();
        if changed {
            self.clear_metrics();
        }

        // A process that is not running gets flat zero samples.
        if self
            .selected_process()
            .is_some_and(|p| !matches!(p.status, ProcessStatus::Running))
        {
            if self.cpu_history.is_empty() {
                self.cpu_history = (0..HISTORY_POINTS).map(|i| (i as f64, 0.0)).collect();
                self.mem_history = self.cpu_history.clone();
                self.tick = HISTORY_POINTS as f64;
            } else {
                self.push_sample(0.0, 0.0);
            }
        }
        changed
    }

    fn apply_metrics(&mut self, id: u64, reset: bool, points: Vec<MetricPoint>) {
        if self.selected_process_id() != Some(id) {
            return;
        }
        if reset || self.cpu_history.is_empty() {
            self.cpu_history = points
                .iter()
                .enumerate()
                .map(|(i, p)| (i as f64, p.1))
                .collect();
            self.mem_history = points
                .iter()
                .enumerate()
                .map(|(i, p)| (i as f64, p.2))
                .collect();
            self.tick = self.cpu_history.len() as f64;
        } else {
            for (_, cpu, mem) in points {
                self.push_sample(cpu, mem);
            }
        }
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
                        poller.select(app.selected_process_id());
                        if !app.show_all_logs {
                            app.clear_logs();
                            app.start_stream_for_current_selection();
                        }
                    }
                }
                Update::Metrics { id, reset, points } => app.apply_metrics(id, reset, points),
                Update::Action { text, ok } => app.set_flash(text, ok),
            }
        }

        dirty |= app.drain_logs();

        if app
            .flash
            .as_ref()
            .is_some_and(|(_, _, at)| at.elapsed() > Duration::from_secs(4))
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

        let page = app.log_view_height.saturating_sub(1).max(1);

        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => {
                app.stop_stream();
                return Ok(());
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::Down | KeyCode::Char('j') => {
                let delta = if matches!(key.code, KeyCode::Up | KeyCode::Char('k')) {
                    -1
                } else {
                    1
                };
                if app.move_selection(delta) {
                    app.clear_metrics();
                    poller.select(app.selected_process_id());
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
            KeyCode::Char('s') | KeyCode::Char('r') => {
                let Some(p) = app.selected_process() else {
                    continue;
                };
                let target = vec![p.id.to_string()];
                let (cmd, verb) = if key.code == KeyCode::Char('s') {
                    (Command::Stop { targets: target }, "stopping")
                } else {
                    (Command::Restart { targets: target }, "restarting")
                };
                app.set_flash(format!("{verb} {}...", p.name), true);
                poller.run_action(cmd);
            }
            _ => {}
        }
    }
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
        Line::from(vec![
            Span::styled("• ", Style::new().fg(GREEN)),
            Span::styled("daemon connected", Style::new().fg(DIM)),
            Span::styled("   ", Style::new()),
            Span::styled(
                format!("{running}/{total}"),
                Style::new().fg(TEXT).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" running ", Style::new().fg(DIM)),
        ])
    }
    .right_aligned();

    f.render_widget(Paragraph::new(left), area);
    f.render_widget(Paragraph::new(right), area);
}

fn draw_process_list(f: &mut ratatui::Frame<'_>, area: Rect, app: &mut App) {
    let block = panel(title("Processes"));
    let inner = block.inner(area);
    f.render_widget(block, area);

    if inner.height == 0 || inner.width < 8 {
        return;
    }

    if app.processes.is_empty() {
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
    app.process_scroll = app
        .process_scroll
        .min(app.processes.len().saturating_sub(rows));

    for (idx, p) in app
        .processes
        .iter()
        .enumerate()
        .skip(app.process_scroll)
        .take(rows)
    {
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

        let mut spans = vec![
            Span::styled(
                if selected { " > " } else { "   " },
                Style::new().fg(BRAND).add_modifier(Modifier::BOLD),
            ),
            Span::styled("• ", Style::new().fg(status_color(&p.status))),
            Span::styled(pad_to(&p.name, name_width), name_style),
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

fn draw_details_panel(f: &mut ratatui::Frame<'_>, area: Rect, app: &App) {
    let Some(p) = app.selected_process() else {
        f.render_widget(panel(title("Details")), area);
        return;
    };

    let heading = Line::from(vec![
        Span::styled(
            format!(" {} ", p.name),
            Style::new().fg(TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("#{} ", p.id), Style::new().fg(DIM)),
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

    let fields = [
        ("status", status_label(&p.status).to_string(), status_style),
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
    ];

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
    let source = if app.show_all_logs {
        "all processes".to_string()
    } else {
        app.selected_process()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "-".to_string())
    };

    let heading = Line::from(vec![
        Span::styled(" Logs ", Style::new().fg(TEXT).add_modifier(Modifier::BOLD)),
        Span::styled(format!("{source} "), Style::new().fg(BRAND)),
    ]);

    let height = area.height.saturating_sub(2) as usize;
    let inner_width = area.width.saturating_sub(2) as usize;
    // "│ " gutter on the left, one column of breathing room on the right.
    let text_width = inner_width.saturating_sub(3).max(1);
    app.log_view_height = height;
    app.log_text_width = text_width;

    let name_width = app.name_column_width();
    let prefix_width = if app.show_all_logs { name_width + 1 } else { 0 };
    let body_width = text_width.saturating_sub(prefix_width).max(1);

    let mut rows: Vec<Line<'static>> = Vec::new();

    for entry in &app.logs {
        if entry.notice {
            rows.push(Line::from(Span::styled(
                format!("  {}", entry.text),
                Style::new().fg(DIM).add_modifier(Modifier::ITALIC),
            )));
            continue;
        }

        let gutter = Span::styled(
            "│ ",
            Style::new().fg(if entry.stderr {
                Color::Rgb(185, 70, 70)
            } else {
                FAINT
            }),
        );

        let prefix = if app.show_all_logs {
            let id = entry.id.unwrap_or(0);
            let name = entry
                .id
                .and_then(|id| app.process_name(id))
                .map(str::to_string)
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

    let block = panel(heading).title_top(follow);

    let mut visible: Vec<Line<'static>> = rows.drain(start..end).collect();

    if visible.is_empty() {
        let hint = if app.show_all_logs || app.selected_process().is_some() {
            "  Waiting for output..."
        } else {
            "  Nothing selected."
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
    let full = text_width(text);
    if full <= width {
        return format!("{text}{}", " ".repeat(width - full));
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
    used += 1;
    out.push_str(&" ".repeat(width.saturating_sub(used)));
    out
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

fn chart_block(name: &str, current: String, color: Color) -> Block<'static> {
    panel(Line::from(vec![
        Span::styled(
            format!(" {name} "),
            Style::new().fg(TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{current} "),
            Style::new().fg(color).add_modifier(Modifier::BOLD),
        ),
    ]))
}

fn x_axis(min_x: f64, max_x: f64) -> Axis<'static> {
    Axis::default()
        .bounds([min_x, max_x])
        .style(Style::new().fg(FAINT))
        .labels(["-30s", "-15s", "now"].map(|l| Span::styled(l, Style::new().fg(DIM))))
}

fn x_bounds(data: &[(f64, f64)]) -> (f64, f64) {
    let max_x = data
        .last()
        .map(|(x, _)| *x)
        .unwrap_or(HISTORY_POINTS as f64);
    let min_x = (max_x - HISTORY_POINTS as f64).max(0.0);
    (min_x, max_x)
}

fn draw_cpu_chart(f: &mut ratatui::Frame<'_>, area: Rect, app: &App) {
    let data = if app.cpu_history.is_empty() {
        vec![(0.0, 0.0)]
    } else {
        app.cpu_history.clone()
    };
    let current = app.cpu_history.last().map(|(_, v)| *v);

    let (min_x, max_x) = x_bounds(&data);
    let max_cpu = data.iter().map(|(_, y)| *y).fold(5.0, f64::max);
    let cpu_top = round_axis_top(max_cpu * 1.2);

    let chart = Chart::new(vec![
        Dataset::default()
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::new().fg(BRAND))
            .data(&data),
    ])
    .block(chart_block(
        "CPU",
        current.map(|v| format!("{v:.1}%")).unwrap_or_default(),
        BRAND,
    ))
    .x_axis(x_axis(min_x, max_x))
    .y_axis(
        Axis::default()
            .bounds([0.0, cpu_top])
            .style(Style::new().fg(FAINT))
            .labels([
                Span::styled("0%", Style::new().fg(DIM)),
                Span::styled(format!("{:.0}%", cpu_top / 2.0), Style::new().fg(DIM)),
                Span::styled(format!("{cpu_top:.0}%"), Style::new().fg(DIM)),
            ]),
    );

    f.render_widget(chart, area);
}

fn draw_mem_chart(f: &mut ratatui::Frame<'_>, area: Rect, app: &App) {
    let data = if app.mem_history.is_empty() {
        vec![(0.0, 0.0)]
    } else {
        app.mem_history.clone()
    };
    let current = app.mem_history.last().map(|(_, v)| *v);

    let (min_x, max_x) = x_bounds(&data);
    let max_mem = data.iter().map(|(_, y)| *y).fold(50.0, f64::max);
    let mem_top = round_mem_axis(max_mem * 1.1);

    let chart = Chart::new(vec![
        Dataset::default()
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::new().fg(CYAN))
            .data(&data),
    ])
    .block(chart_block(
        "Memory",
        current.map(|v| format!("{v:.1} MB")).unwrap_or_default(),
        CYAN,
    ))
    .x_axis(x_axis(min_x, max_x))
    .y_axis(
        Axis::default()
            .bounds([0.0, mem_top])
            .style(Style::new().fg(FAINT))
            .labels([
                Span::styled("0", Style::new().fg(DIM)),
                Span::styled(format!("{:.0}", mem_top / 2.0), Style::new().fg(DIM)),
                Span::styled(format!("{mem_top:.0}MB"), Style::new().fg(DIM)),
            ]),
    );

    f.render_widget(chart, area);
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

fn round_mem_axis(value: f64) -> f64 {
    if value <= 20.0 {
        return (value + 2.0).ceil();
    }

    if value <= 50.0 {
        return ((value / 5.0).ceil()) * 5.0;
    }

    ((value / 10.0).ceil()) * 10.0
}

fn draw_footer(f: &mut ratatui::Frame<'_>, area: Rect, app: &App) {
    let key =
        |k: &'static str| Span::styled(k, Style::new().fg(BRAND).add_modifier(Modifier::BOLD));
    let label = |l: &'static str| Span::styled(l, Style::new().fg(DIM));

    let all = if app.show_all_logs {
        " this process  "
    } else {
        " all logs  "
    };
    let wrap = if app.wrap_logs {
        " no wrap  "
    } else {
        " wrap  "
    };

    let hints = Line::from(vec![
        Span::raw(" "),
        key("↑↓"),
        label(" select  "),
        key("PgUp/PgDn"),
        label(" scroll  "),
        key("End"),
        label(" live  "),
        key("a"),
        label(all),
        key("w"),
        label(wrap),
        key("c"),
        label(" clear  "),
        key("s"),
        label(" stop  "),
        key("r"),
        label(" restart  "),
        key("q"),
        label(" quit"),
    ]);

    f.render_widget(Paragraph::new(hints), area);

    if let Some((text, ok, _)) = &app.flash {
        let flash = Line::from(Span::styled(
            format!(" {text} "),
            Style::new()
                .fg(Color::Black)
                .bg(if *ok { GREEN } else { RED }),
        ))
        .right_aligned();
        f.render_widget(Paragraph::new(flash), area);
    }
}

fn fetch_status_snapshot() -> Result<Vec<ProcessInfo>> {
    let reply = send_command(Command::List)?;
    let mut lines = reply.lines();

    let first = lines.next().unwrap_or("");
    let mut count_hint = 0usize;

    if let Some(rest) = first.strip_prefix("OK ") {
        count_hint = rest.trim().parse::<usize>().unwrap_or(0);
    }

    let mut processes = Vec::with_capacity(count_hint);

    for line in lines {
        if let Some(p) = parse_process(line.as_bytes()) {
            processes.push(p);
        }
    }

    Ok(processes)
}

fn fetch_metric_points(process_id: u64, since: u64) -> Result<Vec<MetricPoint>> {
    send_command(Command::Metrics {
        id: process_id,
        since: since as i64,
    })
    .map(|reply| parse_metrics(&reply))
}

/// Parses the daemon's `metrics` reply: a count line, then `<ts> <cpu_x10> <mem_kib>`.
fn parse_metrics(text: &str) -> Vec<MetricPoint> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let mut parts = line.split_ascii_whitespace();
            let ts = parts.next()?.parse::<u64>().ok()?;
            let cpu = parts.next()?.parse::<f64>().ok()?;
            let mem = parts.next()?.parse::<f64>().ok()?;
            Some((ts, cpu / 10.0, mem / 1024.0))
        })
        .collect()
}

fn current_since() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};

    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .saturating_sub(HISTORY_POINTS as u64)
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

fn spawn_logs_stream(selected_id: Option<u64>, tx: Sender<LogEntry>) -> LogStreamHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_for_thread = Arc::clone(&stop);

    thread::spawn(move || {
        let targets = selected_id
            .map(|id| vec![id.to_string()])
            .unwrap_or_default();
        let (mut reader, key) = match open_command_stream(Command::Logs {
            targets,
            lines: LOG_BACKLOG_LINES,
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

    for field in line.split(|b| *b == b'&') {
        let eq = match memchr::memchr(b'=', field) {
            Some(p) => p,
            None => continue,
        };

        let (key, value) = (&field[..eq], &field[eq + 1..]);

        match key {
            b"id" => id = atoi(value),
            b"name" => name = Some(String::from_utf8_lossy(value).into_owned()),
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
    }
}

fn status_color(s: &ProcessStatus) -> Color {
    match s {
        ProcessStatus::Running => GREEN,
        ProcessStatus::Stopped => DIM,
        ProcessStatus::Exited => RED,
        ProcessStatus::Restarting => AMBER,
        ProcessStatus::Errored => RED,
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
        format!("{:.2} GB", bytes / GB)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes / MB)
    } else if bytes >= KB {
        format!("{:.1} KB", bytes / KB)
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
        let points = parse_metrics("OK 2\n100 125 2048\n101 7 1024\nbad line\n");
        assert_eq!(points, vec![(100, 12.5, 2.0), (101, 0.7, 1.0)]);
        assert!(parse_metrics("OK 0").is_empty());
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
    }
}
