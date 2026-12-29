//! Minor updates of a database's engine, on the `update` schedule of the
//! database (by default Sundays at 04:00):
//!
//! - `auto` (a floating `engine "postgres 18"`): a backup first (when the
//!   database has backup blocks and `backup #false` is not set), the new
//!   build, a restart, then the database must be ready within 2 minutes;
//!   otherwise pm3 goes back to the build it had, and says so;
//! - `notify` (an exact version, or written so): a notice and an alert that
//!   a newer release of the major version is out;
//! - `off`: nothing.
//!
//! `pm3 db update DB` says what would be installed; `--now` installs it.
//! What happens goes to `<state>/update.log`.

use super::{Runtime, State, variant_of};
use crate::engines::platform::Platform;
use crate::engines::store::Store;
use crate::notices::{self, Level};
use anyhow::{anyhow, bail};
use pm3_common::database::{UpdateMode, VersionReq, compare_versions, major_of};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

fn log(rt: &Runtime, text: &str) {
    use std::io::Write;
    let path = rt.state.join("update.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = std::fs::rename(&path, rt.state.join("update.1.log"));
    }
    let line = format!(
        "{} {text}\n",
        pm3_common::time::local_iso8601(pm3_common::time::now_unix_ms())
    );
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// The newest stable release of the major version `rt` runs, if newer.
async fn newer(rt: &Runtime) -> anyhow::Result<Option<String>> {
    let Some(build) = &rt.build else {
        return Ok(None);
    };
    let current = build.version.clone();
    let req = VersionReq::Major(major_of(rt.engine, &current));
    let store = Store::new(&pm3_common::paths::pm3_home_dir());
    let r = crate::engines::sources::resolve(
        rt.engine,
        &req,
        &Platform::detect(),
        &store.cache,
        &variant_of(&rt.settings),
    )
    .await?;
    Ok(
        (compare_versions(&r.version, &current) == std::cmp::Ordering::Greater)
            .then_some(r.version),
    )
}

/// One timer while this run of the database lasts.
pub fn schedule(rt: Arc<Runtime>) {
    let mode = rt.settings.update_mode();
    if mode == UpdateMode::Off || rt.build.is_none() {
        return;
    }
    let Ok(cron) = pm3_common::cron::Cron::parse(&rt.settings.update.schedule) else {
        return;
    };
    tokio::spawn(async move {
        loop {
            let now = pm3_common::time::now_unix_ms() / 1000;
            let Some(next) = cron.next_in(now, pm3_common::time::local_zone(), None) else {
                return;
            };
            let until =
                tokio::time::Instant::now() + Duration::from_secs((next - now).max(1) as u64);
            while tokio::time::Instant::now() < until {
                if !rt.alive.load(Ordering::Relaxed) {
                    return;
                }
                let left = until - tokio::time::Instant::now();
                tokio::time::sleep(left.min(Duration::from_secs(60))).await;
            }
            if !rt.alive.load(Ordering::Relaxed) {
                return;
            }
            match run(&rt, mode == UpdateMode::Auto).await {
                Ok(note) => log(&rt, &note),
                Err(e) => {
                    log(&rt, &format!("failed: {e:#}"));
                    eprintln!("[pm3] {} update: {e:#}", rt.name);
                }
            }
            // A restart made a new run with its own timer.
            if !rt.alive.load(Ordering::Relaxed) {
                return;
            }
        }
    });
}

/// Looks for a newer release; installs it when `install`. What happened.
pub async fn run(rt: &Runtime, install: bool) -> anyhow::Result<String> {
    let current = rt
        .build
        .as_ref()
        .map(|b| b.version.clone())
        .ok_or_else(|| anyhow!("{} has no engine build", rt.name))?;
    let key = format!("update:{}", rt.name);
    let Some(new) = newer(rt).await? else {
        notices::clear(&key);
        return Ok(format!("{} {current} is the newest release", rt.engine));
    };
    let text = format!("{} {current} → {new}", rt.engine);
    if !install {
        notices::raise(
            &key,
            &rt.name,
            Level::Info,
            &format!("{text} is out"),
            Some(&format!("pm3 db update {} --now", rt.name)),
        );
        return Ok(format!(
            "{text} is out; install it: pm3 db update {} --now",
            rt.name
        ));
    }
    if !rt.settings.version_req().is_ok_and(|r| r.floats()) {
        bail!(
            "the engine is fixed at {current} ({}); write the new release there, or the major version alone to follow updates",
            rt.settings.engine_text()
        );
    }
    log(rt, &format!("--- {text}"));
    // A backup first, as the block says.
    #[cfg(feature = "backups")]
    if rt.settings.update.backup
        && let Some(block) = rt.settings.backups.first()
    {
        let r = super::backup::run(rt, block).await?;
        if !r.ok {
            bail!(
                "the backup before the update failed ({}); nothing was changed",
                r.error.unwrap_or_default()
            );
        }
        log(rt, &format!("backup {} made", r.id));
    }
    let store = Store::new(&pm3_common::paths::pm3_home_dir());
    let build = store
        .ensure(
            rt.engine,
            &VersionReq::Exact(new.clone()),
            None,
            &Platform::detect(),
            &variant_of(&rt.settings),
        )
        .await?;
    log(rt, &format!("build {} ready", build.name));
    set_version(rt, &new)?;
    match restart_and_wait(rt, &new, Duration::from_secs(120), false).await {
        Ok(()) => {
            log(rt, &format!("updated: {text}"));
            notices::clear(&key);
            notices::event(&rt.name, Level::Info, &format!("updated: {text}"), None);
            Ok(format!("updated: {text}"))
        }
        Err(e) => {
            log(
                rt,
                &format!("{new} did not come up ({e:#}); back to {current}"),
            );
            set_version(rt, &current)?;
            let back = restart_and_wait(rt, &current, Duration::from_secs(120), false).await;
            let state = match &back {
                Ok(()) => format!("back on {current}"),
                Err(e2) => format!("and {current} did not come back either: {e2:#}"),
            };
            notices::raise(
                &key,
                &rt.name,
                Level::Critical,
                &format!("update to {new} failed ({e:#}); {state}"),
                Some(&format!(
                    "pm3 logs {}; then: pm3 db update {} --now",
                    rt.name, rt.name
                )),
            );
            bail!("{new} did not come up ({e:#}); {state}")
        }
    }
}

/// The version the next start takes.
fn set_version(rt: &Runtime, version: &str) -> anyhow::Result<()> {
    let mut s = State::read(&rt.state);
    s.version = Some(version.to_string());
    s.build = None;
    s.write(&rt.state)
}

/// Restarts the database and waits until it runs `want` and is ready.
/// `upgrade`: `want` is a major version, and the start first moves the
/// data (up to `limit`); a failed move ends the wait at once.
pub(super) async fn restart_and_wait(
    rt: &Runtime,
    want: &str,
    limit: Duration,
    upgrade: bool,
) -> anyhow::Result<()> {
    let name = rt.name.clone();
    crate::process_runner::runner::ask(|reply| {
        crate::command_handler::commands::RunnerCommand::Restart {
            programs: vec![name],
            reply,
        }
    })
    .await?;
    let fits = |v: &str| v == want || (upgrade && major_of(rt.engine, v) == want);
    let mut deadline = tokio::time::Instant::now() + limit;
    let mut started = false;
    let mut last = String::from("not started");
    while tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if upgrade && let Some(e) = State::read(&rt.state).upgrade_error {
            bail!("{e}");
        }
        let Some(now) = super::runtime(&rt.name) else {
            continue;
        };
        if !now.build.as_ref().is_some_and(|b| fits(&b.version)) {
            last = "still on the old build".into();
            continue;
        }
        if !started {
            started = true;
            // Prepared: from here it is the server's own start.
            deadline = deadline.min(tokio::time::Instant::now() + Duration::from_secs(300));
        }
        match super::ready(&rt.name).await {
            Ok(()) if now.provisioned.load(Ordering::Relaxed) => return Ok(()),
            Ok(()) => last = "not provisioned yet".into(),
            Err(e) => last = e,
        }
    }
    bail!("not ready in time: {last}")
}
