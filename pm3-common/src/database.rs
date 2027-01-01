//! `database "NAME" { engine "postgres 18" ... }`: a database managed by the
//! daemon as an ordinary process, with its engine, data directory, password,
//! port, health, backups and updates. Only `engine` is needed (and `file` for
//! SQLite); everything else has a default from [`Engine`].
//!
//! pm3 is the infrastructure layer, not a migration tool: it makes the engine,
//! the process, the port, the OS user, the data directory, the role and an
//! empty database, the password, extensions, backups and engine updates.
//! Schemas, migrations and seed data are the application's (a job with
//! `on "up"` runs them).

use crate::config::{format_duration_ms, format_size};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The engines pm3 runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Engine {
    Postgres,
    Mysql,
    Mariadb,
    Valkey,
    Mongodb,
    Sqlite,
}

pub const ENGINES: &[Engine] = &[
    Engine::Postgres,
    Engine::Mysql,
    Engine::Mariadb,
    Engine::Valkey,
    Engine::Mongodb,
    Engine::Sqlite,
];

impl Engine {
    pub fn as_str(self) -> &'static str {
        match self {
            Engine::Postgres => "postgres",
            Engine::Mysql => "mysql",
            Engine::Mariadb => "mariadb",
            Engine::Valkey => "valkey",
            Engine::Mongodb => "mongodb",
            Engine::Sqlite => "sqlite",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "postgres" | "postgresql" => Engine::Postgres,
            "mysql" => Engine::Mysql,
            "mariadb" => Engine::Mariadb,
            "valkey" | "redis" => Engine::Valkey,
            "mongodb" | "mongo" => Engine::Mongodb,
            "sqlite" | "sqlite3" => Engine::Sqlite,
            _ => return None,
        })
    }

    /// The major version taken when `engine` names none.
    pub fn default_major(self) -> Option<&'static str> {
        match self {
            Engine::Postgres => Some("18"),
            Engine::Mysql => Some("8.4"),
            Engine::Mariadb => Some("11.8"),
            Engine::Valkey => Some("9"),
            Engine::Mongodb => Some("8.0"),
            Engine::Sqlite => None,
        }
    }

    /// How many parts of the version number make the major version: the
    /// part whose change changes the data format.
    pub fn major_parts(self) -> usize {
        match self {
            Engine::Postgres | Engine::Valkey | Engine::Sqlite => 1,
            Engine::Mysql | Engine::Mariadb | Engine::Mongodb => 2,
        }
    }

    pub fn default_port(self) -> Option<u16> {
        match self {
            Engine::Postgres => Some(5432),
            Engine::Mysql | Engine::Mariadb => Some(3306),
            Engine::Valkey => Some(6379),
            Engine::Mongodb => Some(27017),
            Engine::Sqlite => None,
        }
    }

    /// Default memory for the engine's cache.
    pub fn default_memory(self) -> Option<u64> {
        match self {
            Engine::Postgres | Engine::Valkey => Some(128 << 20),
            Engine::Mysql | Engine::Mariadb | Engine::Mongodb => Some(256 << 20),
            Engine::Sqlite => None,
        }
    }

    /// Backup formats, the default first.
    pub fn backup_formats(self) -> &'static [&'static str] {
        match self {
            Engine::Postgres => &["custom", "sql", "directory", "tar"],
            Engine::Mysql => &["sql"],
            Engine::Mariadb => &["sql", "physical"],
            Engine::Valkey => &["rdb"],
            Engine::Mongodb => &["archive", "bson"],
            Engine::Sqlite => &["db", "sql"],
        }
    }

    pub fn default_kill_timeout_ms(self) -> u64 {
        match self {
            Engine::Valkey => 120_000,
            Engine::Sqlite => 5_000,
            _ => 300_000,
        }
    }

    /// Keys of `settings` that would change how the engine listens or
    /// authenticates: `listen` and `auth` say that, and only they.
    pub fn forbidden_settings(self) -> &'static [&'static str] {
        match self {
            Engine::Postgres => &[
                "listen_addresses",
                "port",
                "unix_socket_directories",
                "unix_socket_permissions",
                "hba_file",
                "ident_file",
                "ssl",
                "ssl_cert_file",
                "ssl_key_file",
                "password_encryption",
                "data_directory",
                "logging_collector",
                "log_directory",
                "shared_preload_libraries",
                "extension_control_path",
                "dynamic_library_path",
            ],
            Engine::Mysql | Engine::Mariadb => &[
                "bind-address",
                "bind_address",
                "port",
                "socket",
                "skip-grant-tables",
                "skip_grant_tables",
                "skip-networking",
                "require_secure_transport",
                "mysqlx",
                "datadir",
                "log_error",
                "log-error",
                "general_log",
                "slow_query_log",
                "log_bin",
                "log-bin",
                "local_infile",
            ],
            Engine::Valkey => &[
                "bind",
                "port",
                "protected-mode",
                "requirepass",
                "aclfile",
                "user",
                "unixsocket",
                "unixsocketperm",
                "dir",
                "logfile",
                "tls-port",
                "tls-cert-file",
                "tls-key-file",
            ],
            // A key here also forbids the keys under it (`net.tls.mode`).
            Engine::Mongodb => &[
                "net.bindIp",
                "net.bindIpAll",
                "net.port",
                "net.ipv6",
                "net.unixDomainSocket",
                "net.tls",
                "security.authorization",
                "security.keyFile",
                "security.clusterAuthMode",
                "security.transitionToAuth",
                "storage.dbPath",
                "systemLog",
                "processManagement",
                "replication.replSetName",
            ],
            Engine::Sqlite => &[],
        }
    }
}

impl std::fmt::Display for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What the version after the engine's name asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionReq {
    /// Nothing written: the default major version, fixed at the first `up`.
    Default,
    /// `18`, `8.4`: the latest stable release of that major version, kept up
    /// to date by `update`.
    Major(String),
    /// `18.1`, `8.4.6`: exactly this release; only `notify`/`off` updates.
    Exact(String),
    /// `19beta2`, `9.1.0-rc1`: a pre-release, only when written in full.
    Pre(String),
}

impl VersionReq {
    /// Reads the version part of `engine "postgres 18"` for `engine`.
    pub fn parse(engine: Engine, text: Option<&str>) -> Result<Self, String> {
        let Some(text) = text.map(str::trim).filter(|t| !t.is_empty()) else {
            return Ok(VersionReq::Default);
        };
        if engine == Engine::Sqlite {
            return if text.starts_with('3') {
                Ok(VersionReq::Exact(text.to_string()))
            } else {
                Err(format!(
                    "sqlite has one version line, 3.x; write engine \"sqlite\" or engine \"sqlite {}\"",
                    "3.51.0"
                ))
            };
        }
        if !text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            || !text.starts_with(|c: char| c.is_ascii_digit())
        {
            return Err(format!("'{text}' is not a version of {engine}"));
        }
        if is_prerelease(text) {
            return Ok(VersionReq::Pre(text.to_string()));
        }
        let parts: Vec<&str> = text.split('.').collect();
        if parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(format!("'{text}' is not a version of {engine}"));
        }
        let major = engine.major_parts();
        // `mongodb 8`: the 8.0 series; 8.2 and 8.3 are its minor releases,
        // each moved to by `pm3 db upgrade`.
        if engine == Engine::Mongodb && parts.len() == 1 {
            return Ok(VersionReq::Major(format!("{text}.0")));
        }
        if parts.len() < major {
            let examples = match engine {
                Engine::Mysql => "8.0 or 8.4",
                Engine::Mariadb => "10.11 or 11.8",
                Engine::Mongodb => "7.0 or 8.0",
                _ => "",
            };
            return Err(format!(
                "\"{engine} {text}\" names no major version of {engine}; write {examples}"
            ));
        }
        if parts.len() == major {
            Ok(VersionReq::Major(text.to_string()))
        } else {
            Ok(VersionReq::Exact(text.to_string()))
        }
    }

    /// Whether `update` may install newer releases on its own.
    pub fn floats(&self) -> bool {
        matches!(self, VersionReq::Default | VersionReq::Major(_))
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            VersionReq::Default => None,
            VersionReq::Major(v) | VersionReq::Exact(v) | VersionReq::Pre(v) => Some(v),
        }
    }
}

/// `beta`, `rc`, `alpha`, snapshots and dev builds: never taken on their own.
pub fn is_prerelease(version: &str) -> bool {
    let v = version.to_ascii_lowercase();
    [
        "alpha", "beta", "rc", "snapshot", "dev", "pre", "preview", "devel",
    ]
    .iter()
    .any(|w| v.contains(w))
}

/// The major version of a full version number of `engine`: `18.1` → `18`,
/// `8.4.6` → `8.4`, `19beta2` → `19`.
pub fn major_of(engine: Engine, version: &str) -> String {
    let digits_end = |s: &str| s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let mut out = Vec::new();
    for part in version.split('.').take(engine.major_parts()) {
        let end = digits_end(part);
        out.push(&part[..end]);
        if end < part.len() {
            break;
        }
    }
    out.join(".")
}

/// Compares version numbers part by part as numbers (`18.10` > `18.9`).
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let key = |s: &str| -> Vec<(u64, String)> {
        s.split(['.', '-', '_'])
            .map(|p| {
                let end = p.find(|c: char| !c.is_ascii_digit()).unwrap_or(p.len());
                (p[..end].parse().unwrap_or(0), p[end..].to_string())
            })
            .collect()
    };
    let (ka, kb) = (key(a), key(b));
    for (x, y) in ka.iter().zip(&kb) {
        // A release sorts after its pre-releases: "" > "beta2".
        let ord =
            x.0.cmp(&y.0)
                .then_with(|| match (x.1.is_empty(), y.1.is_empty()) {
                    (true, false) => std::cmp::Ordering::Greater,
                    (false, true) => std::cmp::Ordering::Less,
                    _ => x.1.cmp(&y.1),
                });
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    ka.len().cmp(&kb.len())
}

/// `image`: a build of your own (a directory, or an archive by URL).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    /// `https://...` or an absolute directory.
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// `build { ... }`: pm3 builds the engine from source by its own recipe
/// with these additions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Build {
    /// An archive URL, or `git+https://...`.
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patches: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub configure: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cmake_options: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jobs: Option<u32>,
}

/// `extension "x" from="..." sha256="..." preload=#true build=#true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomExtension {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default)]
    pub preload: bool,
    #[serde(default)]
    pub build: bool,
}

/// `tls "self-signed"` or `tls { cert "..."; key "..." }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Tls {
    SelfSigned,
    Files { cert: PathBuf, key: PathBuf },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateMode {
    /// Install, restart, check health, go back if it fails.
    #[default]
    Auto,
    /// Only tell (an alert and a line in `ls`).
    Notify,
    Off,
}

impl UpdateMode {
    pub fn as_str(self) -> &'static str {
        match self {
            UpdateMode::Auto => "auto",
            UpdateMode::Notify => "notify",
            UpdateMode::Off => "off",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "auto" => UpdateMode::Auto,
            "notify" => UpdateMode::Notify,
            "off" => UpdateMode::Off,
            _ => return None,
        })
    }
}

pub const DEFAULT_UPDATE_SCHEDULE: &str = "0 4 * * 0";

/// `update { schedule ...; mode ...; backup ... }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Update {
    pub schedule: String,
    /// `None`: `auto` for a floating version, `notify` for a fixed one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<UpdateMode>,
    /// Back up first, when backups are set up.
    pub backup: bool,
}

impl Default for Update {
    fn default() -> Self {
        Self {
            schedule: DEFAULT_UPDATE_SCHEDULE.into(),
            mode: None,
            backup: true,
        }
    }
}

/// `keep 7` or `keep { daily 7; weekly 4; monthly 6 }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Keep {
    Count {
        n: u32,
    },
    Calendar {
        daily: u32,
        weekly: u32,
        monthly: u32,
    },
}

impl Default for Keep {
    fn default() -> Self {
        Keep::Count { n: 7 }
    }
}

/// `zstd:6`, `gzip:9`, `none`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Compress {
    None,
    Zstd { level: u8 },
    Gzip { level: u8 },
}

impl Compress {
    pub fn parse(text: &str) -> Result<Self, String> {
        let bad = || {
            format!(
                "compress \"{text}\": write zstd, zstd:1 to zstd:19, gzip, gzip:1 to gzip:9 or none"
            )
        };
        let (algo, level) = match text.split_once(':') {
            Some((a, l)) => (a, Some(l.parse::<u8>().map_err(|_| bad())?)),
            None => (text, None),
        };
        match algo {
            "none" if level.is_none() => Ok(Compress::None),
            "zstd" => {
                let level = level.unwrap_or(3);
                (1..=19)
                    .contains(&level)
                    .then_some(Compress::Zstd { level })
                    .ok_or_else(bad)
            }
            "gzip" => {
                let level = level.unwrap_or(6);
                (1..=9)
                    .contains(&level)
                    .then_some(Compress::Gzip { level })
                    .ok_or_else(bad)
            }
            _ => Err(bad()),
        }
    }

    pub fn text(self) -> String {
        match self {
            Compress::None => "none".into(),
            Compress::Zstd { level } => format!("zstd:{level}"),
            Compress::Gzip { level } => format!("gzip:{level}"),
        }
    }

    /// The file name suffix: `.zst`, `.gz` or nothing.
    pub fn suffix(self) -> &'static str {
        match self {
            Compress::None => "",
            Compress::Zstd { .. } => ".zst",
            Compress::Gzip { .. } => ".gz",
        }
    }
}

/// One `to "..."` of a backup block, with its properties.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub url: String,
    /// `endpoint`, `region`, `keep`, `token-env`, `identity`, `remote-dsync`,
    /// `access-key-env`, `secret-key-env`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub props: BTreeMap<String, String>,
}

pub const TARGET_PROPS: &[&str] = &[
    "endpoint",
    "region",
    "keep",
    "token-env",
    "identity",
    "remote-dsync",
    "access-key-env",
    "secret-key-env",
];

impl Target {
    pub fn kind(&self) -> &'static str {
        if self.url.starts_with("s3://") {
            "s3"
        } else if self.url.starts_with("dsync://") {
            "dsync"
        } else if self.url.starts_with('/') || self.url.starts_with('.') {
            "local"
        } else if self.url.contains(':') {
            "ssh"
        } else {
            "local"
        }
    }
}

/// One `backup` block. Without any, there are no backups.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backup {
    /// `None`: the unnamed block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub schedule: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    /// `None`: the engine's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// `None`: `zstd:3`, or `none` for formats that are compressed already.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compress: Option<Compress>,
    #[serde(default)]
    pub keep: Keep,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_local: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<Target>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypt_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// `format "directory"`: parallel dump jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jobs: Option<u32>,
}

pub const DEFAULT_BACKUP_TIMEOUT_MS: u64 = 3_600_000;

impl Backup {
    pub fn new(schedule: String) -> Self {
        Self {
            name: None,
            schedule,
            timezone: None,
            format: None,
            compress: None,
            keep: Keep::default(),
            keep_local: None,
            to: Vec::new(),
            encrypt_env: None,
            verify: None,
            run: None,
            restore: None,
            before: None,
            after: None,
            timeout_ms: None,
            jobs: None,
        }
    }

    /// `backup` or `backup:hourly`: the name of its job.
    pub fn label(&self) -> String {
        match &self.name {
            Some(n) => format!("backup:{n}"),
            None => "backup".into(),
        }
    }

    pub fn format_of(&self, engine: Engine) -> String {
        if self.run.is_some() {
            return "custom-command".into();
        }
        self.format
            .clone()
            .unwrap_or_else(|| engine.backup_formats()[0].to_string())
    }

    /// The compression in effect.
    pub fn compress_of(&self, engine: Engine) -> Compress {
        if let Some(c) = self.compress {
            return c;
        }
        let format = self.format_of(engine);
        // Already compressed: valkey's rdb. Postgres custom compresses
        // itself with this; mongodump's archive is compressed by pm3.
        match (engine, format.as_str()) {
            (Engine::Valkey, "rdb") => Compress::None,
            _ => Compress::Zstd { level: 3 },
        }
    }
}

/// `uses "db"` or `uses "db" env="ANALYTICS_URL"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Uses {
    pub name: String,
    /// The name of the main variable instead of `DATABASE_URL`/`REDIS_URL`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
}

/// Everything of one database.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DbSettings {
    pub engine: Engine,
    /// As written after the engine's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// SQLite: the database file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<Image>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<Build>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extensions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_extensions: Vec<CustomExtension>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<u64>,
    /// Databases made for the application; `None`: one named after the project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub databases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_env: Option<String>,
    /// `auth #false`: no password at all. The user's choice.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub auth: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub listen: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<Tls>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    /// Engine parameters, values as written in KDL.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<(String, String)>,
    #[serde(default)]
    pub update: Update,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub backups: Vec<Backup>,
}

fn yes() -> bool {
    true
}
fn is_true(b: &bool) -> bool {
    *b
}

impl DbSettings {
    pub fn new(engine: Engine) -> Self {
        Self {
            engine,
            version: None,
            file: None,
            image: None,
            build: None,
            extensions: Vec::new(),
            custom_extensions: Vec::new(),
            port: None,
            data: None,
            memory: None,
            databases: Vec::new(),
            password_env: None,
            auth: true,
            listen: Vec::new(),
            tls: None,
            allow: Vec::new(),
            settings: Vec::new(),
            update: Update::default(),
            backups: Vec::new(),
        }
    }

    pub fn version_req(&self) -> Result<VersionReq, String> {
        VersionReq::parse(self.engine, self.version.as_deref())
    }

    /// `postgres 18`, as `engine` writes it.
    pub fn engine_text(&self) -> String {
        match &self.version {
            Some(v) => format!("{} {v}", self.engine),
            None => self.engine.to_string(),
        }
    }

    /// The update mode in effect.
    pub fn update_mode(&self) -> UpdateMode {
        if let Some(m) = self.update.mode {
            return m;
        }
        let floats = self.version_req().is_ok_and(|v| v.floats());
        if floats && self.image.is_none() && self.build.is_none() {
            UpdateMode::Auto
        } else {
            UpdateMode::Notify
        }
    }

    /// Whether it listens on more than loopback.
    pub fn listens_outside(&self) -> bool {
        self.listen.iter().any(|a| !is_loopback(a))
    }

    /// What is wrong, as `check` reports it. `name` is the entity's.
    pub fn problems(&self, name: &str) -> Vec<String> {
        let e = self.engine;
        let mut out = Vec::new();
        if let Err(err) = self.version_req() {
            out.push(format!("engine: {err}"));
        }
        if e == Engine::Sqlite {
            if self.file.is_none() {
                out.push(format!(
                    "database \"{name}\" needs its file: file \"data/{name}.db\""
                ));
            }
            for (set, key) in [
                (self.port.is_some(), "port"),
                (!self.listen.is_empty(), "listen"),
                (self.tls.is_some(), "tls"),
                (self.memory.is_some(), "memory"),
                (!self.allow.is_empty(), "allow"),
                (self.data.is_some(), "data"),
                (!self.databases.is_empty(), "databases"),
                (self.password_env.is_some(), "password-env"),
                (!self.settings.is_empty(), "settings"),
            ] {
                if set {
                    out.push(format!(
                        "{key}: sqlite is a file, not a server; it has no '{key}'"
                    ));
                }
            }
            if self.image.is_some() {
                out.push("image: sqlite is a file; pm3 needs only its sqlite3 tool".into());
            }
        } else if self.file.is_some() {
            out.push(format!(
                "file: only sqlite has a file; {e} keeps its data in 'data'"
            ));
        }
        if e != Engine::Postgres
            && (!self.extensions.is_empty() || !self.custom_extensions.is_empty())
        {
            out.push(format!("extensions: only postgres has extensions, not {e}"));
        }
        if !self.allow.is_empty() && matches!(e, Engine::Valkey | Engine::Mongodb) {
            out.push(format!(
                "allow: {e} has no filter by address; it listens on loopback, or on 'listen' for everyone who reaches it"
            ));
        }
        if self.listen.is_empty() {
            if self.tls.is_some() {
                out.push(
                    "tls: the database listens on loopback only; tls goes with 'listen'".into(),
                );
            }
            if !self.allow.is_empty() {
                out.push(
                    "allow: the database listens on loopback only; allow goes with 'listen'".into(),
                );
            }
        }
        for a in &self.listen {
            if a.parse::<std::net::IpAddr>().is_err() {
                out.push(format!(
                    "listen: '{a}' is not an IP address (\"0.0.0.0\", \"::\", \"10.0.0.5\")"
                ));
            }
        }
        for a in &self.allow {
            if !valid_cidr(a) {
                out.push(format!(
                    "allow: '{a}' is not an address or a network (\"10.0.0.0/8\", \"203.0.113.7\")"
                ));
            }
        }
        let forbidden = e.forbidden_settings();
        for (key, _) in &self.settings {
            let lower = key.to_ascii_lowercase();
            let under = |f: &&str| {
                let f = f.to_ascii_lowercase();
                lower == f || lower.starts_with(&format!("{f}."))
            };
            if forbidden.iter().any(under) {
                let why = match lower.as_str() {
                    k if k.contains("bind")
                        || k.contains("listen")
                        || k == "port"
                        || k.contains("port") =>
                    {
                        "the address and port are 'listen' and 'port'"
                    }
                    k if k.contains("auth")
                        || k.contains("pass")
                        || k.contains("grant")
                        || k == "protected-mode" =>
                    {
                        "authentication is 'auth' (auth #false for none)"
                    }
                    k if k.contains("ssl") || k.contains("tls") || k.contains("secure") => {
                        "TLS is 'tls'"
                    }
                    k if k.contains("log") => "pm3 keeps the engine's log in pm3 logs",
                    k if k.contains("preload")
                        || k.contains("extension")
                        || k.contains("library") =>
                    {
                        "extensions are 'extensions' and 'extension'"
                    }
                    _ => "pm3 sets it itself",
                };
                out.push(format!("settings: '{key}' is not set here: {why}"));
            }
        }
        for d in &self.databases {
            if !valid_identifier(d) {
                out.push(format!(
                    "databases: '{d}' is not a database name (letters, digits and _, starting with a letter)"
                ));
            }
        }
        if let Some(env) = &self.password_env
            && !valid_env_name(env)
        {
            out.push(format!("password-env: '{env}' is not a variable name"));
        }
        if !self.auth && self.password_env.is_some() {
            out.push("password-env: auth #false means no password; keep one of the two".into());
        }
        if let Some(Image { source, sha256 }) = &self.image {
            if source.starts_with("https://") || source.starts_with("http://") {
                if sha256.as_deref().is_none_or(|s| !valid_sha256(s)) {
                    out.push("image: an image by URL needs sha256=\"…\" (64 hex digits)".into());
                }
                if source.starts_with("http://") {
                    out.push("image: download over https://".into());
                }
            } else if !source.starts_with('/') {
                out.push(format!(
                    "image: '{source}' is neither an https:// archive nor an absolute directory"
                ));
            }
        }
        if let Some(b) = &self.build {
            if self.image.is_some() {
                out.push(
                    "build: either image (a build you have) or build (pm3 builds it), not both"
                        .into(),
                );
            }
            if e == Engine::Mongodb {
                out.push("build: mongodb is not built from source (bazel, clang and 8+ GB of memory); use image".into());
            }
            if e == Engine::Sqlite {
                out.push("build: sqlite needs no build".into());
            }
            if b.source.starts_with("git+") {
                if b.commit
                    .as_deref()
                    .is_none_or(|c| c.len() < 7 || !c.bytes().all(|x| x.is_ascii_hexdigit()))
                {
                    out.push("build: a git source needs commit=\"…\" (the exact commit), so the build can be repeated and checked".into());
                }
            } else if b.sha256.as_deref().is_none_or(|s| !valid_sha256(s)) {
                out.push("build: the source archive needs sha256=\"…\" (64 hex digits)".into());
            }
            if !b.cmake_options.is_empty() && matches!(e, Engine::Postgres | Engine::Valkey) {
                out.push(format!("build: {e} is not built with cmake; use configure"));
            }
            if !b.configure.is_empty() && matches!(e, Engine::Mysql | Engine::Mariadb) {
                out.push(format!("build: {e} is built with cmake; use cmake-options"));
            }
            if b.jobs == Some(0) {
                out.push("build: jobs must be at least 1".into());
            }
        }
        if (self.image.is_some() || self.build.is_some())
            && self.update.mode == Some(UpdateMode::Auto)
        {
            out.push("update: mode \"auto\" cannot update a build of your own; use \"notify\" or \"off\"".into());
        }
        if self.update.mode == Some(UpdateMode::Auto)
            && matches!(
                self.version_req(),
                Ok(VersionReq::Exact(_) | VersionReq::Pre(_))
            )
        {
            out.push(format!(
                "update: mode \"auto\" with an exact version; write engine \"{} {}\" to follow its updates, or mode \"notify\"",
                e,
                major_of(e, self.version.as_deref().unwrap_or_default())
            ));
        }
        if let Err(err) = crate::cron::Cron::parse(&self.update.schedule) {
            out.push(format!("update: schedule: {err}"));
        }
        let mut unnamed = 0;
        let mut names = std::collections::HashSet::new();
        for b in &self.backups {
            let label = b.label();
            match &b.name {
                None => unnamed += 1,
                Some(n) => {
                    if crate::config::validate_proc_name(n).is_err() {
                        out.push(format!(
                            "{label}: '{n}' is not a name (letters, digits, '.', '_', '-')"
                        ));
                    }
                    if !names.insert(n.clone()) {
                        out.push(format!("{label}: two backup blocks named \"{n}\""));
                    }
                }
            }
            if let Err(err) = crate::cron::Cron::parse(&b.schedule) {
                out.push(format!("{label}: schedule: {err}"));
            }
            if let Some(v) = &b.verify
                && let Err(err) = crate::cron::Cron::parse(v)
            {
                out.push(format!("{label}: verify: {err}"));
            }
            if let Some(f) = &b.format {
                if b.run.is_some() {
                    out.push(format!("{label}: run replaces format; keep one"));
                } else if !e.backup_formats().contains(&f.as_str()) {
                    out.push(format!(
                        "{label}: {e} has no backup format \"{f}\"; it has: {}",
                        e.backup_formats().join(", ")
                    ));
                }
            }
            if b.jobs.is_some() && b.format.as_deref() != Some("directory") {
                out.push(format!("{label}: jobs is for format \"directory\""));
            }
            if b.restore.is_some() && b.run.is_none() {
                out.push(format!(
                    "{label}: restore goes with run (your own backup command)"
                ));
            }
            if let Keep::Count { n: 0 } = b.keep {
                out.push(format!("{label}: keep must be at least 1"));
            }
            if b.keep_local == Some(0) {
                out.push(format!("{label}: keep-local must be at least 1"));
            }
            if b.keep_local.is_some() && b.to.iter().all(|t| t.kind() == "local") {
                out.push(format!(
                    "{label}: keep-local needs a remote 'to' that keeps the rest"
                ));
            }
            if let Some(env) = &b.encrypt_env
                && !valid_env_name(env)
            {
                out.push(format!(
                    "{label}: encrypt-env: '{env}' is not a variable name"
                ));
            }
            for t in &b.to {
                if t.url.is_empty() {
                    out.push(format!("{label}: to needs an address"));
                }
                if t.kind() == "s3" && t.url.trim_start_matches("s3://").is_empty() {
                    out.push(format!("{label}: to \"s3://BUCKET/prefix\" needs a bucket"));
                }
                if t.kind() == "dsync" && !t.props.contains_key("token-env") {
                    out.push(format!("{label}: to \"{}\" needs token-env=\"…\"", t.url));
                }
                if let Some(k) = t.props.get("keep")
                    && k.parse::<u32>().map_or(true, |n| n == 0)
                {
                    out.push(format!("{label}: to keep= must be a number of copies"));
                }
            }
        }
        if unnamed > 1 {
            out.push(
                "backup: two blocks without a name; name the others: backup \"hourly\" { ... }"
                    .into(),
            );
        }
        out
    }

    /// Mild warnings: shown by `check` and the plan, never an error.
    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.engine == Engine::Mongodb && !self.auth && !self.listens_outside() {
            out.push(
                "auth #false: mongod runs without access control; every local user and process may read and change every database".into(),
            );
        }
        if self.listens_outside() {
            let addr = self.listen.join(", ");
            if self.tls.is_none() {
                out.push(format!("listens on {addr} without tls"));
            }
            if !self.auth {
                out.push(format!(
                    "listens on {addr} without a password (auth #false)"
                ));
            }
        }
        for b in &self.backups {
            if b.to.iter().any(|t| t.kind() != "local")
                && b.compress.is_none()
                && b.format_of(self.engine) == "sql"
            {
                out.push(format!(
                    "{}: compress \"none\" lets dsync send only the changed parts of a SQL dump",
                    b.label()
                ));
            }
        }
        out
    }

    /// The settings in file order, as the saved state writes them.
    pub fn lines(&self) -> Vec<(&'static str, String)> {
        use crate::kdl_config::{path_str, quote};
        let opt = |v: Option<String>| v.unwrap_or_else(|| "#null".into());
        let list = |v: &[String]| {
            if v.is_empty() {
                "#null".to_string()
            } else {
                v.iter().map(|s| quote(s)).collect::<Vec<_>>().join(" ")
            }
        };
        let mut out = vec![("engine", quote(&self.engine_text()))];
        out.push(("file", opt(self.file.as_ref().map(|p| path_str(p)))));
        out.push((
            "image",
            opt(self.image.as_ref().map(|i| match &i.sha256 {
                Some(s) => format!("{} sha256={}", quote(&i.source), quote(s)),
                None => quote(&i.source),
            })),
        ));
        out.push(("build", opt(self.build.as_ref().map(build_value))));
        out.push(("extensions", list(&self.extensions)));
        for x in &self.custom_extensions {
            let mut v = quote(&x.name);
            if let Some(f) = &x.from {
                v.push_str(&format!(" from={}", quote(f)));
            }
            if let Some(s) = &x.sha256 {
                v.push_str(&format!(" sha256={}", quote(s)));
            }
            if x.preload {
                v.push_str(" preload=#true");
            }
            if x.build {
                v.push_str(" build=#true");
            }
            out.push(("extension", v));
        }
        out.push(("port", opt(self.port.map(|p| p.to_string()))));
        out.push(("data", opt(self.data.as_ref().map(|p| path_str(p)))));
        out.push(("memory", opt(self.memory.map(|m| quote(&format_size(m))))));
        out.push(("databases", list(&self.databases)));
        out.push((
            "password-env",
            opt(self.password_env.as_ref().map(|s| quote(s))),
        ));
        out.push(("auth", if self.auth { "#true" } else { "#false" }.into()));
        out.push(("listen", list(&self.listen)));
        out.push((
            "tls",
            opt(self.tls.as_ref().map(|t| match t {
                Tls::SelfSigned => quote("self-signed"),
                Tls::Files { cert, key } => {
                    format!("{{ cert {}; key {} }}", path_str(cert), path_str(key))
                }
            })),
        ));
        out.push(("allow", list(&self.allow)));
        out.push((
            "settings",
            if self.settings.is_empty() {
                "#null".into()
            } else {
                format!(
                    "{{ {} }}",
                    self.settings
                        .iter()
                        .map(|(k, v)| format!("{} {v}", setting_key(k)))
                        .collect::<Vec<_>>()
                        .join("; ")
                )
            },
        ));
        let mut update = vec![format!("schedule {}", quote(&self.update.schedule))];
        if let Some(m) = self.update.mode {
            update.push(format!("mode {}", quote(m.as_str())));
        }
        if !self.update.backup {
            update.push("backup #false".into());
        }
        out.push(("update", format!("{{ {} }}", update.join("; "))));
        for b in &self.backups {
            out.push(("backup", backup_value(b)));
        }
        out
    }
}

/// A `settings` key as KDL writes it: bare when it can be.
fn setting_key(k: &str) -> String {
    if !k.is_empty()
        && k.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && !k.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.')
    {
        k.to_string()
    } else {
        crate::kdl_config::quote(k)
    }
}

fn build_value(b: &Build) -> String {
    use crate::kdl_config::{path_str, quote};
    let mut src = format!("source {}", quote(&b.source));
    if let Some(s) = &b.sha256 {
        src.push_str(&format!(" sha256={}", quote(s)));
    }
    if let Some(r) = &b.git_ref {
        src.push_str(&format!(" ref={}", quote(r)));
    }
    if let Some(c) = &b.commit {
        src.push_str(&format!(" commit={}", quote(c)));
    }
    let mut parts = vec![src];
    for p in &b.patches {
        parts.push(format!("patch {}", path_str(p)));
    }
    if !b.configure.is_empty() {
        parts.push(format!(
            "configure {}",
            b.configure
                .iter()
                .map(|s| quote(s))
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    if !b.cmake_options.is_empty() {
        parts.push(format!(
            "cmake-options {}",
            b.cmake_options
                .iter()
                .map(|s| quote(s))
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    for (k, v) in &b.env {
        parts.push(format!("env {} {}", quote(k), quote(v)));
    }
    if let Some(j) = b.jobs {
        parts.push(format!("jobs {j}"));
    }
    format!("{{ {} }}", parts.join("; "))
}

fn backup_value(b: &Backup) -> String {
    use crate::kdl_config::quote;
    let mut parts = vec![format!("schedule {}", quote(&b.schedule))];
    if let Some(t) = &b.timezone {
        parts.push(format!("timezone {}", quote(t)));
    }
    if let Some(f) = &b.format {
        parts.push(format!("format {}", quote(f)));
    }
    if let Some(c) = b.compress {
        parts.push(format!("compress {}", quote(&c.text())));
    }
    match b.keep {
        Keep::Count { n: 7 } => {}
        Keep::Count { n } => parts.push(format!("keep {n}")),
        Keep::Calendar {
            daily,
            weekly,
            monthly,
        } => parts.push(format!(
            "keep {{ daily {daily}; weekly {weekly}; monthly {monthly} }}"
        )),
    }
    if let Some(k) = b.keep_local {
        parts.push(format!("keep-local {k}"));
    }
    for t in &b.to {
        let mut v = format!("to {}", quote(&t.url));
        for (k, val) in &t.props {
            v.push_str(&format!(" {k}={}", quote(val)));
        }
        parts.push(v);
    }
    for (key, v) in [
        ("encrypt-env", &b.encrypt_env),
        ("verify", &b.verify),
        ("run", &b.run),
        ("restore", &b.restore),
        ("before", &b.before),
        ("after", &b.after),
    ] {
        if let Some(v) = v {
            parts.push(format!("{key} {}", quote(v)));
        }
    }
    if let Some(ms) = b.timeout_ms {
        parts.push(format!("timeout {}", quote(&format_duration_ms(ms))));
    }
    if let Some(j) = b.jobs {
        parts.push(format!("jobs {j}"));
    }
    let head = match &b.name {
        Some(n) => format!("{} ", quote(n)),
        None => String::new(),
    };
    format!("{head}{{ {} }}", parts.join("; "))
}

pub fn valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn valid_env_name(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A database or role name pm3 can write in SQL without quoting.
pub fn valid_identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 63
        && s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A name for SQL made from a project or entity name: `-` and `.` become `_`.
pub fn identifier_of(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if !s.starts_with(|c: char| c.is_ascii_alphabetic()) {
        s.insert(0, 'd');
    }
    s.truncate(63);
    s
}

pub fn is_loopback(addr: &str) -> bool {
    addr.parse::<std::net::IpAddr>()
        .is_ok_and(|a| a.is_loopback())
        || addr == "localhost"
}

pub fn valid_cidr(s: &str) -> bool {
    let (addr, bits) = match s.split_once('/') {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    let Ok(ip) = addr.parse::<std::net::IpAddr>() else {
        return false;
    };
    match bits {
        None => true,
        Some(b) => b
            .parse::<u8>()
            .is_ok_and(|n| n <= if ip.is_ipv4() { 32 } else { 128 }),
    }
}

/// The variables a process with `uses` gets from one database.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Connection {
    pub engine: Option<Engine>,
    pub host: String,
    pub port: Option<u16>,
    pub user: String,
    pub password: Option<String>,
    pub database: String,
    /// SQLite: the file.
    pub file: Option<PathBuf>,
}

/// Percent-encodes a user name or password for a URL.
pub fn url_part(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl Connection {
    /// The main URL: `postgres://...`, `mysql://...`, `redis://...`, ...
    pub fn url(&self, reveal: bool) -> String {
        let pass = match (&self.password, reveal) {
            (Some(p), true) => format!(":{}", url_part(p)),
            (Some(_), false) => ":****".to_string(),
            (None, _) => String::new(),
        };
        let user = url_part(&self.user);
        let auth = if self.user.is_empty() && self.password.is_none() {
            String::new()
        } else {
            format!("{user}{pass}@")
        };
        let port = self.port.unwrap_or(0);
        match self.engine {
            Some(Engine::Postgres) => {
                format!("postgresql://{auth}{}:{port}/{}", self.host, self.database)
            }
            Some(Engine::Mysql | Engine::Mariadb) => {
                format!("mysql://{auth}{}:{port}/{}", self.host, self.database)
            }
            Some(Engine::Valkey) => {
                let auth = if self.password.is_some() {
                    format!("{user}{pass}@")
                } else {
                    String::new()
                };
                format!("redis://{auth}{}:{port}/0", self.host)
            }
            // One member of its own replica set: drivers talk to it
            // directly, from here or from outside.
            Some(Engine::Mongodb) if auth.is_empty() => format!(
                "mongodb://{}:{port}/{}?directConnection=true",
                self.host, self.database
            ),
            Some(Engine::Mongodb) => format!(
                "mongodb://{auth}{}:{port}/{}?authSource={}&directConnection=true",
                self.host, self.database, self.database
            ),
            Some(Engine::Sqlite) => format!(
                "file:{}",
                self.file
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            ),
            None => String::new(),
        }
    }

    /// Every variable, the main one named `main` (or the engine's default).
    pub fn vars(&self, main: Option<&str>) -> Vec<(String, String)> {
        let url = self.url(true);
        let port = self.port.map(|p| p.to_string()).unwrap_or_default();
        let pass = self.password.clone().unwrap_or_default();
        let mut v: Vec<(String, String)> = Vec::new();
        let mut push = |k: &str, val: String| v.push((k.to_string(), val));
        match self.engine {
            Some(Engine::Postgres) => {
                push(main.unwrap_or("DATABASE_URL"), url);
                push("PGHOST", self.host.clone());
                push("PGPORT", port);
                push("PGUSER", self.user.clone());
                if self.password.is_some() {
                    push("PGPASSWORD", pass);
                }
                push("PGDATABASE", self.database.clone());
            }
            Some(Engine::Mysql | Engine::Mariadb) => {
                push(main.unwrap_or("DATABASE_URL"), url);
                push("MYSQL_HOST", self.host.clone());
                push("MYSQL_PORT", port);
                push("MYSQL_USER", self.user.clone());
                if self.password.is_some() {
                    push("MYSQL_PASSWORD", pass);
                }
                push("MYSQL_DATABASE", self.database.clone());
            }
            Some(Engine::Valkey) => {
                push(main.unwrap_or("REDIS_URL"), url.clone());
                if main.is_none() {
                    push("VALKEY_URL", url);
                }
            }
            Some(Engine::Mongodb) => {
                push(main.unwrap_or("MONGODB_URI"), url.clone());
                if main.is_none() {
                    push("DATABASE_URL", url);
                }
            }
            Some(Engine::Sqlite) => {
                push(main.unwrap_or("DATABASE_URL"), url);
                push(
                    "SQLITE_PATH",
                    self.file
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                );
            }
            None => {}
        }
        v
    }
}

/// The names of the variables `uses` of `engine` gives (values are never shown).
pub fn var_names(engine: Engine, main: Option<&str>) -> Vec<String> {
    let c = Connection {
        engine: Some(engine),
        password: Some(String::new()),
        ..Default::default()
    };
    c.vars(main).into_iter().map(|(k, _)| k).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_read_as_major_exact_or_pre() {
        use VersionReq::*;
        let p = |e, t| VersionReq::parse(e, t);
        assert_eq!(p(Engine::Postgres, None), Ok(Default));
        assert_eq!(p(Engine::Postgres, Some("18")), Ok(Major("18".into())));
        assert_eq!(p(Engine::Postgres, Some("18.1")), Ok(Exact("18.1".into())));
        assert_eq!(
            p(Engine::Postgres, Some("19beta2")),
            Ok(Pre("19beta2".into()))
        );
        assert_eq!(p(Engine::Mysql, Some("8.4")), Ok(Major("8.4".into())));
        assert_eq!(p(Engine::Mysql, Some("8.4.6")), Ok(Exact("8.4.6".into())));
        assert!(
            p(Engine::Mysql, Some("8"))
                .unwrap_err()
                .contains("8.0 or 8.4")
        );
        assert_eq!(
            p(Engine::Valkey, Some("9.1.0-rc1")),
            Ok(Pre("9.1.0-rc1".into()))
        );
        assert!(p(Engine::Postgres, Some("eighteen")).is_err());
        assert!(p(Engine::Postgres, Some("18..1")).is_err());
        assert_eq!(major_of(Engine::Postgres, "18.1"), "18");
        assert_eq!(major_of(Engine::Postgres, "19beta2"), "19");
        assert_eq!(major_of(Engine::Mysql, "8.4.6"), "8.4");
        assert!(compare_versions("18.10", "18.9").is_gt());
        assert!(compare_versions("19", "19beta2").is_gt());
        assert!(compare_versions("9.0.1", "9.0.1").is_eq());
        assert!(is_prerelease("19rc1") && !is_prerelease("18.1"));
        assert_eq!(p(Engine::Mongodb, Some("8")), Ok(Major("8.0".into())));
        assert_eq!(p(Engine::Mongodb, Some("8.2")), Ok(Major("8.2".into())));
        assert_eq!(
            p(Engine::Mongodb, Some("8.0.40")),
            Ok(Exact("8.0.40".into()))
        );
        assert_eq!(major_of(Engine::Mongodb, "9.0.9"), "9.0");
    }

    #[test]
    fn strict_problems_and_mild_warnings() {
        let mut db = DbSettings::new(Engine::Postgres);
        assert!(db.problems("db").is_empty());
        // Outside without tls and without a password: allowed, a warning only.
        db.listen = vec!["0.0.0.0".into()];
        db.auth = false;
        assert!(db.problems("db").is_empty(), "{:?}", db.problems("db"));
        assert_eq!(db.warnings().len(), 2);
        db.settings = vec![("listen_addresses".into(), "\"*\"".into())];
        db.extensions = vec!["pgvector".into()];
        db.image = Some(Image {
            source: "https://x/pg.tar.gz".into(),
            sha256: None,
        });
        db.build = Some(Build {
            source: "git+https://x/pg".into(),
            git_ref: Some("main".into()),
            ..Build::default()
        });
        let p = db.problems("db").join("\n");
        for want in [
            "settings: 'listen_addresses'",
            "image: an image by URL needs sha256",
            "either image",
            "needs commit=",
        ] {
            assert!(p.contains(want), "{want}: {p}");
        }
        let mut v = DbSettings::new(Engine::Valkey);
        v.allow = vec!["10.0.0.0/8".into()];
        v.extensions = vec!["x".into()];
        let p = v.problems("cache").join("\n");
        assert!(
            p.contains("no filter by address") && p.contains("only postgres"),
            "{p}"
        );
        let mut m = DbSettings::new(Engine::Mongodb);
        m.allow = vec!["10.0.0.0/8".into()];
        m.listen = vec!["0.0.0.0".into()];
        m.settings = vec![
            ("net.tls.mode".into(), "\"requireTLS\"".into()),
            ("replication.replSetName".into(), "\"x\"".into()),
            ("net.maxIncomingConnections".into(), "100".into()),
        ];
        let p = m.problems("docs").join("\n");
        assert!(p.contains("mongodb has no filter by address"), "{p}");
        assert!(
            p.contains("'net.tls.mode'") && p.contains("'replication.replSetName'"),
            "{p}"
        );
        assert!(!p.contains("maxIncomingConnections"), "{p}");
        let mut m = DbSettings::new(Engine::Mongodb);
        m.auth = false;
        assert!(m.problems("docs").is_empty());
        assert!(m.warnings()[0].contains("without access control"));
        let mut s = DbSettings::new(Engine::Sqlite);
        s.port = Some(1);
        let p = s.problems("local").join("\n");
        assert!(
            p.contains("needs its file") && p.contains("no 'port'"),
            "{p}"
        );
        let mut b = DbSettings::new(Engine::Postgres);
        b.backups = vec![
            Backup::new("0 3 * * *".into()),
            Backup::new("0 4 * * *".into()),
        ];
        b.backups[0].format = Some("rdb".into());
        let p = b.problems("db").join("\n");
        assert!(
            p.contains("two blocks without a name") && p.contains("no backup format \"rdb\""),
            "{p}"
        );
    }

    #[test]
    fn connections_make_urls_and_variables() {
        let c = Connection {
            engine: Some(Engine::Postgres),
            host: "127.0.0.1".into(),
            port: Some(5432),
            user: "shop".into(),
            password: Some("p@ss/w".into()),
            database: "shop".into(),
            file: None,
        };
        assert_eq!(
            c.url(true),
            "postgresql://shop:p%40ss%2Fw@127.0.0.1:5432/shop"
        );
        assert_eq!(c.url(false), "postgresql://shop:****@127.0.0.1:5432/shop");
        let vars = c.vars(Some("ANALYTICS_URL"));
        assert_eq!(vars[0].0, "ANALYTICS_URL");
        assert!(vars.iter().any(|(k, v)| k == "PGPASSWORD" && v == "p@ss/w"));
        assert_eq!(var_names(Engine::Valkey, None), ["REDIS_URL", "VALKEY_URL"]);
        let m = Connection {
            engine: Some(Engine::Mongodb),
            port: Some(27017),
            ..c.clone()
        };
        assert_eq!(
            m.url(false),
            "mongodb://shop:****@127.0.0.1:27017/shop?authSource=shop&directConnection=true"
        );
        assert_eq!(
            var_names(Engine::Mongodb, None),
            ["MONGODB_URI", "DATABASE_URL"]
        );
        assert_eq!(identifier_of("web-shop"), "web_shop");
        assert_eq!(identifier_of("1x"), "d1x");
        assert!(Compress::parse("zstd:6").is_ok() && Compress::parse("zstd:20").is_err());
        assert!(valid_cidr("10.0.0.0/8") && !valid_cidr("10.0.0.0/33") && !valid_cidr("x"));
    }
}
