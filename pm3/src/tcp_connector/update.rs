//! `pm3 update`: installs a newer release. It asks GitHub for the release,
//! downloads the archive and `SHA256SUMS` through dsync (several
//! connections, resumed after a break; no `curl`), checks the archive
//! against its sum and unpacks it. Then the new build's `pm3 self-install`
//! (see [`super::install`]) runs as root: it saves the processes of every
//! pm3 service, switches `/opt/pm3/current`, restarts the services and goes
//! back to the old binaries if one does not come up.

use crate::tcp_connector::Result;
use crate::ui;
use crossterm::style::Color;
use pm3_common::protocol::ErrorReport;
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;
use std::process::Command;

const REPO: &str = "StegailoDev/pm3";
/// Where the installer puts each release (`/opt/pm3/releases/...`).
const PREFIX: &str = "/opt/pm3";
/// The oldest release this one can update to: 0.6 cannot read what 0.7 writes.
const OLDEST: Version = Version(0, 7, 0);

pub struct UpdateOptions {
    /// A release tag (`v0.7.1`); the latest one without it.
    pub version: Option<String>,
    /// Only say whether there is a newer release.
    pub check: bool,
    /// Show the installer command instead of running it.
    pub dry_run: bool,
    pub yes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

impl Version {
    /// `v0.7.1`, `0.7.1` or `0.7.1-rc.1` (the suffix is left out).
    pub fn parse(text: &str) -> Option<Self> {
        let core = text.trim().trim_start_matches('v');
        let core = core.split(['-', '+']).next()?;
        let mut parts = core.split('.').map(|p| p.parse::<u32>().ok());
        let v = Version(
            parts.next()??,
            parts.next()??,
            parts.next().unwrap_or(Some(0))?,
        );
        parts.next().is_none().then_some(v)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// A tag safe to put in a URL and a command line, as install.sh checks it.
fn valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The release to go to.
#[derive(Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    pub version: Version,
    pub url: String,
    /// File name and download address of each asset.
    pub assets: Vec<(String, String)>,
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&str> {
        self.assets
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, u)| u.as_str())
    }
}

/// Reads GitHub's answer about a release.
pub fn parse_release(json: &str) -> std::result::Result<Release, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("not a release: {e}"))?;
    let tag = v["tag_name"]
        .as_str()
        .ok_or("the answer names no release tag")?
        .to_string();
    if !valid_tag(&tag) {
        return Err(format!("'{tag}' is not a release tag"));
    }
    let version = Version::parse(&tag).ok_or_else(|| format!("'{tag}' is not a version"))?;
    let url = v["html_url"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| format!("https://github.com/{REPO}/releases/tag/{tag}"));
    let assets = v["assets"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|a| {
                    let name = a["name"].as_str()?;
                    let url = a["browser_download_url"].as_str()?;
                    url.starts_with("https://")
                        .then(|| (name.to_string(), url.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Release {
        tag,
        version,
        url,
        assets,
    })
}

/// What `pm3 update` does with the release it found.
#[derive(Debug, PartialEq)]
pub enum Decision {
    UpToDate,
    Install,
    /// An older release than this one, asked for by name.
    Downgrade,
    /// Older than 0.7.0: it cannot read the files this one wrote.
    TooOld,
}

pub fn decide(current: Version, target: Version, named: bool) -> Decision {
    if named && target < OLDEST {
        Decision::TooOld
    } else if target == current && !named {
        Decision::UpToDate
    } else if target < current {
        if named {
            Decision::Downgrade
        } else {
            Decision::UpToDate
        }
    } else {
        Decision::Install
    }
}

/// What went wrong talking to GitHub, as an error block.
fn net_error(what: &str, url: &str, e: pm3_common::net::NetError) -> ErrorReport {
    let mut r = ErrorReport::new(what.to_string())
        .detail("url", url)
        .detail("cause", &e.message);
    if let Some(h) = e.hint {
        r = r.hint(h);
    }
    r.hint(format!(
        "see the releases at https://github.com/{REPO}/releases"
    ))
}

/// The archive of this platform in a release.
pub fn asset_name() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("pm3-linux-x86_64.tar.gz"),
        ("linux", "aarch64") => Some("pm3-linux-aarch64.tar.gz"),
        ("windows", "x86_64") => Some("pm3-windows-x86_64.zip"),
        _ => None,
    }
}

/// `id ARG`'s answer: the account this pm3 runs as.
fn id(arg: &str) -> Option<String> {
    let out = Command::new("id").arg(arg).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

/// The account this pm3 belongs to: the installer sets up its service.
fn account() -> Option<String> {
    id("-un").or_else(|| std::env::var("USER").ok().filter(|u| !u.is_empty()))
}

/// The account whose service the installer refreshes: this one when it has
/// a pm3 service, otherwise the one account that has (root updating the
/// pm3 of `ubuntu` must not get a `pm3-root.service` of its own).
pub fn service_account(me: &str, units: &[String]) -> std::result::Result<String, String> {
    let has = |a: &str| units.iter().any(|u| u == a);
    if has(me) {
        return Ok(me.to_string());
    }
    match units {
        [one] => Ok(one.clone()),
        [] => Err("no pm3 service was installed by install.sh on this server".into()),
        many => Err(format!(
            "{me} has no pm3 service; run pm3 update as one of: {}",
            many.join(", ")
        )),
    }
}

/// Accounts with a pm3 service that install.sh wrote.
fn installed_services() -> Vec<String> {
    let mut accounts: Vec<String> = std::fs::read_dir("/etc/systemd/system")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let account = name
                .strip_prefix("pm3-")?
                .strip_suffix(".service")?
                .to_string();
            let text = std::fs::read_to_string(e.path()).ok()?;
            text.lines()
                .any(|l| l == "# Managed by PM3 per-user installer")
                .then_some(account)
        })
        .collect();
    accounts.sort();
    accounts
}

fn is_root() -> bool {
    id("-u").as_deref() == Some("0")
}

/// Whether systemd can run the installer in a unit of its own.
fn systemd_run() -> bool {
    Path::new("/run/systemd/system").is_dir()
        && Command::new("systemd-run")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
}

/// The installer's command line for `tag`, from the unpacked `bundle`: the
/// new build's own `pm3 self-install` (0.8 and later), or the bundle's
/// `install.sh --from-dir` for an older release. With `unit`, systemd runs
/// it in a unit of its own: it restarts the pm3 services, and when `pm3
/// update` runs from a pm3 job, that restart would otherwise kill it halfway
/// along with the job. Its output goes to the journal, not through a pipe to
/// this command: when the job dies, a pipe would break.
pub fn installer_command(
    bundle: &Path,
    version: Version,
    tag: &str,
    user: &str,
    root: bool,
    unit: Option<&str>,
) -> Vec<String> {
    let mut argv = Vec::new();
    if !root {
        argv.push("sudo".to_string());
    }
    if let Some(unit) = unit {
        argv.extend(
            [
                "systemd-run",
                "--quiet",
                "--wait",
                "--collect",
                &format!("--unit={unit}"),
            ]
            .map(String::from),
        );
    }
    let dir = bundle.to_string_lossy().into_owned();
    if version >= Version(0, 8, 0) {
        argv.push(bundle.join("pm3").to_string_lossy().into_owned());
        argv.extend(
            [
                "self-install",
                "--from-dir",
                &dir,
                "--tag",
                tag,
                "--user",
                user,
            ]
            .map(String::from),
        );
    } else {
        argv.push("sh".into());
        argv.push(bundle.join("install.sh").to_string_lossy().into_owned());
        argv.extend(
            [
                "--yes",
                "--from-dir",
                &dir,
                "--version",
                tag,
                "--user",
                user,
            ]
            .map(String::from),
        );
    }
    argv
}

/// Whether this pm3 came from the installer: it runs from `/opt/pm3`.
fn installed_by_installer() -> std::result::Result<(), ErrorReport> {
    let exe = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .unwrap_or_default();
    if exe.starts_with(PREFIX) {
        return Ok(());
    }
    Err(
        ErrorReport::new("this pm3 was not installed by install.sh, so pm3 update cannot replace it")
            .detail("pm3", exe.display())
            .detail("install.sh puts it in", format!("{PREFIX}/current"))
            .hint("update it the way you installed it (cargo install, a package, a copied binary)")
            .hint("or install the release with: curl -fsSL https://pm3.stegailo.com/install.sh | sudo sh -s -- --yes"),
    )
}

/// Downloads the archive and SHA256SUMS through dsync, checks the archive
/// against its sum and unpacks it into `bundle`.
fn download_bundle(
    archive: &str,
    archive_url: &str,
    sums_url: &str,
    dir: &Path,
    bundle: &Path,
) -> Result<()> {
    let sums_file = pm3_common::net::download(sums_url, dir, None)
        .map_err(|e| net_error("cannot download SHA256SUMS", sums_url, e))?;
    let sums = std::fs::read_to_string(&sums_file).unwrap_or_default();
    let sum = pm3_common::net::sum_for(&sums, archive).ok_or_else(|| {
        ErrorReport::new(format!("SHA256SUMS has no sum for {archive}")).detail("url", sums_url)
    })?;
    let file = pm3_common::net::download(archive_url, dir, Some(sum))
        .map_err(|e| net_error(&format!("cannot download {archive}"), archive_url, e))?;
    eprintln!("{}", ui::dim(format!("verified {archive} (SHA-256 {sum})")));
    std::fs::create_dir_all(bundle).map_err(|e| ErrorReport::new(e.to_string()))?;
    pm3_common::archive::unpack_tar_gz(&file, bundle)
        .map_err(|e| ErrorReport::new(format!("cannot unpack {archive}")).detail("cause", e))?;
    if !bundle.join("pm3").is_file() || !bundle.join("pm3-daemon").is_file() {
        return Err(ErrorReport::new(format!(
            "{archive} is not a pm3 release bundle"
        )));
    }
    Ok(())
}

fn ask(question: &str) -> Result<()> {
    if !std::io::stdin().is_terminal() {
        return Err(ErrorReport::new("pm3 update needs confirmation")
            .detail("would", question)
            .hint("add --yes to update without asking (from cron or a deploy script)"));
    }
    eprint!(
        "{} {question} [y/N] ",
        ui::paint_err(ui::warn_mark(), Color::Yellow)
    );
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().lock().read_line(&mut answer);
    if matches!(answer.trim(), "y" | "Y" | "yes") {
        Ok(())
    } else {
        Err(ErrorReport::new("cancelled; nothing was changed"))
    }
}

pub fn run(opts: UpdateOptions) -> Result<()> {
    let current = Version::parse(env!("CARGO_PKG_VERSION")).expect("the crate has a version");
    if let Some(tag) = &opts.version
        && !valid_tag(tag)
    {
        return Err(ErrorReport::new(format!("'{tag}' is not a release tag"))
            .hint("name one like v0.7.1; see pm3 update --check"));
    }
    let api = match &opts.version {
        Some(tag) => format!("https://api.github.com/repos/{REPO}/releases/tags/{tag}"),
        None => format!("https://api.github.com/repos/{REPO}/releases/latest"),
    };
    let answer =
        pm3_common::net::fetch_text(&api, &std::env::temp_dir()).map_err(|e| {
            match &opts.version {
                Some(tag) if e.message.contains("404") => {
                    ErrorReport::new(format!("there is no release {tag}"))
                        .hint(format!("the releases: https://github.com/{REPO}/releases"))
                }
                _ => net_error("cannot reach GitHub", &api, e),
            }
        })?;
    let release = parse_release(&answer).map_err(|e| {
        ErrorReport::new("unexpected answer from GitHub")
            .detail("url", &api)
            .detail("cause", e)
    })?;
    let decision = decide(current, release.version, opts.version.is_some());
    if ui::json() && (opts.check || decision == Decision::UpToDate) {
        println!(
            "{}",
            serde_json::json!({
                "current": current.to_string(),
                "latest": release.version.to_string(),
                "tag": release.tag,
                "newer": decision == Decision::Install,
                "url": release.url,
            })
        );
        return Ok(());
    }
    match decision {
        Decision::UpToDate => {
            println!(
                "{} pm3 {current} is up to date (the latest release is {})",
                ui::paint(ui::ok_mark(), Color::Green),
                release.tag
            );
            return Ok(());
        }
        Decision::TooOld => {
            return Err(ErrorReport::new(format!(
                "pm3 {} cannot read the files pm3 {current} wrote",
                release.version
            ))
            .hint("go back to 0.6 only from a backup of ~/.pm3 taken before the update"));
        }
        Decision::Downgrade | Decision::Install => {}
    }
    if opts.check && release.version == current {
        println!(
            "{} pm3 {current} is up to date ({} is this release)",
            ui::paint(ui::ok_mark(), Color::Green),
            release.tag
        );
        return Ok(());
    }
    if opts.check {
        println!(
            "{} pm3 {} is out; this is {current}",
            ui::paint("new:", Color::Cyan),
            release.version
        );
        println!("  what changed: {}", release.url);
        println!("  update: pm3 update");
        return Ok(());
    }
    if !cfg!(target_os = "linux") {
        return Err(
            ErrorReport::new("pm3 update works on Linux, where install.sh installs pm3")
                .hint(format!("download a release from {}", release.url)),
        );
    }
    installed_by_installer()?;
    let me = account().ok_or_else(|| ErrorReport::new("cannot tell which account this is"))?;
    let user = service_account(&me, &installed_services()).map_err(|e| {
        ErrorReport::new(e).hint("install pm3 with: curl -fsSL https://pm3.stegailo.com/install.sh | sudo sh -s -- --yes")
    })?;
    let archive = asset_name().ok_or_else(|| {
        ErrorReport::new("there is no pm3 release for this platform").detail(
            "platform",
            format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        )
    })?;
    let archive_url = release.asset(archive).ok_or_else(|| {
        ErrorReport::new(format!("release {} has no {archive}", release.tag))
            .hint(format!("see {}", release.url))
    })?;
    let sums_url = release.asset("SHA256SUMS").ok_or_else(|| {
        ErrorReport::new(format!(
            "release {} publishes no SHA256SUMS, so its download cannot be checked",
            release.tag
        ))
        .hint(format!("see {}", release.url))
    })?;
    let dir = std::env::temp_dir().join(format!("pm3-update-{}", std::process::id()));
    let bundle = dir.join("bundle");
    let root = is_root();
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let unit = format!("pm3-update-{started}-{}", std::process::id());
    let in_unit = systemd_run();
    let argv = installer_command(
        &bundle,
        release.version,
        &release.tag,
        &user,
        root,
        in_unit.then_some(unit.as_str()),
    );
    if opts.dry_run {
        println!("pm3 {current} → {} ({})", release.version, release.url);
        println!("would download {archive_url}");
        println!("would check it against {sums_url}");
        println!("would run: {}", argv.join(" "));
        return Ok(());
    }
    let verb = if decision == Decision::Downgrade {
        "Go back"
    } else {
        "Update"
    };
    if !opts.yes {
        ask(&format!(
            "{verb} pm3 {current} → {}? Every pm3 service on this server restarts; their processes are saved first and started again.",
            release.version
        ))?;
    }
    // A new directory only this account can write to: root runs what is in it.
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&dir).map_err(|e| {
        ErrorReport::new("cannot make a temporary directory")
            .detail("directory", dir.display())
            .detail("cause", e)
    })?;
    let cleanup = || {
        let _ = std::fs::remove_dir_all(&dir);
    };
    if let Err(e) = download_bundle(archive, archive_url, sums_url, &dir, &bundle) {
        cleanup();
        return Err(e);
    }
    if !root {
        eprintln!(
            "{}",
            ui::dim("the installer needs root: sudo may ask for your password")
        );
    }
    if in_unit {
        eprintln!(
            "{}",
            ui::dim(format!(
                "installing in {unit}.service; its log: journalctl -u {unit}"
            ))
        );
    }
    let status = Command::new(&argv[0]).args(&argv[1..]).status();
    cleanup();
    if in_unit {
        // What the installer said, now that it is done.
        let mut journal = Vec::new();
        if !root {
            journal.push("sudo");
        }
        journal.extend(["journalctl", "-q", "--no-pager", "-o", "cat", "-u", &unit]);
        let _ = Command::new(journal[0])
            .args(&journal[1..])
            .stdout(std::process::Stdio::from(std::io::stderr()))
            .status();
    }
    match status {
        Ok(s) if s.success() => {
            println!(
                "{} pm3 {} installed · what changed: {}",
                ui::paint(ui::ok_mark(), Color::Green),
                release.version,
                release.url
            );
            Ok(())
        }
        Ok(s) => Err(ErrorReport::new(format!("the installer of {} failed", release.tag))
            .detail("exit", s.code().map_or("a signal".into(), |c| c.to_string()))
            .hint("it puts the previous binaries back when a service does not come up; check: pm3 ls")
            .hint(format!("the service log: sudo journalctl -u pm3-{user}"))),
        Err(e) => Err(ErrorReport::new(format!("cannot run {}", argv[0]))
            .detail("cause", e)
            .hint(format!("run the installer as root: {}", argv.join(" ")))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_decisions() {
        assert_eq!(Version::parse("v0.7.1"), Some(Version(0, 7, 1)));
        assert_eq!(Version::parse("0.10.0-rc.1"), Some(Version(0, 10, 0)));
        assert_eq!(Version::parse("1.2"), Some(Version(1, 2, 0)));
        assert_eq!(Version::parse("v0.7.1.2"), None);
        assert_eq!(Version::parse("latest"), None);
        assert!(Version(0, 10, 0) > Version(0, 9, 9));
        let now = Version(0, 7, 0);
        assert_eq!(decide(now, Version(0, 7, 0), false), Decision::UpToDate);
        assert_eq!(decide(now, Version(0, 7, 1), false), Decision::Install);
        assert_eq!(decide(now, Version(0, 7, 0), true), Decision::Install);
        assert_eq!(
            decide(Version(0, 7, 2), Version(0, 7, 1), true),
            Decision::Downgrade
        );
        assert_eq!(
            decide(Version(0, 7, 2), Version(0, 7, 1), false),
            Decision::UpToDate
        );
        assert_eq!(decide(now, Version(0, 6, 1), true), Decision::TooOld);
        // The latest release may be older than a build from the source.
        assert_eq!(decide(now, Version(0, 6, 1), false), Decision::UpToDate);
    }

    #[test]
    fn the_service_to_refresh() {
        let units = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            service_account("ubuntu", &units(&["root", "ubuntu"])).unwrap(),
            "ubuntu"
        );
        assert_eq!(
            service_account("root", &units(&["ubuntu"])).unwrap(),
            "ubuntu"
        );
        assert!(
            service_account("root", &units(&["a", "b"]))
                .unwrap_err()
                .contains("a, b")
        );
        assert!(service_account("root", &[]).is_err());
    }

    #[test]
    fn releases_and_the_installer_command() {
        let r = parse_release(
            r#"{"tag_name":"v0.7.1","html_url":"https://github.com/StegailoDev/pm3/releases/tag/v0.7.1"}"#,
        )
        .unwrap();
        assert_eq!((r.tag.as_str(), r.version), ("v0.7.1", Version(0, 7, 1)));
        assert!(parse_release(r#"{"tag_name":"v1; rm -rf /"}"#).is_err());
        assert!(parse_release(r#"{"message":"Not Found"}"#).is_err());
        let r = parse_release(
            r#"{"tag_name":"v0.8.0","assets":[{"name":"SHA256SUMS","browser_download_url":"https://github.com/x/SHA256SUMS"},{"name":"evil","browser_download_url":"http://x/evil"}]}"#,
        )
        .unwrap();
        assert_eq!(
            r.asset("SHA256SUMS"),
            Some("https://github.com/x/SHA256SUMS")
        );
        assert_eq!(r.asset("evil"), None);
        let bundle = Path::new("/tmp/pm3-update-1/bundle");
        assert_eq!(
            installer_command(bundle, Version(0, 7, 1), "v0.7.1", "deploy", false, None).join(" "),
            "sudo sh /tmp/pm3-update-1/bundle/install.sh --yes --from-dir /tmp/pm3-update-1/bundle --version v0.7.1 --user deploy"
        );
        assert_eq!(
            installer_command(
                bundle,
                Version(0, 8, 0),
                "v0.8.0",
                "root",
                true,
                Some("pm3-update-1")
            )
            .join(" "),
            "systemd-run --quiet --wait --collect --unit=pm3-update-1 \
             /tmp/pm3-update-1/bundle/pm3 self-install --from-dir /tmp/pm3-update-1/bundle --tag v0.8.0 --user root"
        );
    }
}
