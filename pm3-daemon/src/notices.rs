//! What needs a person's attention. A notice stays while its cause lasts
//! (a full disk, a failed backup, an update waiting): `pm3 ls` shows it
//! under the table, and alerts are sent when it comes, when it gets worse
//! and when it is over. An event happens once (a crash, a failed job).

use serde::Serialize;
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Warn,
    Critical,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Critical => "critical",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Notice {
    /// What it is about, for replacing and clearing it: `disk:/var`.
    pub key: String,
    /// The entity, or `pm3`, or a path.
    pub who: String,
    pub level: Level,
    pub text: String,
    /// The command that helps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    pub since: i64,
}

static ACTIVE: Mutex<Vec<Notice>> = Mutex::new(Vec::new());

fn now() -> i64 {
    pm3_common::time::now_unix_ms() / 1000
}

/// Sets a notice; an alert goes out when it is new, or its level or text changed.
pub fn raise(key: &str, who: &str, level: Level, text: &str, hint: Option<&str>) {
    let mut send = false;
    {
        let mut all = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        match all.iter_mut().find(|n| n.key == key) {
            Some(n) => {
                if n.level != level || n.text != text {
                    send = level > n.level || n.text != text;
                    n.level = level;
                    n.text = text.to_string();
                    n.hint = hint.map(str::to_string);
                }
            }
            None => {
                all.push(Notice {
                    key: key.to_string(),
                    who: who.to_string(),
                    level,
                    text: text.to_string(),
                    hint: hint.map(str::to_string),
                    since: now(),
                });
                send = true;
            }
        }
    }
    if send {
        eprintln!("[pm3] ! {who}: {text}");
        crate::alerts::send(crate::alerts::Alert {
            who: who.to_string(),
            level,
            title: text.to_string(),
            body: hint.map(str::to_string),
            resolved: false,
        });
    }
}

/// The cause is gone: the notice goes, and "resolved" is sent.
pub fn clear(key: &str) {
    let gone = {
        let mut all = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        let at = all.iter().position(|n| n.key == key);
        at.map(|i| all.remove(i))
    };
    if let Some(n) = gone
        && n.level > Level::Info
    {
        eprintln!("[pm3] resolved {}: {}", n.who, n.text);
        crate::alerts::send(crate::alerts::Alert {
            who: n.who,
            level: Level::Info,
            title: format!("resolved: {}", n.text),
            body: None,
            resolved: true,
        });
    }
}

/// Clears every notice whose key starts with `prefix` (an entity removed).
pub fn clear_prefix(prefix: &str) {
    let keys: Vec<String> = ACTIVE
        .lock()
        .map(|a| {
            a.iter()
                .filter(|n| n.key.starts_with(prefix))
                .map(|n| n.key.clone())
                .collect()
        })
        .unwrap_or_default();
    for k in keys {
        clear(&k);
    }
}

pub fn is_active(key: &str) -> bool {
    ACTIVE
        .lock()
        .map(|a| a.iter().any(|n| n.key == key))
        .unwrap_or(false)
}

/// The notices, worst first.
pub fn active() -> Vec<Notice> {
    let mut all = ACTIVE.lock().map(|a| a.clone()).unwrap_or_default();
    all.sort_by(|a, b| b.level.cmp(&a.level).then(a.since.cmp(&b.since)));
    all
}

/// Something that happened once.
pub fn event(who: &str, level: Level, title: &str, body: Option<String>) {
    eprintln!("[pm3] {} {who}: {title}", level.as_str());
    crate::alerts::send(crate::alerts::Alert {
        who: who.to_string(),
        level,
        title: title.to_string(),
        body,
        resolved: false,
    });
}

/// The notices as `pm3 ls` gets them: one `notice=…` line each, after the
/// processes (older CLIs skip lines without a name).
pub fn list_lines() -> Vec<String> {
    let enc = |s: &str| -> String {
        let mut out = String::new();
        for &b in s.as_bytes() {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out
    };
    active()
        .into_iter()
        .map(|n| {
            let mut l = format!(
                "notice={}&who={}&level={}&text={}",
                enc(&n.key),
                enc(&n.who),
                n.level.as_str(),
                enc(&n.text)
            );
            if let Some(h) = &n.hint {
                l.push_str(&format!("&hint={}", enc(h)));
            }
            l
        })
        .collect()
}
