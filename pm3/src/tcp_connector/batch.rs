//! `start`, `stop`, `restart`, `delete`, `flush`, `reset` and `revive`: one request,
//! then one line per process, with the error explained under it.

use crate::tcp_connector::{Result, send_command};
use crate::ui::{self, Spinner};
use crossterm::style::Color;
use pm3_common::protocol::{BatchReply, Command, ErrorReport, TargetOutcome};

/// Sends `cmd` and parses its [`BatchReply`], with a spinner meanwhile.
pub fn request(cmd: Command, waiting: &str) -> Result<BatchReply> {
    let reply = {
        let _spin = Spinner::start(waiting);
        send_command(cmd)?
    };
    serde_json::from_str(&reply).map_err(|e| {
        ErrorReport::new("unexpected reply from the daemon")
            .detail("cause", e)
            .detail("reply", reply.chars().take(200).collect::<String>())
            .hint("the CLI and the daemon are probably different versions; the installer updates both")
    })
}

fn label(o: &TargetOutcome) -> String {
    match (&o.name, o.id) {
        (Some(name), Some(id)) => format!("{} {}", ui::bold(name), ui::dim(format!("({id})"))),
        _ => ui::bold(&o.target),
    }
}

/// One line per outcome (and the error block under a failed one).
pub fn render(reply: &BatchReply) -> String {
    let mut out = Vec::new();
    for o in &reply.results {
        match &o.error {
            None => {
                let mut line = format!(
                    "{} {} {}",
                    ui::paint(ui::ok_mark(), Color::Green),
                    label(o),
                    reply.action
                );
                if o.ms >= 1 {
                    line.push_str(&ui::dim(format!(" in {}", ui::fmt_ms(o.ms))));
                }
                if let Some(note) = &o.note {
                    line.push_str(&ui::dim(format!(" · {note}")));
                }
                out.push(line);
            }
            Some(e) => {
                out.push(format!(
                    "{} {}  {}",
                    ui::paint(ui::fail_mark(), Color::Red),
                    label(o),
                    ui::paint(&e.message, Color::Red)
                ));
                let width = e
                    .details
                    .iter()
                    .map(|(k, _)| k.len())
                    .max()
                    .unwrap_or(0)
                    .min(24);
                for (k, v) in &e.details {
                    for (i, line) in v.lines().enumerate() {
                        let key = if i == 0 { k.as_str() } else { "" };
                        out.push(format!("    {}  {line}", ui::dim(format!("{key:<width$}"))));
                    }
                }
                for h in &e.hints {
                    out.push(format!("    {} {h}", ui::paint("hint:", Color::Cyan)));
                }
            }
        }
    }
    let failed = reply.results.iter().filter(|o| !o.ok()).count();
    if reply.results.is_empty() {
        out.push(ui::dim(format!("no processes; nothing {}", reply.action)));
    } else if reply.results.len() > 2 || (failed > 0 && reply.results.len() > 1) {
        let ok = reply.results.len() - failed;
        let mut summary = format!("{ok} {}", reply.action);
        if failed > 0 {
            summary.push_str(&format!(
                ", {}",
                ui::paint(format!("{failed} failed"), Color::Red)
            ));
        }
        out.push(ui::dim(ui::glyphs().frame[1].repeat(24)));
        out.push(summary);
    }
    out.join("\n")
}

/// Prints the outcome (`--json`: the reply itself) and exits 1 if any
/// target failed.
pub fn finish(reply: &BatchReply) {
    let failed = reply.results.iter().any(|o| !o.ok());
    if ui::json() {
        println!(
            "{}",
            serde_json::json!({ "ok": !failed, "action": reply.action, "results": reply.results })
        );
    } else {
        println!("{}", render(reply));
    }
    if failed {
        std::process::exit(1);
    }
}

/// `stop`, `restart`, `delete`, `flush`: checks the targets, then runs.
pub fn run_targets(action: &str, targets: Vec<String>, yes: bool) -> Result<()> {
    if targets.is_empty() && action != "flush" {
        return Err(ErrorReport::new(format!("{action} needs a process"))
            .detail("usage", format!("pm3 {action} NAME|ID ... | all"))
            .hint("see the names with: pm3 list"));
    }
    if action == "delete" && targets.iter().any(|t| t == "all") && !yes {
        confirm_delete_all()?;
    }
    let (cmd, waiting) = match action {
        "stop" => (Command::Stop { targets }, "stopping"),
        "restart" => (Command::Restart { targets }, "restarting"),
        "delete" => (Command::Delete { targets }, "deleting"),
        "reset" => (Command::Reset { targets }, "resetting"),
        _ => (Command::Flush { targets }, "flushing logs"),
    };
    let reply = request(cmd, waiting).map_err(|e| {
        if action == "reset" && e.details.iter().any(|(_, v)| v.contains("unknown variant")) {
            ErrorReport::new("the running daemon is older than pm3 0.6 and does not know reset")
                .hint(format!(
                    "restart it: sudo systemctl restart pm3-{}",
                    super::user_name()
                ))
        } else {
            e
        }
    })?;
    finish(&reply);
    Ok(())
}

/// `delete all` asks first on a terminal; elsewhere it needs `--yes`.
fn confirm_delete_all() -> Result<()> {
    use std::io::{BufRead, IsTerminal, Write};
    let names = super::status::fetch()
        .map(|list| list.iter().map(|p| p.name.clone()).collect::<Vec<_>>())
        .unwrap_or_default();
    if names.is_empty() {
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        return Err(ErrorReport::new("delete all needs confirmation")
            .detail("would delete", names.join(", "))
            .hint("add --yes to delete every process without asking"));
    }
    eprint!(
        "{} delete all {} processes ({})? Their .env files and metrics go too. [y/N] ",
        ui::paint_err(ui::warn_mark(), Color::Yellow),
        names.len(),
        names.join(", ")
    );
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().lock().read_line(&mut answer);
    if matches!(answer.trim(), "y" | "Y" | "yes") {
        Ok(())
    } else {
        Err(ErrorReport::new("cancelled; nothing was deleted"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn o(name: &str, id: u64) -> TargetOutcome {
        TargetOutcome {
            target: name.into(),
            id: Some(id),
            name: Some(name.into()),
            ms: 412,
            note: None,
            error: None,
        }
    }

    #[test]
    fn lines_per_target_with_explained_failures() {
        let mut missing = TargetOutcome {
            target: "wrker".into(),
            id: None,
            name: None,
            ms: 0,
            note: None,
            error: Some(
                ErrorReport::new("no process named 'wrker'")
                    .detail("processes", "api (1), worker (2)")
                    .hint("did you mean 'worker'?"),
            ),
        };
        let mut skipped = o("web", 2);
        skipped.note = Some("was not running".into());
        missing.ms = 0;
        let reply = BatchReply {
            action: "stopped".into(),
            results: vec![o("api", 1), skipped, missing],
        };
        let text = ui::with_look(false, &ui::UNICODE, || render(&reply));
        assert!(text.contains("√ api (1) stopped in 412 ms"), "{text}");
        assert!(text.contains("· was not running"), "{text}");
        assert!(text.contains("× wrker  no process named 'wrker'"), "{text}");
        assert!(
            text.contains("    processes  api (1), worker (2)"),
            "{text}"
        );
        assert!(text.contains("hint: did you mean 'worker'?"), "{text}");
        assert!(text.contains("2 stopped, 1 failed"), "{text}");
    }
}
