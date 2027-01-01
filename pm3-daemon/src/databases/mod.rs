//! Databases: a `database` entity runs as an ordinary pm3 process (logs,
//! metrics, `ls`, restarts), but its program, arguments, directory, user and
//! readiness come from here.
//!
//! Before each start [`prepare`] makes sure of the engine build (from the
//! store, or downloaded and checked), the OS user (root daemon), the data
//! directory (initialized once), the engine's configuration (written anew
//! each time from the definition) and the password. Once the engine
//! answers, [`ready`] makes the application's role, databases and
//! extensions (each time; it is idempotent). Processes that `uses` it get
//! its variables from [`uses_env`].
//!
//! Files of one database (`<base>` is `~/.pm3`, or `/var/lib/pm3` for the
//! root daemon, whose databases run as their own users):
//!
//! - `<base>/databases/<project>/<name>/state.json`: engine version in use, port;
//! - `.../secret.kdl` (0600): passwords; never shown;
//! - `.../connection.json`: how applications connect (no password);
//! - `.../conf/`: the engine's configuration, written by pm3;
//! - `.../run/`: its unix socket (0700);
//! - `.../init.log`: what initializing the data printed;
//! - `<base>/data/<project>/<name>/`: the data, unless `data` says otherwise.

#[cfg(feature = "backups")]
pub mod backup;
pub mod commands;
#[cfg(feature = "backups")]
mod import;
mod mongodb;
mod mysql;
mod postgres;
#[cfg(feature = "backups")]
mod seal;
pub mod update;
pub mod upgrade;
mod valkey;

use crate::engines::platform::Platform;
use crate::engines::store::{Build, Store};
use anyhow::{Context, anyhow, bail};
use pm3_common::config::ProcessConfig;
use pm3_common::database::{Connection, DbSettings, Engine, identifier_of};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// The OS account a database runs as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    /// Another account than the daemon's: switch to it.
    pub switch: bool,
}

/// How one start of a database goes.
#[derive(Debug)]
pub struct Runtime {
    pub name: String,
    pub engine: Engine,
    pub build: Option<Build>,
    /// `None`: nothing runs (sqlite).
    pub exec: Option<PathBuf>,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
    pub owner: Owner,
    /// Asks the engine to stop: postgres SIGINT (fast), others SIGTERM.
    pub stop_signal: i32,
    pub port: Option<u16>,
    pub state: PathBuf,
    pub data: PathBuf,
    pub settings: DbSettings,
    pub project: String,
    /// Role, databases and extensions are made (this start).
    pub provisioned: AtomicBool,
    /// This run goes on: its backup timers stop when it ends.
    pub alive: AtomicBool,
    /// Where the project's file is: backup commands run there.
    #[cfg_attr(not(feature = "backups"), allow(dead_code))]
    pub project_dir: PathBuf,
    /// When this run was prepared (unix s).
    #[cfg_attr(not(feature = "backups"), allow(dead_code))]
    pub started_unix: i64,
}

impl Runtime {
    pub fn run_dir(&self) -> PathBuf {
        self.state.join("run")
    }

    pub fn conf_dir(&self) -> PathBuf {
        self.state.join("conf")
    }

    /// A command of the engine's build, as the database's user.
    pub fn tool(&self, name: &str) -> anyhow::Result<tokio::process::Command> {
        let build = self
            .build
            .as_ref()
            .ok_or_else(|| anyhow!("{} has no engine build", self.name))?;
        Ok(self.tool_of(build, name))
    }

    /// A command of another build (the old one, in an upgrade).
    pub fn tool_of(&self, build: &Build, name: &str) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(build.tool(name));
        cmd.env_clear()
            .envs(&self.env)
            .current_dir(&self.cwd)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        if self.owner.switch {
            cmd.uid(self.owner.uid).gid(self.owner.gid);
        }
        cmd.env("LD_LIBRARY_PATH", build.ld_path());
        cmd
    }
}

/// Ports given to databases of this daemon, and to whom.
static TAKEN_PORTS: Mutex<Option<HashMap<u16, String>>> = Mutex::new(None);

/// Runtimes of the databases started since the daemon started, by name.
static RUNTIMES: Mutex<Option<HashMap<String, Arc<Runtime>>>> = Mutex::new(None);

/// A database of this daemon that runs on build `name`.
pub fn runtime_of_build(name: &str) -> Option<Arc<Runtime>> {
    RUNTIMES
        .lock()
        .ok()?
        .as_ref()?
        .values()
        .find(|r| r.build.as_ref().is_some_and(|b| b.name == name))
        .cloned()
}

/// Every database of this daemon that has run since it started.
pub fn runtimes() -> Vec<Arc<Runtime>> {
    RUNTIMES
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|m| m.values().cloned().collect()))
        .unwrap_or_default()
}

pub fn runtime(name: &str) -> Option<Arc<Runtime>> {
    RUNTIMES.lock().ok()?.as_ref()?.get(name).cloned()
}

fn keep_runtime(rt: Arc<Runtime>) {
    if let Ok(mut g) = RUNTIMES.lock() {
        g.get_or_insert_with(HashMap::new)
            .insert(rt.name.clone(), rt);
    }
}

#[cfg(unix)]
pub fn running_as_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}
#[cfg(not(unix))]
pub fn running_as_root() -> bool {
    false
}

/// `~/.pm3`, or `/var/lib/pm3` for the root daemon (its databases run as
/// other users, who cannot reach into `/root`).
/// A root daemon with another home (`PM3_HOME`, tests) keeps its own
/// directory there, named after the home.
pub fn base_dir() -> PathBuf {
    let home = pm3_common::paths::pm3_home_dir();
    if !running_as_root() {
        return home;
    }
    let base = PathBuf::from(ROOT_BASE);
    if home == Path::new("/root/.pm3") {
        base
    } else {
        let hash = pm3_common::net::sha256_hex(home.to_string_lossy().as_bytes());
        base.join("instances").join(&hash[..12])
    }
}

/// Extensions from packages come in a build of their own.
pub(crate) fn variant_of(db: &DbSettings) -> Vec<String> {
    let mut variant: Vec<String> = Vec::new();
    if db.engine == Engine::Postgres {
        for x in &db.extensions {
            let (pkg, ext, _) = crate::engines::sources::extension_package(x, "0");
            if pkg.is_some() && !variant.contains(&ext) {
                variant.push(ext);
            }
        }
        variant.sort();
    }
    variant
}

pub(crate) fn project_of(cfg: &ProcessConfig) -> String {
    cfg.project.clone().unwrap_or_else(|| "_".into())
}

pub fn state_dir(project: &str, name: &str) -> PathBuf {
    base_dir().join("databases").join(project).join(name)
}

fn data_dir(cfg: &ProcessConfig, db: &DbSettings) -> PathBuf {
    db.data.clone().unwrap_or_else(|| {
        base_dir()
            .join("data")
            .join(project_of(cfg))
            .join(&cfg.proc_name)
    })
}

/// What pm3 remembers of a database between starts.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct State {
    pub engine: Option<Engine>,
    /// The version in use: a floating `engine` keeps it until `update`.
    pub version: Option<String>,
    pub port: Option<u16>,
    /// The build it runs on: `postgres/18.7+vector-debian13-amd64`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// `pm3 db upgrade --to 18`: the next start moves the data to 18.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade_to: Option<String>,
    /// Why that move failed (the start went on with the old version).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade_error: Option<String>,
    /// The data as it was before the last upgrade, until `--finish`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_data: Option<PathBuf>,
}

impl State {
    pub fn read(dir: &Path) -> State {
        std::fs::read(dir.join("state.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn write(&self, dir: &Path) -> anyhow::Result<()> {
        crate::engines::lock::write_private(
            &dir.join("state.json"),
            &serde_json::to_vec_pretty(self)?,
        )
    }
}

/// `secret.kdl`: `key "value"` lines.
pub struct Secrets(BTreeMap<String, String>);

impl Secrets {
    pub fn read(dir: &Path) -> Secrets {
        let text = std::fs::read_to_string(dir.join("secret.kdl")).unwrap_or_default();
        let mut m = BTreeMap::new();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with("//") {
                continue;
            }
            if let Some((k, v)) = line.split_once(' ')
                && let Some(v) = v.trim().strip_prefix('"').and_then(|v| v.strip_suffix('"'))
            {
                m.insert(k.to_string(), v.replace("\\\"", "\"").replace("\\\\", "\\"));
            }
        }
        Secrets(m)
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    /// The value of `key`, made (and written) if there is none.
    pub fn get_or_make(&mut self, dir: &Path, key: &str) -> anyhow::Result<String> {
        if let Some(v) = self.0.get(key) {
            return Ok(v.clone());
        }
        let v = new_password();
        self.0.insert(key.to_string(), v.clone());
        self.write(dir)?;
        Ok(v)
    }

    pub fn set(&mut self, dir: &Path, key: &str, value: &str) -> anyhow::Result<()> {
        if self.0.get(key).map(String::as_str) != Some(value) {
            self.0.insert(key.to_string(), value.to_string());
            self.write(dir)?;
        }
        Ok(())
    }

    fn write(&self, dir: &Path) -> anyhow::Result<()> {
        let mut text =
            String::from("// Passwords of this database. Written by pm3; never shown.\n");
        for (k, v) in &self.0 {
            text.push_str(&format!(
                "{k} \"{}\"\n",
                v.replace('\\', "\\\\").replace('"', "\\\"")
            ));
        }
        crate::engines::lock::write_private(&dir.join("secret.kdl"), text.as_bytes())
    }
}

pub fn new_password() -> String {
    use rand::Rng;
    rand::thread_rng()
        .sample_iter(&rand::distributions::Alphanumeric)
        .take(32)
        .map(char::from)
        .collect()
}

/// `pm3-<project>-<name>`, at most 32 characters, as `useradd` takes it.
#[cfg_attr(not(unix), allow(dead_code))]
pub fn os_user_name(project: &str, name: &str) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| {
                let c = c.to_ascii_lowercase();
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect()
    };
    let full = format!("pm3-{}-{}", clean(project), clean(name));
    if full.len() <= 32 {
        return full;
    }
    let hash = pm3_common::net::sha256_hex(full.as_bytes());
    format!("{}-{}", &full[..23], &hash[..8])
}

#[cfg(unix)]
fn lookup_user(name: &str) -> Option<(u32, u32)> {
    let out = std::process::Command::new("getent")
        .args(["passwd", name])
        .output()
        .ok()?;
    let line = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .to_string();
    let f: Vec<&str> = line.split(':').collect();
    Some((f.get(2)?.parse().ok()?, f.get(3)?.parse().ok()?))
}

/// The daemon's own account.
fn daemon_account() -> Owner {
    #[cfg(unix)]
    let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    #[cfg(not(unix))]
    let (uid, gid) = (0, 0);
    Owner {
        name: std::env::var("USER").unwrap_or_else(|_| "root".into()),
        uid,
        gid,
        switch: false,
    }
}

/// The account of a database: its own (made once) under the root daemon,
/// the daemon's otherwise.
fn owner(project: &str, name: &str, home: &Path) -> anyhow::Result<Owner> {
    #[cfg(unix)]
    {
        if running_as_root() {
            let user = os_user_name(project, name);
            if lookup_user(&user).is_none() {
                let shell = if Path::new("/usr/sbin/nologin").exists() {
                    "/usr/sbin/nologin"
                } else {
                    "/bin/false"
                };
                let out = std::process::Command::new("useradd")
                    .args(["--system", "--user-group", "--no-create-home", "--home-dir"])
                    .arg(home)
                    .args(["--shell", shell, "--comment", "pm3 database"])
                    .arg(&user)
                    .output()
                    .context("useradd")?;
                if !out.status.success() {
                    bail!(
                        "cannot create the user {user}: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                }
            }
            let (uid, gid) = lookup_user(&user)
                .ok_or_else(|| anyhow!("the user {user} was made but cannot be found"))?;
            return Ok(Owner {
                name: user,
                uid,
                gid,
                switch: true,
            });
        }
        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        let name = std::env::var("USER")
            .ok()
            .filter(|u| !u.is_empty())
            .or_else(|| {
                let out = std::process::Command::new("id").arg("-un").output().ok()?;
                Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
            })
            .unwrap_or_else(|| "postgres".into());
        Ok(Owner {
            name,
            uid,
            gid,
            switch: false,
        })
    }
    #[cfg(not(unix))]
    {
        let _ = (project, name, home);
        Ok(Owner {
            name: std::env::var("USERNAME").unwrap_or_else(|_| "pm3".into()),
            uid: 0,
            gid: 0,
            switch: false,
        })
    }
}

/// pm3's own directories of the root daemon: builds, data and state.
pub const ROOT_BASE: &str = "/var/lib/pm3";

/// Lets a database's own user pass through pm3's directories on the way to
/// `to` (its build, its data): each directory from `to` up to
/// [`ROOT_BASE`] gets `o+x`, never `o+r`. The root daemon runs with
/// `UMask=0077`, so the directories it makes are 0700 until this opens
/// them (0711); it runs before every start, which also mends installations
/// made before it. A path outside [`ROOT_BASE`] is the user's to arrange.
pub fn open_passage(to: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let base = Path::new(ROOT_BASE);
        if !running_as_root() || !to.starts_with(base) {
            return Ok(());
        }
        for dir in to.ancestors() {
            if !dir.starts_with(base) {
                break;
            }
            let meta = std::fs::symlink_metadata(dir)
                .with_context(|| format!("cannot read {}", dir.display()))?;
            if !meta.is_dir() {
                continue;
            }
            let mode = meta.permissions().mode() & 0o7777;
            if mode & 0o011 != 0o011 {
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode | 0o011))
                    .with_context(|| format!("cannot open {} to pass through", dir.display()))?;
            }
        }
    }
    let _ = to;
    Ok(())
}

/// A directory only `owner` reads and writes.
pub fn private_dir(path: &Path, owner: &Owner) -> anyhow::Result<()> {
    std::fs::create_dir_all(path).with_context(|| format!("cannot create {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
        if owner.switch {
            std::os::unix::fs::chown(path, Some(owner.uid), Some(owner.gid))
                .with_context(|| format!("cannot give {} to {}", path.display(), owner.name))?;
        }
    }
    let _ = owner;
    Ok(())
}

/// Writes a file of the database's own (0600, its owner).
pub fn owned_file(path: &Path, text: &str, owner: &Owner) -> anyhow::Result<()> {
    crate::engines::lock::write_private(path, text.as_bytes())?;
    #[cfg(unix)]
    if owner.switch {
        std::os::unix::fs::chown(path, Some(owner.uid), Some(owner.gid))?;
    }
    let _ = owner;
    Ok(())
}

/// The port: `port`, or the one it had, or the engine's if free, else the
/// next free one.
fn choose_port(name: &str, db: &DbSettings, state: &State) -> anyhow::Result<Option<u16>> {
    let mut taken = TAKEN_PORTS.lock().unwrap_or_else(|e| e.into_inner());
    let taken = taken.get_or_insert_with(HashMap::new);
    let mut take = |p: u16| {
        taken.insert(p, name.to_string());
        Ok(Some(p))
    };
    if let Some(p) = db.port {
        return take(p);
    }
    if let Some(p) = state.port {
        return take(p);
    }
    let Some(default) = db.engine.default_port() else {
        return Ok(None);
    };
    for p in default..default.saturating_add(100) {
        // Two databases starting at once must not pick the same free port.
        let other = taken.get(&p).is_some_and(|n| n != name);
        if !other && crate::process_runner::ports::check_free(p).is_ok() {
            taken.insert(p, name.to_string());
            return Ok(Some(p));
        }
    }
    bail!("no free port from {default} to {}", default + 99)
}

/// The application's role and database names.
pub fn app_role(project: &str) -> String {
    identifier_of(project)
}

pub fn app_databases(db: &DbSettings, project: &str) -> Vec<String> {
    if db.databases.is_empty() {
        vec![identifier_of(project)]
    } else {
        db.databases.clone()
    }
}

/// Everything before a start; see the module.
pub async fn prepare(cfg: &ProcessConfig) -> anyhow::Result<Arc<Runtime>> {
    let db = cfg
        .database
        .clone()
        .ok_or_else(|| anyhow!("{} has no database settings", cfg.proc_name))?;
    let project = project_of(cfg);
    let state_dir = state_dir(&project, &cfg.proc_name);
    // A sqlite file is the applications' own: it stays with the daemon's account.
    let owner = if db.engine == Engine::Sqlite {
        daemon_account()
    } else {
        owner(&project, &cfg.proc_name, &state_dir)?
    };
    // The base and the project's directory: others may pass, not list.
    for d in [
        base_dir().join("databases"),
        base_dir().join("databases").join(&project),
    ] {
        std::fs::create_dir_all(&d)?;
        #[cfg(unix)]
        if running_as_root() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o711))?;
        }
    }
    private_dir(&state_dir, &owner)?;
    let mut state = State::read(&state_dir);
    if state.engine.is_some_and(|e| e != db.engine) {
        bail!(
            "{} holds {} data, not {}; to start anew, delete it: pm3 delete {} --data",
            cfg.proc_name,
            state.engine.map(|e| e.to_string()).unwrap_or_default(),
            db.engine,
            cfg.proc_name
        );
    }
    let req = db.version_req().map_err(|e| anyhow!("engine: {e}"))?;
    let platform = Platform::detect();
    let variant = variant_of(&db);
    let store = Store::new(&pm3_common::paths::pm3_home_dir());
    // Another major version in the file: the data moves only by
    // `pm3 db upgrade`; until then the database runs what it has.
    let (req, upgrading) = upgrade::pin(&cfg.proc_name, db.engine, req, &mut state);
    let build = match db.engine {
        Engine::Sqlite => match store
            .ensure(db.engine, &req, state.version.as_deref(), &platform, &[])
            .await
        {
            Ok(b) => Some(b),
            Err(e) => {
                eprintln!(
                    "[pm3] {}: no sqlite3 tool ({e:#}); backups need it",
                    cfg.proc_name
                );
                None
            }
        },
        _ => Some(
            store
                .ensure(
                    db.engine,
                    &req,
                    state.version.as_deref(),
                    &platform,
                    &variant,
                )
                .await?,
        ),
    };
    if let Some(b) = &build {
        store.verify(b)?;
        state.version = Some(b.version.clone());
        state.build = Some(b.name.clone());
    }
    let port = choose_port(&cfg.proc_name, &db, &state)?;
    state.engine = Some(db.engine);
    state.port = port;
    state.write(&state_dir)?;

    let data = match db.engine {
        Engine::Sqlite => db
            .file
            .clone()
            .ok_or_else(|| anyhow!("{} has no file", cfg.proc_name))?,
        _ => data_dir(cfg, &db),
    };
    let mut env = BTreeMap::new();
    env.insert("PATH".into(), "/usr/local/bin:/usr/bin:/bin".into());
    env.insert("HOME".into(), state_dir.to_string_lossy().into_owned());
    env.insert("LANG".into(), "C.UTF-8".into());
    if let Some(b) = &build {
        env.insert("LD_LIBRARY_PATH".into(), b.ld_path());
    }
    let mut rt = Runtime {
        name: cfg.proc_name.clone(),
        engine: db.engine,
        build,
        exec: None,
        args: Vec::new(),
        cwd: state_dir.clone(),
        env,
        owner,
        stop_signal: sigterm(),
        port,
        state: state_dir.clone(),
        data,
        settings: db.clone(),
        project: project.clone(),
        provisioned: AtomicBool::new(false),
        alive: AtomicBool::new(true),
        started_unix: pm3_common::time::now_unix_ms() / 1000,
        project_dir: cfg
            .infra_file
            .as_ref()
            .and_then(|f| f.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| cfg.exec_dir.clone()),
    };
    // Its own user reaches its build, its data and its state through pm3's
    // directories (0711), whatever the daemon's umask made them.
    if rt.owner.switch {
        if let Some(b) = &rt.build {
            open_passage(&b.dir)?;
        }
        if let Some(parent) = rt.data.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
            open_passage(parent)?;
        }
        if let Some(parent) = state_dir.parent() {
            open_passage(parent)?;
        }
    }
    // The password applications use.
    let mut secrets = Secrets::read(&state_dir);
    if db.auth {
        let password = match &db.password_env {
            Some(var) => {
                let env = crate::process_runner::env_file::load(&cfg.proc_name).unwrap_or_default();
                env.get(var).cloned().ok_or_else(|| {
                    anyhow!(
                        "password-env \"{var}\": the variable is not set for {} (put it in the project's env-file)",
                        cfg.proc_name
                    )
                })?
            }
            None => secrets.get_or_make(&state_dir, "password")?,
        };
        secrets.set(&state_dir, "password", &password)?;
    }
    if let Some(from) = upgrading {
        upgrade::convert(&mut rt, &from, &mut state, &store, &platform, &variant).await?;
    }
    match db.engine {
        Engine::Postgres => postgres::prepare(&mut rt, &mut secrets).await?,
        Engine::Valkey => valkey::prepare(&mut rt, &mut secrets).await?,
        Engine::Mysql | Engine::Mariadb => mysql::prepare(&mut rt, &mut secrets).await?,
        Engine::Mongodb => mongodb::prepare(&mut rt, &mut secrets).await?,
        Engine::Sqlite => prepare_sqlite(&mut rt).await?,
    }
    write_connection(&rt)?;
    let rt = Arc::new(rt);
    keep_runtime(Arc::clone(&rt));
    Ok(rt)
}

#[cfg(unix)]
fn sigterm() -> i32 {
    libc::SIGTERM
}
#[cfg(not(unix))]
fn sigterm() -> i32 {
    15
}

async fn prepare_sqlite(rt: &mut Runtime) -> anyhow::Result<()> {
    let file = rt.data.clone();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("cannot create the directory of {}", file.display()))?;
    }
    if !file.exists()
        && let Some(_) = &rt.build
    {
        // An empty database in WAL mode, which lets readers and a writer work at once.
        let mut cmd = rt.tool("sqlite3")?;
        cmd.arg(&file).arg("PRAGMA journal_mode=WAL;");
        let out = cmd.output().await?;
        if !out.status.success() {
            bail!(
                "sqlite3 could not create {}: {}",
                file.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    }
    rt.provisioned.store(true, Ordering::Relaxed);
    Ok(())
}

/// Whether the database answers, and its role and databases are made.
pub async fn ready(name: &str) -> Result<(), String> {
    let rt = runtime(name).ok_or_else(|| "not started by this daemon yet".to_string())?;
    let r = match rt.engine {
        Engine::Postgres => postgres::ready(&rt).await,
        Engine::Valkey => valkey::ready(&rt).await,
        Engine::Mysql | Engine::Mariadb => mysql::ready(&rt).await,
        Engine::Mongodb => mongodb::ready(&rt).await,
        Engine::Sqlite => Ok(()),
    };
    // It answers, but its role or databases could not be made: that does
    // not pass by waiting, so `pm3 ls` (and alerts) say it.
    let key = format!("provision:{name}");
    match &r {
        Err(e) if e.starts_with(PROVISIONING) => crate::notices::raise(
            &key,
            name,
            crate::notices::Level::Critical,
            e,
            Some(&format!("pm3 logs {name}")),
        ),
        Ok(()) => crate::notices::clear(&key),
        Err(_) => {}
    }
    r
}

/// The start of a readiness error that is about the role and databases.
pub const PROVISIONING: &str = "cannot make its role and databases: ";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ConnectionFile {
    engine: Engine,
    host: String,
    port: Option<u16>,
    user: String,
    database: String,
    file: Option<PathBuf>,
    auth: bool,
}

fn write_connection(rt: &Runtime) -> anyhow::Result<()> {
    let c = ConnectionFile {
        engine: rt.engine,
        host: "127.0.0.1".into(),
        port: rt.port,
        user: match rt.engine {
            Engine::Sqlite => String::new(),
            _ => app_role(&rt.project),
        },
        database: app_databases(&rt.settings, &rt.project)[0].clone(),
        file: (rt.engine == Engine::Sqlite).then(|| rt.data.clone()),
        auth: rt.settings.auth,
    };
    crate::engines::lock::write_private(
        &rt.state.join("connection.json"),
        &serde_json::to_vec_pretty(&c)?,
    )
}

/// How applications reach database `name` of `project`, password included.
pub fn connection(project: &str, name: &str) -> anyhow::Result<Connection> {
    let dir = state_dir(project, name);
    let bytes = std::fs::read(dir.join("connection.json"))
        .map_err(|_| anyhow!("database {name} has not started yet"))?;
    let c: ConnectionFile = serde_json::from_slice(&bytes)?;
    let password = if c.auth {
        Secrets::read(&dir).get("password").map(str::to_string)
    } else {
        None
    };
    Ok(Connection {
        engine: Some(c.engine),
        host: c.host,
        port: c.port,
        user: c.user,
        password,
        database: c.database,
        file: c.file,
    })
}

/// The variables of every database `cfg` uses.
/// What `pm3 describe` shows of a database: its build, where it listens,
/// its data, backups, updates and logs. No secrets.
pub fn describe(rt: &Runtime) -> serde_json::Value {
    let state = State::read(&rt.state);
    let mut listen = vec!["127.0.0.1".to_string()];
    if rt.engine != Engine::Sqlite && std::net::TcpListener::bind("[::1]:0").is_ok() {
        listen.push("::1".into());
    }
    listen.extend(rt.settings.listen.iter().cloned());
    if rt.engine == Engine::Sqlite {
        listen.clear();
    }
    let size = crate::disk::tree_size(&rt.data);
    let mut logs = vec![rt.state.join("logs").display().to_string()];
    for f in ["update.log", "upgrade.log", "init.log"] {
        if rt.state.join(f).is_file() {
            logs.push(rt.state.join(f).display().to_string());
        }
    }
    #[allow(unused_mut)]
    let mut backups: Vec<serde_json::Value> = Vec::new();
    #[cfg(feature = "backups")]
    {
        let all = backup::records(&rt.state);
        for b in &rt.settings.backups {
            let label = b.label();
            let last = all.iter().rev().find(|r| r.block == label);
            logs.push(backup::log_path(&rt.state, &label).display().to_string());
            backups.push(serde_json::json!({
                "block": label,
                "schedule": b.schedule,
                "format": b.format,
                "to": b.to.iter().map(|t| t.url.clone()).collect::<Vec<_>>(),
                "encrypted": b.encrypt_env.is_some(),
                "last": last.map(|r| serde_json::json!({
                    "id": r.id, "at": r.at, "ok": r.ok, "error": r.error,
                    "sent": r.sent.iter().map(|s| serde_json::json!({
                        "to": s.to, "ok": s.ok, "error": s.error,
                    })).collect::<Vec<_>>(),
                })),
            }));
        }
    }
    serde_json::json!({
        "engine": rt.engine.to_string(),
        "asked": rt.settings.engine_text(),
        "version": rt.build.as_ref().map(|b| b.version.clone()),
        "build": rt.build.as_ref().map(|b| b.name.clone()),
        "source": rt.build.as_ref().map(|b| b.source.clone()),
        "extensions": rt.settings.extensions,
        "port": rt.port,
        "listen": listen,
        "tls": rt.settings.tls.is_some(),
        "data": rt.data,
        "data_bytes": size,
        "os_user": rt.owner.name,
        "update": {
            "schedule": rt.settings.update.schedule,
            "mode": rt.settings.update_mode().as_str(),
        },
        "backups": backups,
        "old_data": state.old_data,
        "logs": logs,
    })
}

pub fn uses_env(cfg: &ProcessConfig) -> anyhow::Result<Vec<(String, String)>> {
    let project = project_of(cfg);
    let mut out = Vec::new();
    for u in &cfg.uses {
        let c = connection(&project, &u.name)?;
        out.extend(c.vars(u.env.as_deref()));
    }
    Ok(out)
}

/// A certificate of its own for `tls "self-signed"`, made once with openssl.
pub fn self_signed(rt: &Runtime) -> anyhow::Result<(String, String)> {
    let cert = rt.conf_dir().join("server.crt");
    let key = rt.conf_dir().join("server.key");
    if !cert.exists() || !key.exists() {
        let out = std::process::Command::new("openssl")
            .args([
                "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "3650", "-subj",
            ])
            .arg(format!("/CN={}", rt.name))
            .arg("-keyout")
            .arg(&key)
            .arg("-out")
            .arg(&cert)
            .output()
            .map_err(|e| anyhow!("tls \"self-signed\" needs openssl: {e}"))?;
        if !out.status.success() {
            bail!(
                "openssl could not make a certificate: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        #[cfg(unix)]
        for f in [&cert, &key] {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o600))?;
            if rt.owner.switch {
                std::os::unix::fs::chown(f, Some(rt.owner.uid), Some(rt.owner.gid))?;
            }
        }
    }
    Ok((
        cert.to_string_lossy().into_owned(),
        key.to_string_lossy().into_owned(),
    ))
}

/// Settings values as KDL wrote them, for an engine's config file:
/// `"16MB"` → `16MB` (the caller quotes it its own way).
pub fn unquote(v: &str) -> (String, bool) {
    if let Some(s) = v.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        (s.replace("\\\"", "\"").replace("\\\\", "\\"), true)
    } else if v == "#true" {
        ("on".into(), false)
    } else if v == "#false" {
        ("off".into(), false)
    } else {
        (v.to_string(), false)
    }
}

/// `128M` → `128MB` (postgres), in whole megabytes.
pub fn megabytes(bytes: u64) -> u64 {
    (bytes / (1024 * 1024)).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_values() {
        assert_eq!(os_user_name("shop", "db"), "pm3-shop-db");
        let long = os_user_name("a-very-long-project-name", "and-a-long-database");
        assert!(
            long.len() <= 32 && long.starts_with("pm3-a-very-long"),
            "{long}"
        );
        assert_eq!(unquote("\"16MB\""), ("16MB".into(), true));
        assert_eq!(unquote("200"), ("200".into(), false));
        assert_eq!(unquote("#true"), ("on".into(), false));
        assert_eq!(new_password().len(), 32);
    }
}
