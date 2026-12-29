//! Alert rules: `alerts { memory; cpu; restarts; disk; backup-age }` of an
//! entity, its project or `pm3.kdl` (the nearest one says). A rule that holds
//! becomes a notice (and an alert); it goes when the rule no longer holds.
//! A process that gives up after repeated crashes is always a critical
//! notice, rules or not.

use crate::notices::{self, Level};
use pm3_common::watch::AlertRules;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Instant;

#[derive(Default)]
struct Seen {
    rules: AlertRules,
    mem_over: Option<Instant>,
    cpu_over: Option<Instant>,
    /// Unix ms of recent restarts.
    restarts: VecDeque<i64>,
}

static SEEN: Mutex<Option<HashMap<String, Seen>>> = Mutex::new(None);

fn with<R>(who: &str, f: impl FnOnce(&mut Seen) -> R) -> R {
    let mut g = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(HashMap::new)
        .entry(who.to_string())
        .or_default())
}

/// The rules of an entity: its own, then those of `pm3.kdl`.
pub fn effective(own: Option<&AlertRules>) -> AlertRules {
    let global = &crate::daemon_config::settings().alerts;
    match own {
        Some(r) => r.over(global),
        None => global.clone(),
    }
}

/// The rules last seen for `who` (a database's disk and backup age).
pub fn rules_of(who: &str) -> AlertRules {
    SEEN.lock()
        .ok()
        .and_then(|g| g.as_ref()?.get(who).map(|s| s.rules.clone()))
        .unwrap_or_else(|| effective(None))
}

fn mins(ms: u64) -> String {
    pm3_common::watch::short_duration(ms)
}

/// A sample of a running process (each second).
pub fn observe(who: &str, rules: &AlertRules, cpu: f32, mem: u64) {
    let now = Instant::now();
    let (mem_hit, cpu_hit) = with(who, |s| {
        s.rules = rules.clone();
        let mem_hit = match rules.memory {
            Some((limit, for_ms)) if mem > limit => {
                let since = *s.mem_over.get_or_insert(now);
                (now - since).as_millis() as u64 >= for_ms
            }
            _ => {
                s.mem_over = None;
                false
            }
        };
        let cpu_hit = match rules.cpu {
            Some((limit, for_ms)) if cpu as f64 > limit => {
                let since = *s.cpu_over.get_or_insert(now);
                (now - since).as_millis() as u64 >= for_ms
            }
            _ => {
                s.cpu_over = None;
                false
            }
        };
        (mem_hit, cpu_hit)
    });
    let mem_key = format!("alert:{who}:memory");
    if mem_hit && let Some((limit, for_ms)) = rules.memory {
        notices::raise(
            &mem_key,
            who,
            Level::Warn,
            &format!(
                "memory {} over {} for {}",
                crate::disk::human(mem),
                crate::disk::human(limit),
                mins(for_ms)
            ),
            Some(&format!("pm3 describe {who}")),
        );
    } else if !mem_hit && notices::is_active(&mem_key) {
        notices::clear(&mem_key);
    }
    let cpu_key = format!("alert:{who}:cpu");
    if cpu_hit && let Some((limit, for_ms)) = rules.cpu {
        notices::raise(
            &cpu_key,
            who,
            Level::Warn,
            &format!("CPU {cpu:.0}% over {limit:.0}% for {}", mins(for_ms)),
            Some(&format!("pm3 monit {who}")),
        );
    } else if !cpu_hit && notices::is_active(&cpu_key) {
        notices::clear(&cpu_key);
    }
    let gave_up = format!("errored:{who}");
    if notices::is_active(&gave_up) {
        notices::clear(&gave_up);
    }
}

/// A restart after a crash; the `restarts` rule counts them.
pub fn restarted(who: &str, code: i32, rules: &AlertRules) {
    let now = pm3_common::time::now_unix_ms();
    let (rule, n) = with(who, |s| {
        s.rules = rules.clone();
        let rule = s.rules.restarts;
        let window = rule.map_or(3_600_000, |(_, w)| w) as i64;
        s.restarts.push_back(now);
        while s.restarts.front().is_some_and(|t| now - t > window) {
            s.restarts.pop_front();
        }
        (rule, s.restarts.len() as u32)
    });
    let key = format!("alert:{who}:restarts");
    match rule {
        Some((limit, within)) if n >= limit => notices::raise(
            &key,
            who,
            Level::Warn,
            &format!(
                "restarted {n} times in {} (last exit code {code})",
                mins(within)
            ),
            Some(&format!("pm3 logs {who} --since {}", mins(within))),
        ),
        _ => {}
    }
}

/// Clears the restarts notice once the window has no more crashes (the
/// disk task calls this every 30 s).
pub fn sweep() {
    let now = pm3_common::time::now_unix_ms();
    let calm: Vec<String> = SEEN
        .lock()
        .ok()
        .map(|mut g| {
            g.get_or_insert_with(HashMap::new)
                .iter_mut()
                .filter_map(|(who, s)| {
                    let window = s.rules.restarts.map_or(3_600_000, |(_, w)| w) as i64;
                    while s.restarts.front().is_some_and(|t| now - t > window) {
                        s.restarts.pop_front();
                    }
                    let limit = s.rules.restarts.map_or(u32::MAX, |(n, _)| n);
                    ((s.restarts.len() as u32) < limit).then(|| who.clone())
                })
                .collect()
        })
        .unwrap_or_default();
    for who in calm {
        let key = format!("alert:{who}:restarts");
        if notices::is_active(&key) {
            notices::clear(&key);
        }
    }
    backup_age();
}

/// A process gave up: it crashed too often in a row.
pub fn gave_up(who: &str, code: i32, times: u32) {
    notices::raise(
        &format!("errored:{who}"),
        who,
        Level::Critical,
        &format!("stopped restarting: exited {times} times in a row (code {code})"),
        Some(&format!("pm3 logs {who} --err; then: pm3 restart {who}")),
    );
}

/// `backup-age`: the newest good backup of each database is recent enough.
fn backup_age() {
    #[cfg(feature = "backups")]
    for rt in crate::databases::runtimes() {
        let key = format!("alert:{}:backup-age", rt.name);
        let rule = rules_of(&rt.name).backup_age;
        let (Some(limit), false) = (rule, rt.settings.backups.is_empty()) else {
            if notices::is_active(&key) {
                notices::clear(&key);
            }
            continue;
        };
        if !rt.alive.load(std::sync::atomic::Ordering::Relaxed) {
            continue;
        }
        let newest = crate::databases::backup::records(&rt.state)
            .into_iter()
            .filter(|r| r.ok)
            .map(|r| r.at)
            .max();
        let now = pm3_common::time::now_unix_ms() / 1000;
        // From the first start, when there is none yet.
        let since = newest.unwrap_or(rt.started_unix);
        let age_ms = (now - since).max(0) as u64 * 1000;
        if age_ms > limit {
            notices::raise(
                &key,
                &rt.name,
                Level::Critical,
                &match newest {
                    Some(_) => format!("the newest good backup is {} old", mins(age_ms)),
                    None => format!("no good backup in {}", mins(age_ms)),
                },
                Some(&format!("pm3 db backups {}", rt.name)),
            );
        } else if notices::is_active(&key) {
            notices::clear(&key);
        }
    }
}
