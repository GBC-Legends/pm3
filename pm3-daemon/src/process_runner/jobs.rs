//! Jobs: a command run on a schedule (or by `pm3 job run`), each run with a
//! number, a result and an entry in `~/.pm3/jobs/NAME/runs.kdl`. Runs share
//! one log, each between a header and a footer line:
//!
//! ```text
//! [pm3] ── run #42 · 2026-12-28 03:00:00 +03:00 · schedule ──
//! [pm3] ── run #42 succeeded · 4m 12s · exit 0 ──
//! ```

use super::pm3_process::PmProcess;
use crate::utils::pm3_safe_dir::pm3_home_dir_safe;
use pm3_common::config::JobSettings;
use pm3_common::cron::Cron;
use pm3_common::protocol::{ErrorReport, JobAction};
use pm3_common::time::Civil;
use pm3_common::tz::Zone;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::oneshot;

/// How a run ended (or that it still runs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Running,
    Succeeded,
    Failed,
    Timeout,
    /// Not started: the previous run was still going (`concurrency forbid`).
    Skipped,
    /// Stopped by `pm3 job cancel`, `pm3 stop` or a newer run (`replace`).
    Cancelled,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Running => "running",
            Outcome::Succeeded => "succeeded",
            Outcome::Failed => "failed",
            Outcome::Timeout => "timeout",
            Outcome::Skipped => "skipped",
            Outcome::Cancelled => "cancelled",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "running" => Outcome::Running,
            "succeeded" => Outcome::Succeeded,
            "failed" => Outcome::Failed,
            "timeout" => Outcome::Timeout,
            "skipped" => Outcome::Skipped,
            "cancelled" => Outcome::Cancelled,
            _ => return None,
        })
    }

    /// Whether another try is due (with `retries`).
    pub fn retried(self) -> bool {
        matches!(self, Outcome::Failed | Outcome::Timeout)
    }

    /// `ok` / `failed` as `pm3 ls` shows the last run.
    pub fn short(self) -> &'static str {
        match self {
            Outcome::Succeeded => "ok",
            Outcome::Running => "running",
            Outcome::Skipped => "skipped",
            Outcome::Cancelled => "cancelled",
            Outcome::Failed | Outcome::Timeout => "failed",
        }
    }
}

/// Why a run started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trigger {
    Schedule,
    /// `pm3 job run`.
    Manual,
    /// Try `n` after a failed run.
    Retry(u32),
    /// Once after the daemon was down over a due time (`catch-up`).
    CatchUp,
    /// Before an entity that depends on the job starts (`depends-on`).
    DependsOn,
}

impl std::fmt::Display for Trigger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Trigger::Schedule => f.write_str("schedule"),
            Trigger::Manual => f.write_str("pm3 job run"),
            Trigger::Retry(n) => write!(f, "retry {n}"),
            Trigger::CatchUp => f.write_str("catch-up"),
            Trigger::DependsOn => f.write_str("depends-on"),
        }
    }
}

impl Trigger {
    fn parse(s: &str) -> Self {
        match s {
            "pm3 job run" => Trigger::Manual,
            "catch-up" => Trigger::CatchUp,
            "depends-on" => Trigger::DependsOn,
            _ => match s.strip_prefix("retry ").and_then(|n| n.parse().ok()) {
                Some(n) => Trigger::Retry(n),
                None => Trigger::Schedule,
            },
        }
    }

    /// The try this is: 0 for the first.
    pub fn attempt(&self) -> u32 {
        match self {
            Trigger::Retry(n) => *n,
            _ => 0,
        }
    }
}

/// One run in the history.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRecord {
    pub number: u64,
    pub trigger: Trigger,
    /// When the schedule wanted it (Unix ms); the delay to `start_ms` is
    /// the scheduler's accuracy.
    pub due_ms: Option<i64>,
    pub start_ms: i64,
    pub end_ms: Option<i64>,
    pub outcome: Outcome,
    pub code: Option<i32>,
    pub signal: Option<i32>,
    /// The most memory its process tree used, in bytes (sampled each second).
    pub peak_mem: u64,
}

impl RunRecord {
    fn render(&self) -> String {
        let mut out = format!(
            "run {} trigger={} start={}",
            self.number,
            pm3_common::kdl::KdlValue::String(self.trigger.to_string()),
            self.start_ms
        );
        if let Some(due) = self.due_ms {
            out.push_str(&format!(" due={due}"));
        }
        if let Some(end) = self.end_ms {
            out.push_str(&format!(" end={end}"));
        }
        out.push_str(&format!(" result=\"{}\"", self.outcome.as_str()));
        if let Some(code) = self.code {
            out.push_str(&format!(" code={code}"));
        }
        if let Some(signal) = self.signal {
            out.push_str(&format!(" signal={signal}"));
        }
        if self.peak_mem > 0 {
            out.push_str(&format!(" peak-mem={}", self.peak_mem));
        }
        out
    }

    pub fn duration_ms(&self) -> Option<i64> {
        self.end_ms.map(|e| e - self.start_ms)
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "run": self.number,
            "trigger": self.trigger.to_string(),
            "due": self.due_ms,
            "start": self.start_ms,
            "end": self.end_ms,
            "result": self.outcome.as_str(),
            "code": self.code,
            "signal": self.signal,
            "peak_mem": self.peak_mem,
        })
    }
}

pub fn history_path(name: &str) -> PathBuf {
    pm3_home_dir_safe().join("jobs").join(name).join("runs.kdl")
}

/// The runs in `runs.kdl`, oldest first. A damaged file loses only the
/// lines that cannot be read.
pub fn load(name: &str) -> Vec<RunRecord> {
    let Ok(text) = std::fs::read_to_string(history_path(name)) else {
        return Vec::new();
    };
    parse(&text)
}

fn parse(text: &str) -> Vec<RunRecord> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Ok(doc) = line.parse::<pm3_common::kdl::KdlDocument>() else {
            continue;
        };
        for node in doc.nodes() {
            if node.name().value() != "run" {
                continue;
            }
            let int = |key: &str| node.get(key).and_then(|v| v.as_integer()).map(|v| v as i64);
            let text = |key: &str| node.get(key).and_then(|v| v.as_string());
            let (Some(number), Some(start)) = (
                node.entries()
                    .iter()
                    .find(|e| e.name().is_none())
                    .and_then(|e| e.value().as_integer()),
                int("start"),
            ) else {
                continue;
            };
            let outcome = text("result")
                .and_then(Outcome::parse)
                .unwrap_or(Outcome::Failed);
            out.push(RunRecord {
                number: number as u64,
                trigger: Trigger::parse(text("trigger").unwrap_or("schedule")),
                due_ms: int("due"),
                start_ms: start,
                end_ms: int("end"),
                // A run that was going when the daemon stopped did not finish.
                outcome: if outcome == Outcome::Running {
                    Outcome::Cancelled
                } else {
                    outcome
                },
                code: int("code").map(|c| c as i32),
                signal: int("signal").map(|c| c as i32),
                peak_mem: int("peak-mem").unwrap_or(0).max(0) as u64,
            });
        }
    }
    out
}

/// Writes the history, the newest `keep` runs, through a temporary file.
pub fn save(name: &str, runs: &[RunRecord], keep: u32) -> std::io::Result<()> {
    let path = history_path(name);
    let dir = path.parent().expect("history has a directory");
    std::fs::create_dir_all(dir)?;
    let skip = runs.len().saturating_sub(keep.max(1) as usize);
    let mut text = format!("// Runs of job {name}, oldest first. Written by the pm3 daemon.\n");
    for run in &runs[skip..] {
        text.push_str(&run.render());
        text.push('\n');
    }
    let tmp = dir.join("runs.kdl.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)
}

/// The run that is going on.
#[derive(Debug)]
pub struct CurrentRun {
    pub record: RunRecord,
    /// When its `timeout` ends.
    pub deadline: Option<tokio::time::Instant>,
    /// Set when pm3 ended it: why.
    pub ended_by: Option<Outcome>,
}

/// A run beside the current one (`concurrency allow`); a task of its own
/// waits for it.
#[derive(Debug)]
pub struct OtherRun {
    pub record: RunRecord,
    pub pid: u32,
    pub ended_by: Option<Outcome>,
}

/// What a job keeps between runs.
#[derive(Debug)]
pub struct JobState {
    pub cron: Option<Cron>,
    pub zone: Zone,
    pub zone_warning: Option<String>,
    /// The next run the schedule wants (Unix ms).
    pub next_ms: Option<i64>,
    pub last_civil: Option<Civil>,
    pub history: Vec<RunRecord>,
    pub current: Option<CurrentRun>,
    /// Runs going on beside the current one (`concurrency allow`).
    pub others: Vec<OtherRun>,
    /// A failed run's next try, once its delay is over.
    pub retry: Option<Trigger>,
}

impl JobState {
    pub fn new(name: &str, settings: &JobSettings) -> Self {
        let (zone, zone_warning) = match &settings.timezone {
            Some(z) => match Zone::named(z) {
                Ok(zone) => (zone, None),
                Err(e) => (Zone::utc(), Some(format!("{e}; the schedule runs in UTC"))),
            },
            None => (
                pm3_common::time::local_zone().clone(),
                pm3_common::time::local_zone_warning().map(str::to_string),
            ),
        };
        Self {
            cron: Cron::parse(&settings.schedule).ok(),
            zone,
            zone_warning,
            next_ms: None,
            last_civil: None,
            history: load(name),
            current: None,
            others: Vec::new(),
            retry: None,
        }
    }

    /// The first time the schedule wants a run after `after_ms`.
    pub fn next_after(&self, after_ms: i64) -> Option<i64> {
        let cron = self.cron.as_ref()?;
        if cron.every_ms().is_some() {
            // Counted from the last scheduled run, or from now.
            let since = self
                .history
                .iter()
                .rev()
                .find(|r| r.trigger == Trigger::Schedule)
                .map_or(after_ms, |r| r.due_ms.unwrap_or(r.start_ms));
            return cron.next_every(since, after_ms);
        }
        cron.next_in(
            after_ms.div_euclid(1000),
            &self.zone,
            self.last_civil.as_ref(),
        )
        .map(|s| s * 1000)
    }

    pub fn next_number(&self) -> u64 {
        let done = self.history.last().map_or(0, |r| r.number);
        let going = self.current.as_ref().map_or(0, |c| c.record.number);
        let others = self
            .others
            .iter()
            .map(|o| o.record.number)
            .max()
            .unwrap_or(0);
        done.max(going).max(others) + 1
    }

    /// Adds a finished run to the history (in number order) and writes it.
    pub fn record(&mut self, name: &str, run: RunRecord, keep: u32) {
        let at = self.history.partition_point(|r| r.number < run.number);
        self.history.insert(at, run);
        let skip = self.history.len().saturating_sub(keep.max(1) as usize);
        self.history.drain(..skip);
        if let Err(e) = save(name, &self.history, keep) {
            eprintln!("[pm3] cannot write the run history of {name}: {e}");
        }
    }

    /// The runs, the ones going on included, as `pm3 job history` shows them.
    pub fn runs(&self) -> Vec<&RunRecord> {
        let mut all: Vec<&RunRecord> = self.history.iter().collect();
        all.extend(self.current.iter().map(|c| &c.record));
        all.extend(self.others.iter().map(|o| &o.record));
        all.sort_by_key(|r| r.number);
        all
    }

    /// Whether a run was due while the daemon was down: the schedule had a
    /// time between the last run and now.
    pub fn missed(&self, now_ms: i64) -> bool {
        let Some(last) = self.history.last() else {
            return false;
        };
        self.next_after(last.start_ms)
            .is_some_and(|t| t < now_ms - 1000)
    }

    /// `[pm3] ── run #42 · 2026-12-28 03:00:00 +03:00 · schedule ──`
    pub fn header(&self, run: &RunRecord) -> String {
        let c = self.zone.civil(run.start_ms.div_euclid(1000));
        let off = c.offset;
        let sign = if off < 0 { '-' } else { '+' };
        format!(
            "[pm3] ── run #{} · {:04}-{:02}-{:02} {:02}:{:02}:{:02} {sign}{:02}:{:02} · {} ──",
            run.number,
            c.year,
            c.month,
            c.day,
            c.hour,
            c.minute,
            c.second,
            off.unsigned_abs() / 3600,
            off.unsigned_abs() / 60 % 60,
            run.trigger
        )
    }
}

/// `[pm3] ── run #42 succeeded · 4m 12s · exit 0 ──`
pub fn footer(run: &RunRecord) -> String {
    let took = run.duration_ms().map(took).unwrap_or_default();
    let how = match (run.code, run.signal) {
        (_, Some(sig)) => format!(" · signal {sig}"),
        (Some(code), None) => format!(" · exit {code}"),
        _ => String::new(),
    };
    format!(
        "[pm3] ── run #{} {} · {took}{how} ──",
        run.number,
        run.outcome.as_str()
    )
}

/// `850ms`, `12s`, `4m 12s`, `2h 5m`.
pub fn took(ms: i64) -> String {
    let ms = ms.max(0);
    let s = ms / 1000;
    match s {
        0 => format!("{ms}ms"),
        1..60 => format!("{s}s"),
        60..3600 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, s / 60 % 60),
    }
}

/// The blank lines before a run's header, so runs stand apart in the log.
pub const SEPARATOR: &str = "\n\n\n\n\n";

/// `pm3 job run|history|cancel` for one job.
pub(super) fn handle(
    p: Arc<PmProcess>,
    action: JobAction,
    reply: oneshot::Sender<anyhow::Result<String>>,
) {
    tokio::spawn(async move {
        let result = match action {
            JobAction::Run => p
                .run_job(Trigger::Manual, None)
                .await
                .map(|n| serde_json::json!({"job": p.proc_name.to_string(), "run": n}).to_string()),
            JobAction::Cancel => match p.cancel_job_runs().await {
                0 => Err(
                    ErrorReport::new(format!("{} has no run going on", p.proc_name))
                        .hint(format!("its runs: pm3 job history {}", p.proc_name))
                        .into(),
                ),
                n => Ok(
                    serde_json::json!({"job": p.proc_name.to_string(), "cancelled": n}).to_string(),
                ),
            },
            JobAction::History => Ok(p.job_history_json().await.to_string()),
        };
        let _ = reply.send(result);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(n: u64) -> RunRecord {
        RunRecord {
            number: n,
            trigger: Trigger::Retry(2),
            due_ms: Some(1_766_880_000_000),
            start_ms: 1_766_880_000_003,
            end_ms: Some(1_766_880_252_003),
            outcome: Outcome::Failed,
            code: Some(3),
            signal: None,
            peak_mem: 4096,
        }
    }

    #[test]
    fn history_lines_round_trip() {
        let runs = vec![record(1), record(2)];
        let text: String = runs.iter().map(|r| r.render() + "\n").collect();
        assert_eq!(parse(&text), runs);
        let mut going = record(3);
        going.outcome = Outcome::Running;
        going.end_ms = None;
        let back = parse(&going.render());
        assert_eq!(back[0].outcome, Outcome::Cancelled);
        // A broken line costs only itself.
        assert_eq!(
            parse(&format!("run \"x\n{}\n", record(4).render())).len(),
            1
        );
    }

    #[test]
    fn headers_and_footers() {
        let mut state = JobState::new("never-saved-job", &JobSettings::new("0 3 * * *".into()));
        state.zone = Zone::posix("MSK-3").unwrap();
        let mut run = record(42);
        run.trigger = Trigger::Schedule;
        run.start_ms = 1_766_880_000_000; // 2025-12-28 00:00 UTC
        assert_eq!(
            state.header(&run),
            "[pm3] ── run #42 · 2025-12-28 03:00:00 +03:00 · schedule ──"
        );
        run.end_ms = Some(run.start_ms + 252_000);
        run.outcome = Outcome::Succeeded;
        run.code = Some(0);
        assert_eq!(
            footer(&run),
            "[pm3] ── run #42 succeeded · 4m 12s · exit 0 ──"
        );
    }
}
