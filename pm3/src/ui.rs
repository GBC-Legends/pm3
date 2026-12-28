//! How the CLI looks: colours (off for `NO_COLOR`, `--no-color`, pipes and
//! `TERM=dumb`), status symbols, the error block, a spinner and number
//! formatting. Everything that prints goes through here.

use crossterm::style::{Color, Stylize};
use pm3_common::protocol::ErrorReport;
use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub struct Settings {
    /// Colours on stdout.
    pub color: bool,
    /// Colours on stderr (errors, spinner).
    pub color_err: bool,
    /// `--json`: machine-readable output.
    pub json: bool,
    /// `--timeout`: how long to wait for the daemon's reply.
    pub timeout: Option<Duration>,
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();

pub fn init(no_color: bool, json: bool, timeout: Option<Duration>) {
    let env_off = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty())
        || std::env::var("TERM").is_ok_and(|t| t == "dumb");
    let allowed = !no_color && !env_off && !json;
    let _ = SETTINGS.set(Settings {
        color: allowed && std::io::stdout().is_terminal(),
        color_err: allowed && std::io::stderr().is_terminal(),
        json,
        timeout,
    });
}

pub fn settings() -> &'static Settings {
    SETTINGS.get_or_init(|| Settings {
        color: false,
        color_err: false,
        json: false,
        timeout: None,
    })
}

pub fn json() -> bool {
    settings().json
}

#[cfg(test)]
thread_local! {
    /// Colours and glyphs for one test: snapshots in both looks.
    static TEST_LOOK: std::cell::Cell<Option<(bool, &'static Glyphs)>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` with colours on or off and these glyphs, in this thread.
#[cfg(test)]
pub fn with_look<R>(color: bool, glyphs: &'static Glyphs, f: impl FnOnce() -> R) -> R {
    TEST_LOOK.with(|l| l.set(Some((color, glyphs))));
    let r = f();
    TEST_LOOK.with(|l| l.set(None));
    r
}

fn color_out() -> bool {
    #[cfg(test)]
    if let Some((color, _)) = TEST_LOOK.with(|l| l.get()) {
        return color;
    }
    settings().color
}

/// `text` in `color` when stdout gets colours.
pub fn paint(text: impl AsRef<str>, color: Color) -> String {
    paint_if(color_out(), text.as_ref(), color)
}

/// `text` in `color` when stderr gets colours.
pub fn paint_err(text: impl AsRef<str>, color: Color) -> String {
    paint_if(settings().color_err, text.as_ref(), color)
}

fn paint_if(on: bool, text: &str, color: Color) -> String {
    if on {
        text.with(color).to_string()
    } else {
        text.to_string()
    }
}

pub fn bold(text: impl AsRef<str>) -> String {
    if color_out() {
        text.as_ref().bold().to_string()
    } else {
        text.as_ref().to_string()
    }
}

pub fn dim(text: impl AsRef<str>) -> String {
    paint(text, Color::DarkGrey)
}

/// The characters the CLI draws with.
///
/// The default set keeps to what the console fonts of Windows and PuTTY have
/// (Consolas, Lucida Console, Courier New: the WGL4 set): box drawing with
/// square corners, `● ○ ◊ × √ ▲ █ ░ ▒ ▓`. Arrows such as `↺` `↻`, heavy check
/// marks, Braille spinners and the thin bars `▁▂▃` show as empty boxes there.
/// `TERM=dumb` and a locale without UTF-8 get plain ASCII.
pub struct Glyphs {
    pub ok: &'static str,
    pub fail: &'static str,
    pub warn: &'static str,
    pub running: &'static str,
    pub stopped: &'static str,
    pub exited: &'static str,
    pub restarting: &'static str,
    pub errored: &'static str,
    /// Separator between the name and a log line, stdout and stderr.
    pub out_bar: &'static str,
    pub err_bar: &'static str,
    pub ellipsis: &'static str,
    /// Between items of one line: `1 running · 2 stopped`.
    pub dot: &'static str,
    pub arrow: &'static str,
    pub spinner: &'static [&'static str],
    /// `┌ ─ ┬ ┐ │ ├ ┼ ┤ └ ┴ ┘`
    pub frame: [&'static str; 11],
}

pub const UNICODE: Glyphs = Glyphs {
    ok: "√",
    fail: "×",
    warn: "▲",
    running: "●",
    stopped: "○",
    exited: "○",
    restarting: "◊",
    errored: "×",
    out_bar: "│",
    err_bar: "║",
    ellipsis: "…",
    dot: "·",
    arrow: "→",
    spinner: &["░", "▒", "▓", "█", "▓", "▒"],
    frame: ["┌", "─", "┬", "┐", "│", "├", "┼", "┤", "└", "┴", "┘"],
};

pub const ASCII: Glyphs = Glyphs {
    ok: "+",
    fail: "x",
    warn: "!",
    running: "*",
    stopped: "o",
    exited: "o",
    restarting: "~",
    errored: "x",
    out_bar: "|",
    err_bar: "!",
    ellipsis: "~",
    dot: "-",
    arrow: "->",
    spinner: &["|", "/", "-", "\\"],
    frame: ["+", "-", "+", "+", "|", "+", "+", "+", "+", "+", "+"],
};

static GLYPHS: OnceLock<&'static Glyphs> = OnceLock::new();

/// Plain ASCII for `TERM=dumb` or a locale without UTF-8 (the first of
/// `LC_ALL`, `LC_CTYPE`, `LANG` that is set). No locale at all is taken as
/// UTF-8, like every terminal of the last decade. `PM3_GLYPHS=ascii` or
/// `unicode` decides by hand.
pub fn wants_ascii(var: impl Fn(&str) -> Option<String>) -> bool {
    match var("PM3_GLYPHS").as_deref() {
        Some("ascii") => return true,
        Some("unicode") => return false,
        _ => {}
    }
    if var("TERM").is_some_and(|t| t == "dumb") {
        return true;
    }
    let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|k| var(k).filter(|v| !v.is_empty()));
    match locale {
        Some(l) => {
            let l = l.to_ascii_lowercase();
            !(l.contains("utf-8") || l.contains("utf8"))
        }
        None => false,
    }
}

pub fn glyphs() -> &'static Glyphs {
    #[cfg(test)]
    if let Some((_, g)) = TEST_LOOK.with(|l| l.get()) {
        return g;
    }
    GLYPHS.get_or_init(|| {
        if wants_ascii(|k| std::env::var(k).ok()) {
            &ASCII
        } else {
            &UNICODE
        }
    })
}

pub fn ok_mark() -> &'static str {
    glyphs().ok
}
pub fn fail_mark() -> &'static str {
    glyphs().fail
}
pub fn warn_mark() -> &'static str {
    glyphs().warn
}

/// Terminal width, or 120 when not a terminal.
pub fn width() -> usize {
    crossterm::terminal::size()
        .map(|(w, _)| w as usize)
        .ok()
        .filter(|w| *w >= 20 && std::io::stdout().is_terminal())
        .unwrap_or(120)
}

/// The error block on stderr:
///
/// ```text
/// ✖ pm3: cannot start api
///   cause       the executable does not exist
///   executable  /usr/bin/nod
///   hint: ...
/// ```
pub fn render_error(report: &ErrorReport) -> String {
    let mut out = format!(
        "{} {}",
        paint_err(fail_mark(), Color::Red),
        paint_err(format!("pm3: {}", report.message), Color::Red)
    );
    let key_width = report
        .details
        .iter()
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(0)
        .min(28);
    for (k, v) in &report.details {
        let mut lines = v.lines();
        let first = lines.next().unwrap_or("");
        out.push_str(&format!(
            "\n  {}  {first}",
            paint_err(format!("{k:<key_width$}"), Color::DarkGrey)
        ));
        for more in lines {
            out.push_str(&format!("\n  {:key_width$}  {more}", ""));
        }
    }
    for hint in &report.hints {
        out.push_str(&format!("\n  {} {hint}", paint_err("hint:", Color::Cyan)));
    }
    out
}

/// Prints the error block (or, with `--json`, the report as JSON) and exits 1.
pub fn fail(report: &ErrorReport) -> ! {
    if json() {
        println!("{}", serde_json::json!({ "ok": false, "error": report }));
    } else {
        eprintln!("{}", render_error(report));
    }
    std::process::exit(1);
}

/// A spinner on stderr while waiting for the daemon; nothing when stderr is
/// not a terminal.
pub struct Spinner {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Spinner {
    pub fn start(message: impl Into<String>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        if !std::io::stderr().is_terminal() || json() {
            return Self { stop, thread: None };
        }
        let message = message.into();
        let flag = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            let frames = glyphs().spinner;
            // Quick replies show no spinner at all.
            std::thread::sleep(Duration::from_millis(150));
            let mut i = 0;
            let mut err = std::io::stderr();
            while !flag.load(Ordering::Relaxed) {
                let _ = write!(
                    err,
                    "\r{} {message}",
                    paint_err(frames[i % frames.len()], Color::Cyan)
                );
                let _ = err.flush();
                i += 1;
                std::thread::sleep(Duration::from_millis(120));
            }
            if i > 0 {
                let _ = write!(err, "\r\x1b[2K");
                let _ = err.flush();
            }
        });
        Self {
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn fmt_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= KB * KB * KB {
        format!("{:.2} GB", b / KB / KB / KB)
    } else if b >= KB * KB {
        format!("{:.1} MB", b / KB / KB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn fmt_duration(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {}s", s / 60, s % 60),
        s if s < 86_400 => format!("{}h {}m", s / 3600, s / 60 % 60),
        s => format!("{}d {}h", s / 86_400, s / 3600 % 24),
    }
}

pub fn fmt_ms(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.1} s", ms as f64 / 1000.0)
    }
}

/// Colour for a load figure: green, yellow above `warn`, red above `bad`.
pub fn load_color(value: f64, warn: f64, bad: f64) -> Color {
    if value >= bad {
        Color::Red
    } else if value >= warn {
        Color::Yellow
    } else {
        Color::Green
    }
}

/// A stable colour per process id, for log prefixes.
pub fn id_color(id: u64) -> Color {
    const PALETTE: [Color; 6] = [
        Color::Cyan,
        Color::Magenta,
        Color::Blue,
        Color::Yellow,
        Color::Green,
        Color::DarkCyan,
    ];
    PALETTE[(id % PALETTE.len() as u64) as usize]
}

/// Pads/truncates to `width` display columns.
pub fn fit(text: &str, width: usize) -> String {
    use unicode_width::UnicodeWidthStr;
    let w = text.width();
    if w <= width {
        return format!("{text}{}", " ".repeat(width - w));
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if used + cw + 1 > width {
            break;
        }
        out.push(c);
        used += cw;
    }
    out.push_str(glyphs().ellipsis);
    used += 1;
    format!("{out}{}", " ".repeat(width.saturating_sub(used)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_block_lists_details_and_hints() {
        let r = ErrorReport::new("cannot start api")
            .detail("cause", "no such file")
            .detail("executable", "/usr/bin/nod")
            .hint("check the path");
        let text = render_error(&r);
        assert!(text.contains("pm3: cannot start api"), "{text}");
        assert!(text.contains("  cause       no such file"), "{text}");
        assert!(text.contains("  executable  /usr/bin/nod"), "{text}");
        assert!(text.contains("hint: check the path"), "{text}");
    }

    #[test]
    fn ascii_for_dumb_terminals_and_other_locales() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert!(!wants_ascii(env(&[])));
        assert!(!wants_ascii(env(&[("LANG", "en_US.UTF-8")])));
        assert!(!wants_ascii(env(&[("LANG", "C.utf8"), ("TERM", "xterm")])));
        assert!(wants_ascii(env(&[("TERM", "dumb"), ("LANG", "C.UTF-8")])));
        assert!(wants_ascii(env(&[("LANG", "C")])));
        // LC_ALL wins over LANG; an empty one does not count.
        assert!(wants_ascii(env(&[
            ("LC_ALL", "POSIX"),
            ("LANG", "en_US.UTF-8")
        ])));
        assert!(!wants_ascii(env(&[
            ("LC_ALL", ""),
            ("LANG", "en_US.UTF-8")
        ])));
        assert!(wants_ascii(env(&[("PM3_GLYPHS", "ascii")])));
        assert!(!wants_ascii(env(&[
            ("PM3_GLYPHS", "unicode"),
            ("LANG", "C")
        ])));
    }

    #[test]
    fn glyphs_stay_in_the_console_fonts() {
        // Consolas, Lucida Console and Courier New all have these (WGL4).
        const SAFE: &str = "√×▲●○◊│║…·→░▒▓█┌─┬┐├┼┤└┴┘";
        let g = &UNICODE;
        for s in [
            g.ok,
            g.fail,
            g.warn,
            g.running,
            g.stopped,
            g.exited,
            g.restarting,
            g.errored,
            g.out_bar,
            g.err_bar,
            g.ellipsis,
            g.dot,
            g.arrow,
        ]
        .iter()
        .chain(g.spinner)
        .chain(&g.frame)
        {
            assert!(s.chars().all(|c| SAFE.contains(c)), "{s}");
        }
        let a = &ASCII;
        for s in [
            a.ok,
            a.fail,
            a.warn,
            a.running,
            a.stopped,
            a.restarting,
            a.errored,
            a.out_bar,
            a.err_bar,
            a.ellipsis,
            a.dot,
            a.arrow,
        ]
        .iter()
        .chain(a.spinner)
        .chain(&a.frame)
        {
            assert!(s.is_ascii(), "{s}");
        }
    }

    #[test]
    fn formatting() {
        assert_eq!(fmt_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(fmt_duration(3725), "1h 2m");
        assert_eq!(fmt_ms(1500), "1.5 s");
        assert_eq!(fit("abcdef", 4), "abc…");
        assert_eq!(fit("ab", 4), "ab  ");
    }
}
