//! Alerts: messages to the channels of `pm3.kdl` (`notify "telegram" …`,
//! `"slack"`, `"webhook"`), sent off the daemon's hot path.
//!
//! - At most one message per entity in 5 minutes; what comes meanwhile is
//!   counted and named in the next one. "Resolved" and critical ones always go.
//! - A message that could not be sent waits in memory and in
//!   `~/.pm3/notify/queue.jsonl` (at most 1 MB) and is tried again after
//!   1, 5 and 30 minutes, then every 30 minutes for a day.
//! - Secrets come from `~/.pm3/.env` or the daemon's environment, read
//!   when a message goes out; they are never written anywhere by pm3.

use crate::notices::Level;
use pm3_common::watch::Channel;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub struct Alert {
    pub who: String,
    pub level: Level,
    pub title: String,
    pub body: Option<String>,
    pub resolved: bool,
}

/// A message on its way to one channel.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Pending {
    channel: usize,
    who: String,
    level: String,
    text: String,
    at: i64,
    tries: u32,
    next: i64,
}

static TX: OnceLock<mpsc::UnboundedSender<Alert>> = OnceLock::new();

/// Hands an alert to the sender; nothing happens when no channel is set.
pub fn send(a: Alert) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(a);
    }
}

fn channels() -> &'static [Channel] {
    &crate::daemon_config::settings().notify
}

pub fn host() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .unwrap_or_else(|| "pm3".into())
}

/// `~/.pm3/.env`, then the daemon's environment.
pub fn secret(name: &str) -> Option<String> {
    let file = pm3_common::paths::pm3_home_dir().join(".env");
    if let Ok(iter) = dotenvy::from_path_iter(&file) {
        for (k, v) in iter.flatten() {
            if k == name {
                return Some(v);
            }
        }
    }
    std::env::var(name).ok()
}

fn queue_file() -> std::path::PathBuf {
    pm3_common::paths::pm3_home_dir()
        .join("notify")
        .join("queue.jsonl")
}

fn now() -> i64 {
    pm3_common::time::now_unix_ms() / 1000
}

/// The text of a message: `✕ db@host: title`, then the details.
fn render(a: &Alert, suppressed: u32) -> String {
    let mark = match (a.resolved, a.level) {
        (true, _) => "✓",
        (_, Level::Critical) => "✕",
        (_, Level::Warn) => "!",
        _ => "·",
    };
    let mut t = format!("{mark} {}@{}: {}", a.who, host(), a.title);
    if let Some(b) = &a.body {
        t.push('\n');
        t.push_str(b);
    }
    if suppressed > 0 {
        t.push_str(&format!(
            "\n(+{suppressed} more about {} in the last 5 minutes)",
            a.who
        ));
    }
    t
}

/// Sends one text to one channel.
pub async fn deliver(c: &Channel, who: &str, level: &str, text: &str) -> anyhow::Result<()> {
    let need = |k: &str| -> anyhow::Result<String> {
        let var = c
            .props
            .get(k)
            .ok_or_else(|| anyhow::anyhow!("{} has no {k}", c.kind))?;
        secret(var).ok_or_else(|| {
            anyhow::anyhow!(
                "{var} is not set: put it in ~/.pm3/.env (notify \"{}\")",
                c.kind
            )
        })
    };
    let (url, body) = match c.kind.as_str() {
        "telegram" => {
            let token = need("token-env")?;
            let chat = c.props.get("chat").cloned().unwrap_or_default();
            (
                format!("https://api.telegram.org/bot{token}/sendMessage"),
                serde_json::json!({ "chat_id": chat, "text": text, "disable_web_page_preview": true }),
            )
        }
        "slack" => (need("webhook-env")?, serde_json::json!({ "text": text })),
        _ => (
            need("url-env")?,
            serde_json::json!({
                "who": who, "level": level, "text": text, "host": host(), "at": now(),
            }),
        ),
    };
    let a = crate::http::post(
        &url,
        "application/json",
        &[],
        body.to_string().as_bytes(),
        Duration::from_secs(15),
    )
    .await
    // The URL of telegram holds the token: say only the channel.
    .map_err(|e| anyhow::anyhow!("{}: {}", c.label(), redact(&e.to_string(), &url)))?;
    if !a.ok() {
        anyhow::bail!(
            "{}: {} {}",
            c.label(),
            a.status,
            redact(a.body.trim(), &url)
        );
    }
    Ok(())
}

fn redact(text: &str, url: &str) -> String {
    let mut t = text.replace(url, "<url>");
    if let Some(i) = url.find("/bot") {
        let token = url[i + 4..].split('/').next().unwrap_or("");
        if !token.is_empty() {
            t = t.replace(token, "<token>");
        }
    }
    t
}

/// `pm3 notify test`: a message to every channel now; what each said.
pub async fn test() -> Vec<(String, Result<(), String>)> {
    let mut out = Vec::new();
    for c in channels() {
        let r = deliver(
            c,
            "pm3",
            "info",
            &format!("· pm3@{}: a test message from pm3 notify test", host()),
        )
        .await
        .map_err(|e| format!("{e:#}"));
        out.push((c.label(), r));
    }
    out
}

/// Starts the sender (once, at daemon start).
pub fn start() {
    let (tx, mut rx) = mpsc::unbounded_channel::<Alert>();
    if TX.set(tx).is_err() {
        return;
    }
    tokio::spawn(async move {
        let mut queue: Vec<Pending> = load_queue();
        let mut last: HashMap<String, i64> = HashMap::new();
        let mut held: HashMap<String, u32> = HashMap::new();
        let mut tick = tokio::time::interval(Duration::from_secs(20));
        loop {
            tokio::select! {
                a = rx.recv() => {
                    let Some(a) = a else { return };
                    if channels().is_empty() {
                        continue;
                    }
                    let t = now();
                    let quiet = last.get(&a.who).is_some_and(|l| t - l < 300);
                    if quiet && !a.resolved && a.level != Level::Critical {
                        *held.entry(a.who.clone()).or_default() += 1;
                        continue;
                    }
                    last.insert(a.who.clone(), t);
                    let text = render(&a, held.remove(&a.who).unwrap_or(0));
                    for (i, _) in channels().iter().enumerate() {
                        queue.push(Pending {
                            channel: i,
                            who: a.who.clone(),
                            level: a.level.as_str().into(),
                            text: text.clone(),
                            at: t,
                            tries: 0,
                            next: t,
                        });
                    }
                    flush(&mut queue).await;
                }
                _ = tick.tick() => {
                    if !queue.is_empty() {
                        flush(&mut queue).await;
                    }
                }
            }
        }
    });
}

/// Tries what is due; keeps what failed, for later.
async fn flush(queue: &mut Vec<Pending>) {
    let t = now();
    let mut keep = Vec::new();
    for mut p in std::mem::take(queue) {
        if p.next > t {
            keep.push(p);
            continue;
        }
        let Some(c) = channels().get(p.channel) else {
            continue;
        };
        match deliver(c, &p.who, &p.level, &p.text).await {
            Ok(()) => {}
            Err(e) => {
                p.tries += 1;
                let wait = match p.tries {
                    1 => 60,
                    2 => 300,
                    _ => 1800,
                };
                if t - p.at < 86_400 {
                    eprintln!(
                        "[pm3] alert not sent ({e:#}); trying again in {}m",
                        wait / 60
                    );
                    p.next = t + wait;
                    keep.push(p);
                } else {
                    eprintln!("[pm3] alert dropped after a day of failures: {e:#}");
                }
            }
        }
    }
    *queue = keep;
    save_queue(queue);
}

static SAVED: Mutex<bool> = Mutex::new(false);

fn save_queue(queue: &[Pending]) {
    let file = queue_file();
    let mut was = SAVED.lock().unwrap_or_else(|e| e.into_inner());
    if queue.is_empty() {
        if *was {
            let _ = std::fs::remove_file(&file);
            *was = false;
        }
        return;
    }
    let mut text = String::new();
    // The newest first, up to 1 MB.
    for p in queue.iter().rev() {
        let line = serde_json::to_string(p).unwrap_or_default();
        if text.len() + line.len() > 1 << 20 {
            break;
        }
        text.push_str(&line);
        text.push('\n');
    }
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if crate::engines::lock::write_private(&file, text.as_bytes()).is_ok() {
        *was = true;
    }
}

fn load_queue() -> Vec<Pending> {
    let q: Vec<Pending> = std::fs::read_to_string(queue_file())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    if !q.is_empty() {
        *SAVED.lock().unwrap_or_else(|e| e.into_inner()) = true;
    }
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_and_secrets_in_errors() {
        let a = Alert {
            who: "db".into(),
            level: Level::Critical,
            title: "disk 98% full".into(),
            body: Some("pm3 db backups db".into()),
            resolved: false,
        };
        let t = render(&a, 2);
        assert!(t.starts_with("✕ db@") && t.contains("disk 98% full"), "{t}");
        assert!(t.contains("+2 more"), "{t}");
        let url = "https://api.telegram.org/bot123:SECRET/sendMessage";
        let r = redact(&format!("error sending to {url}: 123:SECRET refused"), url);
        assert!(!r.contains("SECRET"), "{r}");
    }
}
