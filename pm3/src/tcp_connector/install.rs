//! `pm3 self-install`: puts a checked release bundle in place on Linux, the
//! way `install.sh` does for the first installation. `pm3 update` runs it
//! as root (through sudo, in a systemd unit of its own) with the new build.
//!
//! 1. saves the processes of every pm3 service the installer made;
//! 2. stages the release in `/opt/pm3/releases/<tag>`;
//! 3. writes the account's unit, switches `/opt/pm3/current` with one
//!    rename (the old release stays as the rollback target);
//! 4. restarts the services and waits until each daemon answers;
//! 5. on any failure puts the old release and unit back and restarts the
//!    services again; on success removes releases older than the previous.

use crate::tcp_connector::Result;
use pm3_common::protocol::ErrorReport;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const PREFIX: &str = "/opt/pm3";
const MARK: &str = "# Managed by PM3 per-user installer";
pub const MODEL: &str = "per-user-systemd-v1";

pub struct InstallOptions {
    pub from_dir: PathBuf,
    pub version: String,
    pub user: String,
}

fn fail(msg: impl Into<String>) -> ErrorReport {
    ErrorReport::new(msg.into())
}

fn info(msg: impl AsRef<str>) {
    eprintln!("{}", msg.as_ref());
}

/// Runs a command; its output goes to ours. Ok when it exits with 0.
fn run(program: &str, args: &[&str]) -> std::result::Result<(), String> {
    match Command::new(program).args(args).status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{program} {} failed ({s})", args.join(" "))),
        Err(e) => Err(format!("cannot run {program}: {e}")),
    }
}

/// What a command printed, when it exits with 0.
fn output(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

struct Account {
    name: String,
    uid: u32,
    group: String,
    home: PathBuf,
}

/// `getent passwd NAME`: uid, home; `id -gn NAME`: the primary group.
fn account(name: &str) -> std::result::Result<Account, String> {
    let line = output("getent", &["passwd", name]).ok_or(format!("unknown account: {name}"))?;
    let fields: Vec<&str> = line.trim().split(':').collect();
    if fields.len() < 7 {
        return Err(format!("unexpected passwd entry for {name}"));
    }
    let home = PathBuf::from(fields[5]);
    if !home.is_absolute() {
        return Err("the account needs an absolute home directory".into());
    }
    if fields[5].contains('\n') {
        return Err("home directory contains a newline".into());
    }
    let group = output("id", &["-gn", name])
        .map(|g| g.trim().to_string())
        .ok_or(format!("cannot tell the group of {name}"))?;
    Ok(Account {
        name: name.to_string(),
        uid: fields[2].parse().map_err(|_| "bad uid".to_string())?,
        group,
        home,
    })
}

/// Account names install.sh accepts.
pub fn valid_account(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '.'])
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// Runs `program` as `account` with its HOME, like install.sh's `as_user`.
fn as_user(acct: &Account, program: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("runuser");
    cmd.args([
        "-u",
        &acct.name,
        "--",
        "env",
        "-u",
        "PM3_HOME",
        "-u",
        "PM3_INSTANCE",
    ])
    .arg(format!("HOME={}", acct.home.display()))
    .arg(format!("USER={}", acct.name))
    .arg(format!("LOGNAME={}", acct.name))
    .arg(program)
    .args(args);
    cmd
}

fn pong(acct: &Account, pm3: &Path) -> bool {
    as_user(acct, pm3, &["ping"])
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("pong"))
}

/// Waits up to 10 s until the account's daemon answers.
fn wait_ready(acct: &Account) -> bool {
    let pm3 = Path::new(PREFIX).join("current/pm3");
    (0..10).any(|i| {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        pong(acct, &pm3)
    })
}

/// The pm3 services install.sh (or this) made and that run now.
fn active_units() -> Vec<String> {
    let listed = output(
        "systemctl",
        &[
            "list-units",
            "--type=service",
            "--state=active",
            "--no-legend",
            "pm3-*.service",
        ],
    )
    .unwrap_or_default();
    listed
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .map(|u| u.trim_start_matches('●').trim().to_string())
        .filter(|u| managed(&Path::new("/etc/systemd/system").join(u)))
        .collect()
}

fn managed(unit: &Path) -> bool {
    std::fs::read_to_string(unit).is_ok_and(|t| t.lines().any(|l| l == MARK))
}

fn unit_account(unit: &str) -> &str {
    unit.trim_start_matches("pm3-").trim_end_matches(".service")
}

/// The longest `kill-timeout` among the account's saved definitions, so
/// systemd waits long enough when it stops the service.
fn stop_timeout_secs(home: &Path) -> u64 {
    let mut longest_ms = 0u64;
    for entry in std::fs::read_dir(home.join(".pm3/configs"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        for line in text.lines() {
            let mut words = line.split_whitespace();
            let (Some(key), Some(value)) = (words.next(), words.next()) else {
                continue;
            };
            let value = value.trim_matches('"');
            let ms = match key {
                "kill-timeout-ms" => value.parse().unwrap_or(0),
                "kill-timeout" => pm3_common::config::parse_duration_ms(value).unwrap_or(0),
                _ => continue,
            };
            longest_ms = longest_ms.max(ms);
        }
    }
    (longest_ms.div_ceil(1000) + 15).max(30)
}

/// The unit file of `acct`'s service.
pub fn unit_text(user: &str, group: &str, uid: u32, home: &Path, stop_timeout: u64) -> String {
    let unit_home = home
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    // Applications of a regular account cannot gain privileges through
    // setuid binaries such as sudo; root's keep full access.
    let hardening = if uid == 0 { "" } else { "NoNewPrivileges=yes" };
    format!(
        "{MARK}
[Unit]
Description=PM3 daemon for {user}
After=network.target
RequiresMountsFor=\"{unit_home}\"

[Service]
Type=simple
NotifyAccess=main
User={user}
Group={group}
Environment=\"HOME={unit_home}\" \"USER={user}\" \"LOGNAME={user}\" \"PM3_RESTORE=1\"
WorkingDirectory={PREFIX}/current
ExecStart={PREFIX}/current/pm3-daemon
Restart=on-failure
RestartSec=3
KillMode=mixed
TimeoutStopSec={stop_timeout}
UMask=0077
{hardening}

[Install]
WantedBy=multi-user.target
"
    )
}

/// What to undo when a step fails.
#[derive(Default)]
struct Undo {
    unit_path: PathBuf,
    unit_name: String,
    previous_unit: Option<String>,
    unit_was_enabled: bool,
    unit_changed: bool,
    old_release: Option<PathBuf>,
    switched: bool,
    active: Vec<String>,
}

impl Undo {
    fn roll_back(&self) {
        if self.unit_changed {
            let _ = run("systemctl", &["stop", &self.unit_name]);
            if !self.unit_was_enabled {
                let _ = run("systemctl", &["disable", &self.unit_name]);
            }
            match &self.previous_unit {
                Some(text) => {
                    let _ = std::fs::write(&self.unit_path, text);
                }
                None => {
                    let _ = std::fs::remove_file(&self.unit_path);
                }
            }
            let _ = run("systemctl", &["daemon-reload"]);
        }
        if self.switched {
            if let Some(old) = &self.old_release {
                info("Restoring the previous PM3 binaries and the services that ran.");
                let _ = switch_current(old);
            }
            for unit in &self.active {
                let _ = run("systemctl", &["restart", unit]);
                if let Ok(a) = account(unit_account(unit)) {
                    wait_ready(&a);
                }
            }
        }
    }
}

/// Points `/opt/pm3/current` at `release` with one rename.
fn switch_current(release: &Path) -> std::io::Result<()> {
    let next = Path::new(PREFIX).join("current.next");
    let _ = std::fs::remove_file(&next);
    std::os::unix::fs::symlink(release, &next)?;
    std::fs::rename(&next, Path::new(PREFIX).join("current"))
}

#[cfg(unix)]
fn chmod(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

/// A release directory name for `tag` that does not exist yet.
fn release_dir(tag: &str) -> PathBuf {
    let base = Path::new(PREFIX).join("releases");
    let mut n = 0;
    loop {
        let name = if n == 0 {
            tag.to_string()
        } else {
            format!("{tag}.{n}")
        };
        let path = base.join(name);
        if !path.exists() {
            return path;
        }
        n += 1;
    }
}

/// Removes releases other than the current one and the one before it.
fn prune_releases(current: &Path, previous: Option<&Path>) {
    let dir = Path::new(PREFIX).join("releases");
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let canon = path.canonicalize().unwrap_or(path.clone());
        if canon == current || previous.is_some_and(|p| p == canon) {
            continue;
        }
        if path.join("pm3-daemon").is_file() || path.join("pm3").is_file() {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

pub fn run_install(opts: InstallOptions) -> Result<()> {
    if !cfg!(target_os = "linux") {
        return Err(fail("pm3 self-install works on Linux"));
    }
    if !valid_account(&opts.user) {
        return Err(fail("unsupported Unix account name"));
    }
    if output("id", &["-u"]).as_deref().map(str::trim) != Some("0") {
        return Err(fail(
            "pm3 self-install must run as root (pm3 update uses sudo)",
        ));
    }
    if !Path::new("/run/systemd/system").is_dir() {
        return Err(fail("a running systemd system manager is required"));
    }
    let acct = account(&opts.user).map_err(fail)?;
    if !acct.home.is_dir() {
        return Err(fail(format!(
            "home directory does not exist: {}",
            acct.home.display()
        )));
    }
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open("/run/pm3-install.lock")
        .map_err(|e| fail(format!("cannot open /run/pm3-install.lock: {e}")))?;
    lock.try_lock()
        .map_err(|_| fail("another PM3 installation is in progress"))?;

    let unit_name = format!("pm3-{}.service", acct.name);
    let unit_path = Path::new("/etc/systemd/system").join(&unit_name);
    let mut undo = Undo {
        unit_name: unit_name.clone(),
        unit_path: unit_path.clone(),
        ..Undo::default()
    };
    if unit_path.exists() {
        if !managed(&unit_path) {
            return Err(fail(format!(
                "refusing to overwrite an unmanaged unit: {}",
                unit_path.display()
            )));
        }
        undo.previous_unit = std::fs::read_to_string(&unit_path).ok();
    }

    let bundle = &opts.from_dir;
    let new_pm3 = bundle.join("pm3");
    let new_daemon = bundle.join("pm3-daemon");
    if !new_pm3.is_file() || !new_daemon.is_file() {
        return Err(fail("incomplete release bundle"));
    }
    let _ = chmod(&new_pm3, 0o755);
    let _ = chmod(&new_daemon, 0o755);
    let model = output(&new_pm3.to_string_lossy(), &["--installation-model"]).unwrap_or_default();
    if model.trim() != MODEL {
        return Err(fail(
            "incompatible release: it does not use per-user system services",
        ));
    }
    // The new daemon reads this account's files before anything changes.
    let test = as_user(&acct, &new_daemon, &["--self-test"])
        .output()
        .map_err(|e| fail(format!("cannot run the new daemon: {e}")))?;
    if !test.status.success() {
        return Err(
            fail("the new daemon cannot read this account's files; nothing was changed")
                .detail("self-test", String::from_utf8_lossy(&test.stderr).trim())
                .hint("fix or move the files it names, then run pm3 update again"),
        );
    }

    let current_link = Path::new(PREFIX).join("current");
    undo.old_release = std::fs::read_link(&current_link)
        .ok()
        .and_then(|_| current_link.canonicalize().ok());
    undo.unit_was_enabled = run_quiet("systemctl", &["is-enabled", "--quiet", &unit_name]);
    undo.active = active_units();

    let result = (|| -> Result<PathBuf> {
        // Save the processes of every service with the binaries they run.
        let old_pm3 = current_link.join("pm3");
        for unit in &undo.active {
            let a = account(unit_account(unit)).map_err(fail)?;
            let out = as_user(&a, &old_pm3, &["dump"])
                .output()
                .map_err(|e| fail(format!("failed to save processes for {}: {e}", a.name)))?;
            let text = String::from_utf8_lossy(&out.stdout);
            if !out.status.success()
                || !(text.contains("configs saved to") || text.contains("definitions saved to"))
            {
                return Err(fail(format!("failed to save processes for {}", a.name)));
            }
        }

        // Stage the release before any service changes.
        for d in [format!("{PREFIX}/releases"), "/usr/local/bin".into()] {
            std::fs::create_dir_all(&d).map_err(|e| fail(format!("{d}: {e}")))?;
        }
        let release = release_dir(&opts.version);
        std::fs::create_dir(&release).map_err(|e| fail(format!("{}: {e}", release.display())))?;
        let _ = chmod(&release, 0o755);
        for name in ["pm3", "pm3-daemon", "install.sh"] {
            let from = bundle.join(name);
            if from.is_file() {
                let to = release.join(name);
                std::fs::copy(&from, &to).map_err(|e| fail(format!("{}: {e}", to.display())))?;
                let _ = chmod(&to, 0o755);
            }
        }
        std::fs::write(release.join("pm3.version"), format!("{}\n", opts.version))
            .map_err(|e| fail(e.to_string()))?;

        // A daemon started by hand would be a second writer of ~/.pm3.
        if !undo.active.contains(&unit_name) && pong(&acct, &release.join("pm3")) {
            return Err(fail(format!(
                "a daemon for {} is already running outside the managed service; save and stop it before installing",
                acct.name
            )));
        }
        let mkdir = as_user(
            &acct,
            Path::new("/bin/sh"),
            &[
                "-c",
                "umask 077; mkdir -p \"$HOME/.pm3\"; chmod 700 \"$HOME/.pm3\"",
            ],
        )
        .status();
        if !mkdir.is_ok_and(|s| s.success()) {
            return Err(fail(format!("cannot make {}/.pm3", acct.home.display())));
        }

        let text = unit_text(
            &acct.name,
            &acct.group,
            acct.uid,
            &acct.home,
            stop_timeout_secs(&acct.home),
        );
        undo.unit_changed = true;
        std::fs::write(&unit_path, text)
            .map_err(|e| fail(format!("{}: {e}", unit_path.display())))?;
        let _ = chmod(&unit_path, 0o644);
        undo.switched = true;
        switch_current(&release)
            .map_err(|e| fail(format!("cannot switch {PREFIX}/current: {e}")))?;
        let bin = Path::new("/usr/local/bin/pm3");
        let _ = std::fs::remove_file(bin);
        let _ = std::os::unix::fs::symlink(Path::new(PREFIX).join("current/pm3"), bin);
        run("systemctl", &["daemon-reload"]).map_err(fail)?;
        run("systemctl", &["enable", &unit_name]).map_err(fail)?;
        let mut restart = undo.active.clone();
        if !restart.contains(&unit_name) {
            restart.push(unit_name.clone());
        }
        for unit in &restart {
            run("systemctl", &["restart", unit]).map_err(fail)?;
            let a = account(unit_account(unit)).map_err(fail)?;
            if !wait_ready(&a) {
                return Err(fail(format!(
                    "{unit} did not become ready; inspect journalctl -u {unit}"
                )));
            }
        }
        Ok(release)
    })();

    match result {
        Ok(release) => {
            prune_releases(&release, undo.old_release.as_deref());
            info(format!(
                "Installed {unit_name}. Daemon and applications run as {}.",
                acct.name
            ));
            info(format!(
                "State and settings: {}/.pm3 (settings: pm3.kdl).",
                acct.home.display()
            ));
            Ok(())
        }
        Err(e) => {
            undo.roll_back();
            Err(e)
        }
    }
}

fn run_quiet(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_and_the_unit() {
        for good in ["root", "ubuntu", "deploy_1", "a.b-c"] {
            assert!(valid_account(good), "{good}");
        }
        for bad in ["", "-x", ".x", "1x", "a b", "a;b"] {
            assert!(!valid_account(bad), "{bad}");
        }
        let unit = unit_text("deploy", "deploy", 1000, Path::new("/home/d%e\"p"), 45);
        assert!(unit.starts_with(MARK));
        assert!(unit.contains("Environment=\"HOME=/home/d%%e\\\"p\""));
        assert!(unit.contains("TimeoutStopSec=45") && unit.contains("NoNewPrivileges=yes"));
        assert!(!unit_text("root", "root", 0, Path::new("/root"), 30).contains("NoNewPrivileges"));
        assert_eq!(unit_account("pm3-ubuntu.service"), "ubuntu");
    }
}
