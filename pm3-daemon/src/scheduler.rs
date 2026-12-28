//! Every timer of pm3 in one place: a single task owns a
//! [`pm3_common::wheel::Wheel`] and sleeps until its next deadline, with
//! 1 ms resolution. Scheduled starts (cron), restart delays, job retries
//! and timeouts and health checks all go through it; the 1 s runner tick
//! is left with sampling metrics and noticing exits.
//!
//! Timers set by a wall-clock time (a cron run at 03:00) are placed on the
//! monotonic clock and checked against the wall clock when they fire: one
//! that fires more than [`WALL_SLACK_MS`] before its time (the clock was
//! set back) is placed again. Once a minute the task compares the two
//! clocks; when they moved apart (the clock was set, the machine slept),
//! every wall-clock timer is placed again and those now past fire at once.

use pm3_common::wheel::{TimerId, Wheel};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tokio::time::Instant;

/// How far the wall clock may be off before timers are placed again.
pub const WALL_SLACK_MS: i64 = 250;
/// How often the two clocks are compared.
const DRIFT_CHECK: Duration = Duration::from_secs(60);

/// What a timer is for. A copy has at most one timer of each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(dead_code)] // Health: stage 6 of 0.7.0.
pub enum Purpose {
    /// The automatic restart after an exit, once its delay is over.
    Restart,
    /// The next scheduled run (a job) or restart (a process's `cron`).
    Cron,
    /// The next health check.
    Health,
    /// Another try of a job run that failed.
    Retry,
    /// The end of a job run's `timeout`.
    Timeout,
}

/// A timer: whose (the copy's runner key) and what for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    pub idx: u64,
    pub purpose: Purpose,
}

impl Key {
    pub fn new(idx: u64, purpose: Purpose) -> Self {
        Self { idx, purpose }
    }
}

/// A timer that went off.
#[derive(Debug, Clone, Copy)]
pub struct Fired {
    pub key: Key,
    /// For a wall-clock timer, the time it was set for (Unix ms).
    pub wall_ms: Option<i64>,
    /// How late the task woke up for it, in ms.
    pub late_ms: u64,
}

#[derive(Debug)]
enum Msg {
    At(Key, Instant),
    Wall(Key, i64),
    Cancel(Key),
    Forget(u64),
}

static TX: OnceLock<mpsc::UnboundedSender<Msg>> = OnceLock::new();

/// Starts the task; fired timers arrive on the returned channel. Before
/// this, and in unit tests, setting a timer does nothing.
pub fn init() -> mpsc::UnboundedReceiver<Fired> {
    let (tx, rx) = mpsc::unbounded_channel();
    let (out, fired) = mpsc::unbounded_channel();
    if TX.set(tx).is_ok() {
        tokio::spawn(run(rx, out));
    }
    fired
}

/// Whether the task runs (not in unit tests).
pub fn running() -> bool {
    TX.get().is_some()
}

fn send(msg: Msg) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(msg);
    }
}

/// Sets (or moves) the timer `key` to go off at `at`.
pub fn at(key: Key, at: Instant) {
    send(Msg::At(key, at));
}

/// Sets (or moves) the timer `key` to go off after `delay`.
pub fn after(key: Key, delay: Duration) {
    at(key, Instant::now() + delay);
}

/// Sets (or moves) the timer `key` to go off at a wall-clock time (Unix ms).
pub fn at_wall(key: Key, unix_ms: i64) {
    send(Msg::Wall(key, unix_ms));
}

pub fn cancel(key: Key) {
    send(Msg::Cancel(key));
}

/// Cancels every timer of a copy that is gone.
pub fn forget(idx: u64) {
    send(Msg::Forget(idx));
}

pub fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// The wheel and what it holds, apart from the task so it can be tested
/// without waiting.
struct Timers {
    origin: Instant,
    wheel: Wheel<Key>,
    /// Each live timer: its id in the wheel, and its wall-clock time.
    live: HashMap<Key, (TimerId, Option<i64>)>,
}

impl Timers {
    fn new(origin: Instant) -> Self {
        Self {
            origin,
            wheel: Wheel::new(0),
            live: HashMap::new(),
        }
    }

    fn ms(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.origin).as_millis() as u64
    }

    fn deadline(&self) -> Option<Instant> {
        self.wheel
            .next_deadline()
            .map(|ms| self.origin + Duration::from_millis(ms))
    }

    fn set(&mut self, key: Key, at: Instant, wall: Option<i64>) {
        self.cancel(key);
        // Rounded up: never before its time.
        let d = at.saturating_duration_since(self.origin);
        let ms = d.as_millis() as u64 + u64::from(d.subsec_nanos() % 1_000_000 != 0);
        let id = self.wheel.insert(ms, key);
        self.live.insert(key, (id, wall));
    }

    /// The monotonic time of a wall-clock time, by the clocks now.
    fn place_wall(&mut self, key: Key, unix_ms: i64, now: Instant, wall_now: i64) {
        let ahead = unix_ms.saturating_sub(wall_now).max(0) as u64;
        self.set(key, now + Duration::from_millis(ahead), Some(unix_ms));
    }

    fn cancel(&mut self, key: Key) {
        if let Some((id, _)) = self.live.remove(&key) {
            self.wheel.cancel(id);
        }
    }

    fn forget(&mut self, idx: u64) {
        let keys: Vec<Key> = self.live.keys().filter(|k| k.idx == idx).copied().collect();
        for key in keys {
            self.cancel(key);
        }
    }

    /// Every timer due by `now`; wall-clock ones still ahead of the wall
    /// clock by more than the slack are placed again instead.
    fn due(&mut self, now: Instant, wall_now: i64, out: &mut Vec<Fired>) {
        let mut fired = Vec::new();
        let now_ms = self.ms(now);
        self.wheel.advance(now_ms, &mut fired);
        for (id, key) in fired {
            let Some(&(live, wall)) = self.live.get(&key) else {
                continue;
            };
            if live != id {
                continue;
            }
            self.live.remove(&key);
            if let Some(w) = wall
                && w - wall_now > WALL_SLACK_MS
            {
                self.place_wall(key, w, now, wall_now);
                continue;
            }
            let late_ms = match wall {
                Some(w) => wall_now.saturating_sub(w).max(0) as u64,
                None => 0,
            };
            out.push(Fired {
                key,
                wall_ms: wall,
                late_ms,
            });
        }
    }

    /// Places every wall-clock timer again by the clocks now.
    fn replace_walls(&mut self, now: Instant, wall_now: i64) {
        let walls: Vec<(Key, i64)> = self
            .live
            .iter()
            .filter_map(|(k, (_, w))| w.map(|w| (*k, w)))
            .collect();
        for (key, w) in walls {
            self.place_wall(key, w, now, wall_now);
        }
    }
}

async fn run(mut rx: mpsc::UnboundedReceiver<Msg>, out: mpsc::UnboundedSender<Fired>) {
    let start = Instant::now();
    let mut timers = Timers::new(start);
    // Wall-clock time minus monotonic time; it moves when the clock is set.
    let offset = |now: Instant| wall_now_ms() - now.duration_since(start).as_millis() as i64;
    let mut skew = offset(start);
    let mut next_check = start + DRIFT_CHECK;
    let mut fired = Vec::new();
    loop {
        let wake = timers.deadline().map_or(next_check, |d| d.min(next_check));
        tokio::select! {
            biased;
            msg = rx.recv() => {
                let Some(msg) = msg else { return };
                let now = Instant::now();
                match msg {
                    Msg::At(key, at) => timers.set(key, at, None),
                    Msg::Wall(key, ms) => timers.place_wall(key, ms, now, wall_now_ms()),
                    Msg::Cancel(key) => timers.cancel(key),
                    Msg::Forget(idx) => timers.forget(idx),
                }
                // Take every queued change before sleeping again.
                continue;
            }
            _ = tokio::time::sleep_until(wake) => {}
        }
        let now = Instant::now();
        if now >= next_check {
            next_check = now + DRIFT_CHECK;
            let current = offset(now);
            if (current - skew).abs() > WALL_SLACK_MS {
                eprintln!(
                    "[pm3] the clock moved by {} ms; scheduled runs follow it",
                    current - skew
                );
                skew = current;
                timers.replace_walls(now, wall_now_ms());
            }
        }
        timers.due(now, wall_now_ms(), &mut fired);
        for f in fired.drain(..) {
            if out.send(f).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(idx: u64, purpose: Purpose) -> Key {
        Key::new(idx, purpose)
    }

    #[test]
    fn timers_fire_once_in_order_and_can_be_moved() {
        let t0 = Instant::now();
        let mut t = Timers::new(t0);
        let ms = |n| t0 + Duration::from_millis(n);
        t.set(key(1, Purpose::Restart), ms(30), None);
        t.set(key(2, Purpose::Restart), ms(10), None);
        t.set(key(3, Purpose::Health), ms(20), None);
        // Moved later: the old deadline is gone.
        t.set(key(2, Purpose::Restart), ms(40), None);
        t.cancel(key(3, Purpose::Health));
        assert_eq!(t.deadline(), Some(ms(30)));
        let mut out = Vec::new();
        t.due(ms(25), 0, &mut out);
        assert!(out.is_empty());
        t.due(ms(45), 0, &mut out);
        let order: Vec<u64> = out.iter().map(|f| f.key.idx).collect();
        assert_eq!(order, vec![1, 2]);
        out.clear();
        t.due(ms(1000), 0, &mut out);
        assert!(out.is_empty());
        assert!(t.live.is_empty());
    }

    #[test]
    fn forgetting_a_copy_cancels_all_its_timers() {
        let t0 = Instant::now();
        let mut t = Timers::new(t0);
        for p in [Purpose::Restart, Purpose::Cron, Purpose::Health] {
            t.set(key(7, p), t0 + Duration::from_millis(5), None);
        }
        t.set(key(8, Purpose::Cron), t0 + Duration::from_millis(5), None);
        t.forget(7);
        let mut out = Vec::new();
        t.due(t0 + Duration::from_millis(10), 0, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].key.idx, 8);
    }

    #[test]
    fn wall_clock_timers_follow_the_clock() {
        let t0 = Instant::now();
        let mut t = Timers::new(t0);
        let wall0 = 1_700_000_000_000;
        let k = key(1, Purpose::Cron);
        t.place_wall(k, wall0 + 10_000, t0, wall0);
        assert_eq!(t.deadline(), Some(t0 + Duration::from_secs(10)));
        let mut out = Vec::new();
        // The clock was set back 5 s: at the monotonic deadline it is
        // still 5 s early, so the timer waits for the wall clock.
        t.due(t0 + Duration::from_secs(10), wall0 + 5_000, &mut out);
        assert!(out.is_empty());
        assert_eq!(t.deadline(), Some(t0 + Duration::from_secs(15)));
        // A small difference is within the slack and fires.
        t.due(t0 + Duration::from_secs(15), wall0 + 9_900, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].wall_ms, Some(wall0 + 10_000));

        // The clock jumped forward (the machine slept): the run now past
        // is placed at once.
        out.clear();
        t.place_wall(k, wall0 + 3_600_000, t0, wall0);
        t.replace_walls(t0 + Duration::from_secs(20), wall0 + 4_000_000);
        t.due(t0 + Duration::from_secs(20), wall0 + 4_000_000, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].late_ms, 400_000);
    }

    #[test]
    fn a_deadline_inside_a_millisecond_is_not_early() {
        let t0 = Instant::now();
        let mut t = Timers::new(t0);
        t.set(
            key(1, Purpose::Timeout),
            t0 + Duration::from_micros(1500),
            None,
        );
        let mut out = Vec::new();
        t.due(t0 + Duration::from_millis(1), 0, &mut out);
        assert!(out.is_empty());
        t.due(t0 + Duration::from_millis(2), 0, &mut out);
        assert_eq!(out.len(), 1);
    }
}
