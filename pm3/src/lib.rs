mod models;
mod tcp_connector;
mod ui;
mod utils;

use crate::tcp_connector::Result;
use crate::tcp_connector::{
    apply, batch, check, describe, export, import, init, logs, metrics, monitor, project, schema,
    start, status,
};
use clap::{Args, CommandFactory, Parser, Subcommand};
use pm3_common::protocol::{Command, ErrorReport};
use std::path::PathBuf;
use std::time::Duration;

/// `0.8.0 (backups)`: the version and the cargo features of this build.
pub const VERSION_LINE: &str = if cfg!(feature = "backups") {
    concat!(env!("CARGO_PKG_VERSION"), " (backups)")
} else {
    env!("CARGO_PKG_VERSION")
};

/// pm3: a small process manager. Each account has its own daemon; this CLI
/// talks to it over an encrypted loopback channel.
#[derive(Parser)]
#[command(
    name = "pm3",
    bin_name = "pm3",
    version = VERSION_LINE,
    about,
    propagate_version = true
)]
pub struct Cli {
    /// Print machine-readable JSON instead of tables and text
    #[arg(long, global = true)]
    json: bool,
    /// No colours (also: NO_COLOR=1, or when output is not a terminal)
    #[arg(long, global = true)]
    no_color: bool,
    /// Wait this long for the daemon's answer (e.g. 30s, 2m; default 10s, 2m for stops)
    #[arg(long, global = true, value_name = "DURATION", value_parser = parse_duration)]
    timeout: Option<Duration>,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Check that the daemon answers
    Ping,
    /// Start a program, script or binary and keep it running
    Start(StartArgs),
    /// Stop processes (SIGTERM, then SIGKILL after kill-timeout)
    Stop(TargetArgs),
    /// Restart processes; also starts stopped or errored ones
    Restart(TargetArgs),
    /// Restart one instance at a time, each after the one before is ready
    Reload(TargetArgs),
    /// Run a cluster with this many instances: 6, +2 or -1
    Scale(ScaleArgs),
    /// Stop processes and forget them (logs stay on disk)
    #[command(aliases = ["remove", "rm"])]
    Delete(DeleteArgs),
    /// Show every project, process, job and cluster
    #[command(aliases = ["ls", "status"])]
    List(ListArgs),
    /// Show past and live output
    Logs(LogsArgs),
    /// Show the CPU/RAM history of one process or of the server
    Metrics(MetricsArgs),
    /// Show status, definition, environment names and log files of one process
    #[command(alias = "show")]
    Describe(DescribeArgs),
    /// Empty the log files of processes
    #[command(alias = "clear")]
    Flush(TargetArgs),
    /// Count restarts from zero again (the processes are not touched)
    Reset(TargetArgs),
    /// Save every process definition to ~/.pm3/configs (one KDL file each)
    #[command(alias = "dump")]
    Save,
    /// Replace the running set with the saved definitions
    #[command(alias = "resurrect")]
    Revive,
    /// Write infra.pm3.kdl step by step: what to run, restarts, limits, schedule
    Init(InitArgs),
    /// Bring a project up as infra.pm3.kdl says: show the plan, then carry it out
    #[command(alias = "apply")]
    Up(ApplyArgs),
    /// Stop a project (dependents first); --delete also forgets it
    Down(DownArgs),
    /// Jobs: run one now, see its runs, or stop the current run
    #[command(subcommand)]
    Job(JobCommand),
    /// Databases: the address, a shell, a new password
    #[command(subcommand)]
    Db(DbCommand),
    /// Database engine builds: list, remove unused, reinstall changed
    #[command(subcommand)]
    Engines(EnginesCommand),
    /// Alerts: send a test message to every channel of ~/.pm3/pm3.kdl
    #[command(subcommand)]
    Notify(NotifyCommand),
    /// Write infra.pm3.kdl from the processes pm3 has now
    Export(ExportArgs),
    /// Check the saved definitions (or an infra.pm3.kdl) without the daemon
    Check(CheckArgs),
    /// What infra.pm3.kdl and pm3.kdl take: every node, value and default (--json for tools)
    Schema,
    /// One node of the files explained: pm3 explain database.backup.to
    Explain(ExplainArgs),
    /// Move processes from PM2 to pm3, one at a time
    Import(ImportArgs),
    /// Live dashboard: processes, CPU/RAM charts and logs
    #[command(alias = "monitor")]
    Monit,
    /// Print a shell completion script (bash, zsh, fish, powershell, elvish)
    Completions(CompletionsArgs),
    /// Install the latest release (or TAG), checked against its SHA-256 sums
    Update(UpdateArgs),
    /// Put an unpacked release in place (run as root by pm3 update)
    #[command(hide = true)]
    SelfInstall(SelfInstallArgs),
}

#[derive(Args, Debug)]
pub struct StartArgs {
    /// Program, script (.js, .py, .sh, ...) or binary (looked up in PATH),
    /// then its arguments. pm3's own options may come anywhere before `--`;
    /// other flags and everything after `--` go to the program
    /// (`pm3 start app.js --name api -- --port 3000`)
    #[arg(
        value_name = "PROGRAM [ARGS]",
        required = true,
        num_args = 1..,
        trailing_var_arg = true,
        allow_hyphen_values = true
    )]
    command: Vec<String>,
    /// Run the script with this interpreter (e.g. python3, /usr/bin/node)
    #[arg(long, value_name = "PROGRAM")]
    interpreter: Option<String>,
    /// Process name (default: the file name)
    #[arg(long, short)]
    name: Option<String>,
    /// Rotate each log file at this size (whole MiB, 1 to 65535; default 10)
    #[arg(long, short, value_name = "MB", value_parser = clap::value_parser!(u16).range(1..))]
    max_size: Option<u16>,
    /// Set a variable in the process's .env file, its whole environment (repeatable)
    #[arg(long = "env", short = 'e', value_name = "KEY=VALUE", value_parser = parse_env)]
    env: Vec<(String, String)>,
    /// Add the variables of a KEY=value file to the process's .env
    #[arg(long, value_name = "FILE")]
    env_file: Option<PathBuf>,
    /// Working directory for the process (default: the current one)
    #[arg(long, value_name = "DIR")]
    cwd: Option<PathBuf>,
    /// Do not restart the program when it exits on its own
    #[arg(long)]
    no_autorestart: bool,
    /// Give up after this many quick crashes in a row (default 15)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(0..=pm3_common::config::MAX_RESTARTS_LIMIT as i64))]
    max_restarts: Option<u32>,
    /// Wait this long before each automatic restart (e.g. 5s; default 0)
    #[arg(long, value_name = "DURATION", value_parser = parse_duration)]
    restart_delay: Option<Duration>,
    /// Exit codes that mean "done": not restarted, shown as stopped (e.g. 0 2)
    #[arg(long, value_name = "CODE", num_args = 1.., value_delimiter = ',', value_parser = clap::value_parser!(i32).range(0..=255))]
    stop_exit_codes: Vec<i32>,
    /// Restart when the whole process tree stays above this memory (e.g. 500M, 1G)
    #[arg(long, value_name = "SIZE", value_parser = parse_size)]
    max_memory: Option<u64>,
    /// Restart on this schedule, server time ("0 3 * * *": every night at 3:00)
    #[arg(long, value_name = "SCHEDULE", value_parser = parse_cron)]
    cron: Option<String>,
    /// Start every line in the log files with the local time
    #[arg(long)]
    log_timestamps: bool,
    /// Keep stdout.log and stderr.log in this directory instead of ~/.pm3/processes/NAME
    #[arg(long, value_name = "DIR")]
    log_dir: Option<PathBuf>,
    /// How long stop waits after SIGTERM before SIGKILL (e.g. 10s, 500ms; default 5s)
    #[arg(long, value_name = "DURATION", value_parser = parse_duration)]
    kill_timeout: Option<Duration>,
    /// Run this many copies as a cluster (instance k gets PM3_INSTANCE=k)
    #[arg(long, short = 'i', value_name = "N", value_parser = clap::value_parser!(u32).range(1..=pm3_common::config::MAX_INSTANCES as i64))]
    instances: Option<u32>,
    /// The port it listens on; instance k of a cluster gets PORT = port + k
    #[arg(long, short = 'p', value_name = "PORT", value_parser = clap::value_parser!(u16).range(1..))]
    port: Option<u16>,
    /// Return at once instead of watching the first second for a crash
    #[arg(long)]
    no_wait: bool,
}

#[derive(Args, Debug)]
pub struct TargetArgs {
    /// Names or ids, `@project`, `project/name`, `name:k` (one instance), or `all`
    targets: Vec<String>,
}

#[derive(Args, Debug)]
pub struct ListArgs {
    /// Only these: names, ids, `@project`
    pub targets: Vec<String>,
    /// One line per entity: clusters without their instances
    #[arg(long)]
    pub compact: bool,
    /// No tree: one line per copy, with its project
    #[arg(long, conflicts_with = "compact")]
    pub flat: bool,
    /// Only the projects, with their counts
    #[arg(long, conflicts_with_all = ["compact", "flat"])]
    pub projects: bool,
}

#[derive(Args, Debug)]
pub struct ScaleArgs {
    /// The cluster: name or id
    pub target: String,
    /// The number of instances: 6, +2 or -1
    #[arg(allow_hyphen_values = true)]
    pub count: String,
}

#[derive(Args, Debug)]
pub struct DownArgs {
    /// The project (default: the one of ./infra.pm3.kdl)
    pub project: Option<String>,
    /// Also forget its entities and the project (logs stay on disk)
    #[arg(long)]
    pub delete: bool,
    /// The project file, when the project is not named
    #[arg(long, short, value_name = "FILE", conflicts_with = "project")]
    pub file: Option<PathBuf>,
}

#[derive(Subcommand, Debug)]
pub enum JobCommand {
    /// Run the job now, outside its schedule
    Run(JobArgs),
    /// Show its last runs: when, how long, exit code
    #[command(alias = "runs")]
    History(JobArgs),
    /// Stop the run in progress
    Cancel(JobArgs),
}

#[derive(Subcommand, Debug)]
pub enum DbCommand {
    /// The address applications use (the password hidden; --reveal shows it)
    Url(DbUrlArgs),
    /// Open the engine's client (psql, valkey-cli, sqlite3) as the application
    Shell(DbArgs),
    /// A new password; the processes that use the database restart one at a time
    Rotate(DbArgs),
    /// Accept the changed files of the database's engine build
    Trust(DbArgs),
    /// Make a backup now (the first backup block, or --name)
    Backup(DbBackupArgs),
    /// The backups: when, how big, where they went
    Backups(DbArgs),
    /// Restore a backup (the newest, or ID): stops what uses the database meanwhile
    Restore(DbRestoreArgs),
    /// Data from another database (--from URL) or a dump file (--from-file)
    Import(DbImportArgs),
    /// A newer release of the engine's major version: show it, or install it --now
    Update(DbUpdateArgs),
    /// Move the data to another major version (--to 18); --finish drops the copy kept from before
    Upgrade(DbUpgradeArgs),
}

#[derive(Args, Debug)]
#[command(group(clap::ArgGroup::new("what").required(true).args(["to", "finish"])))]
pub struct DbUpgradeArgs {
    /// The database: name or id
    pub db: String,
    /// The major version: 18 (postgres, valkey), 8.4 (mysql), 11.8 (mariadb)
    #[arg(long)]
    pub to: Option<String>,
    /// Remove the data kept from before the last upgrade
    #[arg(long)]
    pub finish: bool,
    /// Go on without a backup (when the database has no backup block)
    #[arg(long, short = 'y')]
    pub yes: bool,
}

#[derive(Args, Debug)]
pub struct DbUpdateArgs {
    /// The database: name or id
    pub db: String,
    /// Install it now (a backup first, then a restart; back to the old build if it fails)
    #[arg(long)]
    pub now: bool,
}

#[derive(Args, Debug)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["from", "from_file"])))]
pub struct DbImportArgs {
    /// The database: name or id
    pub db: String,
    /// postgres://… or mysql://… to read with pm3's dump tool
    #[arg(long, value_name = "URL")]
    pub from: Option<String>,
    /// A dump: SQL, a pg_dump custom/tar file, a sqlite file, an .rdb (.gz/.zst too)
    #[arg(long, value_name = "FILE")]
    pub from_file: Option<PathBuf>,
    /// The database inside to import into (default: the first)
    #[arg(long)]
    pub database: Option<String>,
    /// Do not ask first
    #[arg(long, short)]
    pub yes: bool,
}

#[derive(Args, Debug)]
pub struct DbBackupArgs {
    /// The database: name or id
    pub db: String,
    /// The backup block: `hourly` for backup "hourly" { … }
    #[arg(long)]
    pub name: Option<String>,
}

#[derive(Args, Debug)]
pub struct DbRestoreArgs {
    /// The database: name or id
    pub db: String,
    /// The backup id from pm3 db backups, or latest
    pub id: Option<String>,
    /// Take the backup from one of its `to`: its URL, or s3, ssh, dsync, local
    #[arg(long, value_name = "TO")]
    pub from: Option<String>,
    /// Do not ask first
    #[arg(long, short)]
    pub yes: bool,
}

#[derive(Subcommand, Debug)]
pub enum NotifyCommand {
    /// Send a test message to every channel now and say how each went
    Test,
}

#[derive(Subcommand, Debug)]
pub enum EnginesCommand {
    /// The builds: size, which databases use them, where they came from
    #[command(alias = "list")]
    Ls,
    /// Remove the builds no database uses
    Gc,
    /// Install again the builds whose files changed (or the one named)
    Repair(EnginesRepairArgs),
}

#[derive(Args, Debug)]
pub struct EnginesRepairArgs {
    /// `postgres 18.7` or a build name from pm3 engines ls
    pub build: Vec<String>,
}

#[derive(Args, Debug)]
pub struct DbArgs {
    /// The database: name or id
    pub db: String,
}

#[derive(Args, Debug)]
pub struct DbUrlArgs {
    /// The database: name or id
    pub db: String,
    /// Show the password
    #[arg(long)]
    pub reveal: bool,
}

#[derive(Args, Debug)]
pub struct JobArgs {
    /// The job: name or id
    pub job: String,
}

#[derive(Args, Debug)]
pub struct DeleteArgs {
    /// Process names or ids, or `all`
    targets: Vec<String>,
    /// Do not ask before `delete all`
    #[arg(long, short)]
    yes: bool,
}

#[derive(Args, Debug)]
pub struct DescribeArgs {
    /// Process id or name
    pub program: String,
}

#[derive(Args, Debug)]
pub struct MetricsArgs {
    /// Process id or name (none with --server)
    #[arg(required_unless_present = "server", conflicts_with = "server")]
    pub program: Option<String>,
    /// How far back: seconds, or 15m, 1h, 30d, 1y (kept by default: seconds for 24h, minutes for 30d, 15 minutes for 400d)
    #[arg(long, default_value = "60")]
    pub since: String,
    /// One point every: 1s, 1m, 1h (default: about 60 points)
    #[arg(long)]
    pub step: Option<String>,
    /// The server itself: CPU of all cores together, memory in use
    #[arg(long)]
    pub server: bool,
}

#[derive(Args, Debug)]
pub struct LogsArgs {
    /// Process names or ids (default: all)
    pub programs: Vec<String>,
    /// Past lines to show per stream (default 25, at most 10000)
    #[arg(long, short = 'n')]
    pub lines: Option<u64>,
    /// Only stderr
    #[arg(long, conflicts_with = "out")]
    pub err: bool,
    /// Only stdout
    #[arg(long)]
    pub out: bool,
    /// Prefix live lines with the time they were written (HH:MM:SS, UTC)
    #[arg(long, short)]
    pub timestamp: bool,
    /// Print the past lines and exit instead of following
    #[arg(long, alias = "no-stream")]
    pub nostream: bool,
    /// Lines only, without the name prefix
    #[arg(long)]
    pub raw: bool,
    /// Search the log files and their archives: lines of the last DURATION (e.g. 30m, 2h, 7d)
    #[arg(long, value_name = "DURATION", value_parser = parse_duration)]
    pub since: Option<Duration>,
    /// Search the log files and their archives: lines that contain TEXT
    #[arg(long, value_name = "TEXT")]
    pub grep: Option<String>,
    /// With --grep: ignore case
    #[arg(short = 'i', long, requires = "grep")]
    pub ignore_case: bool,
    /// One run of a job: `last`, `-2` (the one before last), or its number
    #[arg(long, value_name = "RUN", allow_hyphen_values = true, conflicts_with_all = ["since", "grep"])]
    pub run: Option<String>,
    /// A database's backup log: of BLOCK, or of its first backup block
    #[arg(long, value_name = "BLOCK", num_args = 0..=1, default_missing_value = "", conflicts_with_all = ["since", "grep", "run"])]
    pub backup: Option<String>,
}

#[derive(Args, Debug)]
pub struct InitArgs {
    /// The infra file to write
    #[arg(default_value = pm3_common::infra::FILE_NAME)]
    pub file: PathBuf,
    /// Add an entity to the project file that exists
    #[arg(long)]
    pub add: bool,
    /// Take every default without asking (also without a terminal)
    #[arg(long, short)]
    pub yes: bool,
}

#[derive(Args, Debug)]
pub struct ApplyArgs {
    /// The project's infra file; its paths are relative to its directory
    #[arg(default_value = pm3_common::infra::FILE_NAME)]
    pub file: PathBuf,
    /// Use the env files of this environment: `.env` becomes `.env.NAME`
    #[arg(long, value_name = "NAME")]
    pub env: Option<String>,
    /// Show the plan and change nothing
    #[arg(long)]
    pub dry_run: bool,
    /// Delete entities of this project that are no longer in the file
    #[arg(long)]
    pub prune: bool,
    /// Also restart processes whose definition did not change (new code)
    #[arg(long)]
    pub restart: bool,
    /// Take over processes of the same names started by hand or by another file
    #[arg(long)]
    pub adopt: bool,
    /// Return at once instead of watching the first second for a crash
    #[arg(long)]
    pub no_wait: bool,
}

#[derive(Args, Debug)]
pub struct ExportArgs {
    /// The file to write (`-`: print it)
    #[arg(default_value = pm3_common::infra::FILE_NAME)]
    pub file: PathBuf,
    /// Only this process, by name or id (repeatable, or a,b,c)
    #[arg(long, value_name = "NAME", value_delimiter = ',')]
    pub only: Vec<String>,
    /// Also write the variables of each process to .env.NAME next to the file
    #[arg(long)]
    pub with_env: bool,
    /// Replace files that exist
    #[arg(long)]
    pub force: bool,
    /// Write every setting, also those that have their default
    #[arg(long)]
    pub full: bool,
}

#[derive(Args, Debug)]
pub struct ExplainArgs {
    /// A dotted path: process.health, database.backup.to, pm3.kdl.notify
    pub path: String,
}

#[derive(Args, Debug)]
pub struct CheckArgs {
    /// Files to check, also infra.pm3.kdl (default: every ~/.pm3/configs/*.kdl)
    pub files: Vec<PathBuf>,
    /// Print the project file (default ./infra.pm3.kdl) with every setting pm3 will use
    #[arg(long)]
    pub effective: bool,
}

#[derive(Args, Debug)]
pub struct ImportArgs {
    /// Only these PM2 apps (names); default: all
    pub apps: Vec<String>,
    /// Show what would be imported, change nothing
    #[arg(long)]
    pub dry_run: bool,
    /// Read the app list from a PM2 dump file instead of asking pm2 (`pm2 jlist`)
    #[arg(long, value_name = "FILE")]
    pub from: Option<PathBuf>,
    /// After each app runs under pm3, delete it from PM2 (default: leave it stopped there)
    #[arg(long)]
    pub delete_from_pm2: bool,
    /// The pm2 command to use
    #[arg(long, default_value = "pm2", value_name = "PROGRAM")]
    pub pm2: String,
    /// Do not ask before stopping PM2 apps
    #[arg(long, short)]
    pub yes: bool,
    /// Write an infra file (`-`: print it) and leave PM2 and pm3 alone
    #[arg(long, value_name = "FILE", conflicts_with_all = ["delete_from_pm2", "dry_run"])]
    pub to: Option<PathBuf>,
    /// With --to: also write the variables of each app to .env.NAME next to it
    #[arg(long, requires = "to")]
    pub with_env: bool,
    /// With --to: replace files that exist
    #[arg(long, requires = "to")]
    pub force: bool,
}

#[derive(Args, Debug)]
pub struct UpdateArgs {
    /// Only say whether a newer release is out
    #[arg(long)]
    pub check: bool,
    /// A release tag to install instead of the latest, such as v0.7.1
    #[arg(value_name = "TAG")]
    pub tag: Option<String>,
    /// Show what would be downloaded and run, and change nothing
    #[arg(long)]
    pub dry_run: bool,
    /// Do not ask first (for cron or a deploy script)
    #[arg(long, short)]
    pub yes: bool,
}

#[derive(Args, Debug)]
pub struct SelfInstallArgs {
    /// The unpacked bundle with pm3 and pm3-daemon
    #[arg(long, value_name = "DIR")]
    pub from_dir: PathBuf,
    /// The release tag it came from
    #[arg(long, value_name = "TAG")]
    pub tag: String,
    /// The account whose service is installed
    #[arg(long, value_name = "USER")]
    pub user: String,
}

#[derive(Args, Debug)]
pub struct CompletionsArgs {
    /// bash, zsh, fish, powershell or elvish
    pub shell: clap_complete::Shell,
}

fn parse_env(s: &str) -> std::result::Result<(String, String), String> {
    pm3_common::config::parse_env_pair(s)
}

fn parse_size(s: &str) -> std::result::Result<u64, String> {
    let bytes = pm3_common::config::parse_size(s)?;
    pm3_common::config::validate_max_memory(bytes)?;
    Ok(bytes)
}

fn parse_cron(s: &str) -> std::result::Result<String, String> {
    pm3_common::cron::Cron::parse(s).map(|_| s.trim().to_string())
}

/// `500ms`, `5s`, `2m`, `1h`, `7d`, or a bare number of seconds.
pub(crate) fn parse_duration(s: &str) -> std::result::Result<Duration, String> {
    let s = s.trim();
    let (num, unit) = match s.find(|c: char| !c.is_ascii_digit() && c != '.') {
        Some(i) => (&s[..i], &s[i..]),
        None => (s, "s"),
    };
    let n: f64 = num
        .parse()
        .map_err(|_| format!("'{s}' is not a duration (examples: 500ms, 5s, 2m)"))?;
    let secs = match unit {
        "ms" => n / 1000.0,
        "s" => n,
        "m" => n * 60.0,
        "h" => n * 3600.0,
        "d" => n * 86_400.0,
        _ => {
            return Err(format!(
                "unknown unit '{unit}' in '{s}' (use ms, s, m, h or d)"
            ));
        }
    };
    Ok(Duration::from_secs_f64(secs))
}

/// pm3 options of `start`: (long, short, takes a value).
const START_FLAGS: &[(&str, Option<char>, bool)] = &[
    ("name", Some('n'), true),
    ("interpreter", None, true),
    ("env", Some('e'), true),
    ("env-file", None, true),
    ("cwd", None, true),
    ("max-size", Some('m'), true),
    ("kill-timeout", None, true),
    ("max-restarts", None, true),
    ("restart-delay", None, true),
    ("stop-exit-codes", None, true),
    ("max-memory", None, true),
    ("cron", None, true),
    ("log-dir", None, true),
    ("timeout", None, true),
    // Not `--port`: after the program it stays the program's own
    // (`pm3 start server.js --port 3000`); pm3's goes before the program.
    ("instances", Some('i'), true),
    ("no-autorestart", None, false),
    ("log-timestamps", None, false),
    ("no-wait", None, false),
    ("json", None, false),
    ("no-color", None, false),
];

/// Options that take every following number (`--stop-exit-codes 0 2`).
const MANY_NUMBERS: &[&str] = &["stop-exit-codes"];

/// Splits what follows the program into pm3's own options (anywhere before
/// `--`, like PM2) and the program's arguments (unknown flags, everything
/// after `--`).
fn split_start_args(rest: &[String]) -> (Vec<String>, Vec<String>) {
    let mut ours = Vec::new();
    let mut theirs = Vec::new();
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        if arg == "--" {
            theirs.extend(it.by_ref().cloned());
            break;
        }
        let flag = if let Some(long) = arg.strip_prefix("--") {
            let name = long.split('=').next().unwrap_or(long);
            START_FLAGS
                .iter()
                .find(|(l, _, _)| *l == name)
                .map(|f| (f, long.contains('=')))
        } else if arg.len() == 2 && arg.starts_with('-') {
            let c = arg.chars().nth(1);
            START_FLAGS
                .iter()
                .find(|(_, short, _)| *short == c)
                .map(|f| (f, false))
        } else {
            None
        };
        match flag {
            Some(((long, _, takes_value), inline)) => {
                ours.push(arg.clone());
                if *takes_value
                    && !inline
                    && let Some(v) = it.next()
                {
                    ours.push(v.clone());
                    if MANY_NUMBERS.contains(long) {
                        while let Some(next) = it.clone().next()
                            && next.parse::<i64>().is_ok()
                        {
                            ours.push(next.clone());
                            it.next();
                        }
                    }
                }
            }
            None => theirs.push(arg.clone()),
        }
    }
    (ours, theirs)
}

/// Re-reads `pm3 start PROGRAM ...` so pm3 options after the program apply.
fn reparse_start(mut cli: Cli) -> Cli {
    let Commands::Start(args) = &mut cli.command else {
        return cli;
    };
    let (ours, theirs) = split_start_args(&args.command[1..]);
    if ours.is_empty() {
        return cli;
    }
    let program = args.command[0].clone();
    let argv = ["pm3".to_string(), "start".to_string()]
        .into_iter()
        .chain(ours)
        .chain(["--".to_string(), program.clone()]);
    let late = Cli::try_parse_from(argv).unwrap_or_else(|e| e.exit());
    let Commands::Start(l) = late.command else {
        unreachable!("parsed as start")
    };
    args.command = std::iter::once(program).chain(theirs).collect();
    args.name = l.name.or(args.name.take());
    args.interpreter = l.interpreter.or(args.interpreter.take());
    args.max_size = l.max_size.or(args.max_size);
    args.env.extend(l.env);
    args.env_file = l.env_file.or(args.env_file.take());
    args.cwd = l.cwd.or(args.cwd.take());
    args.no_autorestart |= l.no_autorestart;
    args.kill_timeout = l.kill_timeout.or(args.kill_timeout);
    args.max_restarts = l.max_restarts.or(args.max_restarts);
    args.restart_delay = l.restart_delay.or(args.restart_delay);
    args.stop_exit_codes.extend(l.stop_exit_codes);
    args.max_memory = l.max_memory.or(args.max_memory);
    args.cron = l.cron.or(args.cron.take());
    args.log_timestamps |= l.log_timestamps;
    args.log_dir = l.log_dir.or(args.log_dir.take());
    args.no_wait |= l.no_wait;
    args.instances = l.instances.or(args.instances);
    args.port = l.port.or(args.port);
    cli.json |= late.json;
    cli.no_color |= late.no_color;
    cli.timeout = late.timeout.or(cli.timeout);
    cli
}

pub fn run(cli: Cli) {
    let cli = reparse_start(cli);
    ui::init(cli.no_color, cli.json, cli.timeout);
    if let Err(report) = dispatch(cli.command) {
        ui::fail(&report);
    }
}

fn dispatch(cmd: Commands) -> Result<()> {
    match cmd {
        Commands::Ping => {
            let reply = tcp_connector::send_command(Command::Ping)?;
            if ui::json() {
                println!("{}", serde_json::json!({ "ok": true, "reply": reply }));
            } else {
                println!(
                    "{} daemon answers: {reply}",
                    ui::paint(ui::ok_mark(), crossterm::style::Color::Green)
                );
            }
            Ok(())
        }
        Commands::Start(mut args) => start::start(start::StartOptions {
            program: args.command.remove(0),
            args: args.command,
            interpreter: args.interpreter,
            name: args.name,
            max_size: args.max_size,
            env: args.env,
            env_file: args.env_file,
            cwd: args.cwd,
            no_autorestart: args.no_autorestart,
            kill_timeout: args.kill_timeout,
            max_restarts: args.max_restarts,
            restart_delay: args.restart_delay,
            stop_exit_codes: args.stop_exit_codes,
            max_memory: args.max_memory,
            cron: args.cron,
            log_timestamps: args.log_timestamps,
            log_dir: args.log_dir,
            instances: args.instances,
            port: args.port,
            wait: !args.no_wait,
        }),
        Commands::Stop(a) => batch::run_targets("stop", a.targets, false),
        Commands::Restart(a) => batch::run_targets("restart", a.targets, false),
        Commands::Reload(a) => project::reload(a.targets),
        Commands::Scale(a) => project::scale(a.target, a.count),
        Commands::Down(a) => project::down(a.project, a.file, a.delete),
        Commands::Job(JobCommand::Run(a)) => {
            project::job(pm3_common::protocol::JobAction::Run, a.job)
        }
        Commands::Job(JobCommand::History(a)) => {
            project::job(pm3_common::protocol::JobAction::History, a.job)
        }
        Commands::Job(JobCommand::Cancel(a)) => {
            project::job(pm3_common::protocol::JobAction::Cancel, a.job)
        }
        Commands::Notify(NotifyCommand::Test) => tcp_connector::notify::test(),
        Commands::Engines(EnginesCommand::Ls) => tcp_connector::engines::ls(),
        Commands::Engines(EnginesCommand::Gc) => tcp_connector::engines::gc(),
        Commands::Engines(EnginesCommand::Repair(a)) => tcp_connector::engines::repair(a.build),
        Commands::Db(DbCommand::Url(a)) => tcp_connector::db::url(a.db, a.reveal),
        Commands::Db(DbCommand::Shell(a)) => tcp_connector::db::shell(a.db),
        Commands::Db(DbCommand::Rotate(a)) => tcp_connector::db::rotate(a.db),
        Commands::Db(DbCommand::Trust(a)) => tcp_connector::db::trust(a.db),
        Commands::Db(DbCommand::Backup(a)) => tcp_connector::db::backup(a.db, a.name),
        Commands::Db(DbCommand::Backups(a)) => tcp_connector::db::backups(a.db),
        Commands::Db(DbCommand::Update(a)) => tcp_connector::db::update(a.db, a.now),
        Commands::Db(DbCommand::Upgrade(a)) => {
            tcp_connector::db::upgrade(a.db, a.to, a.finish, a.yes)
        }
        Commands::Db(DbCommand::Import(a)) => {
            tcp_connector::db::import(a.db, a.from, a.from_file, a.database, a.yes)
        }
        Commands::Db(DbCommand::Restore(a)) => {
            tcp_connector::db::restore(a.db, a.id, a.from, a.yes)
        }
        Commands::Delete(a) => batch::run_targets("delete", a.targets, a.yes),
        Commands::Flush(a) => batch::run_targets("flush", a.targets, false),
        Commands::Reset(a) => batch::run_targets("reset", a.targets, false),
        Commands::Init(a) => init::run(init::InitOptions {
            file: a.file,
            add: a.add,
            yes: a.yes,
        }),
        Commands::Revive => {
            let reply = batch::request(Command::Revive, "reviving saved processes")?;
            batch::finish(&reply);
            Ok(())
        }
        Commands::Save => {
            let reply = tcp_connector::send_command(Command::Dump)?;
            if ui::json() {
                println!("{}", serde_json::json!({ "ok": true, "message": reply }));
            } else {
                println!(
                    "{} {reply}",
                    ui::paint(ui::ok_mark(), crossterm::style::Color::Green)
                );
            }
            Ok(())
        }
        Commands::List(a) => status::list(status::ListOptions {
            targets: a.targets,
            compact: a.compact,
            flat: a.flat,
            projects: a.projects,
        }),
        Commands::Logs(a) if a.backup.is_some() => {
            tcp_connector::db::backup_log(a.programs, a.backup.filter(|b| !b.is_empty()), a.lines)
        }
        Commands::Logs(a) if a.run.is_some() => {
            logs::search::run_of(&a.programs, a.run.as_deref().unwrap_or("last"), a.raw)
        }
        Commands::Logs(a) if a.since.is_some() || a.grep.is_some() => {
            logs::search::run(logs::search::SearchOptions {
                targets: a.programs,
                since: a.since,
                grep: a.grep,
                ignore_case: a.ignore_case,
                stderr_only: match (a.err, a.out) {
                    (true, _) => Some(true),
                    (_, true) => Some(false),
                    _ => None,
                },
                raw: a.raw,
            })
        }
        Commands::Logs(a) => logs::request_logs::run(logs::request_logs::LogsOptions {
            targets: a.programs,
            lines: a.lines,
            stderr_only: match (a.err, a.out) {
                (true, _) => Some(true),
                (_, true) => Some(false),
                _ => None,
            },
            timestamp: a.timestamp,
            follow: !a.nostream,
            raw: a.raw,
        }),
        Commands::Metrics(a) => metrics::request_metrics(a.program, a.since, a.step, a.server),
        Commands::Describe(a) => describe::describe_program(a.program),
        Commands::Up(a) => apply::run(apply::ApplyOptions {
            file: a.file,
            env: a.env,
            prune: a.prune,
            adopt: a.adopt,
            restart: a.restart,
            dry_run: a.dry_run,
            wait: !a.no_wait,
            show_plan: true,
        }),
        Commands::Export(a) => export::run(export::ExportOptions {
            target: export::Target {
                file: a.file,
                with_env: a.with_env,
                force: a.force,
                full: a.full,
            },
            only: a.only,
        }),
        Commands::Check(a) => check::run(a.files, a.effective),
        Commands::Schema => schema::print(),
        Commands::Explain(a) => schema::explain(&a.path),
        Commands::Import(a) => import::run(import::ImportOptions {
            apps: a.apps,
            dry_run: a.dry_run,
            from: a.from,
            delete_from_pm2: a.delete_from_pm2,
            pm2: a.pm2,
            yes: a.yes,
            to: a.to.map(|file| export::Target {
                file,
                with_env: a.with_env,
                force: a.force,
                full: false,
            }),
        }),
        Commands::Monit => monitor::open_monitor()
            .map_err(|e| ErrorReport::new("the monitor stopped").detail("cause", e)),
        Commands::Update(a) => tcp_connector::update::run(tcp_connector::update::UpdateOptions {
            version: a.tag,
            check: a.check,
            dry_run: a.dry_run,
            yes: a.yes,
        }),
        #[cfg(unix)]
        Commands::SelfInstall(a) => {
            tcp_connector::install::run_install(tcp_connector::install::InstallOptions {
                from_dir: a.from_dir,
                version: a.tag,
                user: a.user,
            })
        }
        #[cfg(not(unix))]
        Commands::SelfInstall(_) => Err(ErrorReport::new("pm3 self-install works on Linux")),
        Commands::Completions(a) => {
            clap_complete::generate(a.shell, &mut Cli::command(), "pm3", &mut std::io::stdout());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("500ms").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_duration("5").unwrap(), Duration::from_secs(5));
        assert_eq!(parse_duration("2m").unwrap(), Duration::from_secs(120));
        assert!(parse_duration("5 parsecs").is_err());
    }

    #[test]
    fn program_flags_go_to_the_program() {
        let cli =
            Cli::try_parse_from(["pm3", "start", "server.js", "--port", "3000", "-x"]).unwrap();
        let Commands::Start(a) = cli.command else {
            panic!()
        };
        assert_eq!(a.command, ["server.js", "--port", "3000", "-x"]);
        // pm3's own flags go before the program.
        let cli = Cli::try_parse_from([
            "pm3",
            "start",
            "--name",
            "api",
            "-e",
            "A=1",
            "server.js",
            "--name",
            "x",
        ])
        .unwrap();
        let Commands::Start(a) = cli.command else {
            panic!()
        };
        assert_eq!(a.name.as_deref(), Some("api"));
        assert_eq!(a.command, ["server.js", "--name", "x"]);
    }

    #[test]
    fn pm3_options_after_the_program_like_pm2() {
        let v = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (ours, theirs) = split_start_args(&v(&[
            "--name",
            "api",
            "--port",
            "3000",
            "-e",
            "A=1",
            "--no-wait",
            "--kill-timeout=5s",
            "--",
            "--name",
            "x",
        ]));
        assert_eq!(
            ours,
            v(&[
                "--name",
                "api",
                "-e",
                "A=1",
                "--no-wait",
                "--kill-timeout=5s"
            ])
        );
        assert_eq!(theirs, v(&["--port", "3000", "--name", "x"]));
        let (ours, theirs) = split_start_args(&v(&[
            "--stop-exit-codes",
            "0",
            "2",
            "--port",
            "3000",
            "--max-memory",
            "500M",
        ]));
        assert_eq!(
            ours,
            v(&["--stop-exit-codes", "0", "2", "--max-memory", "500M"])
        );
        assert_eq!(theirs, v(&["--port", "3000"]));
    }

    #[test]
    fn restart_options_parse() {
        let cli = reparse_start(
            Cli::try_parse_from([
                "pm3",
                "start",
                "app.js",
                "--stop-exit-codes",
                "0",
                "2",
                "--max-memory",
                "1G",
                "--cron",
                "0 3 * * *",
                "--restart-delay",
                "5s",
                "--max-restarts",
                "3",
            ])
            .unwrap(),
        );
        let Commands::Start(a) = cli.command else {
            panic!()
        };
        assert_eq!(a.command, ["app.js"]);
        assert_eq!(a.stop_exit_codes, [0, 2]);
        assert_eq!(a.max_memory, Some(1 << 30));
        assert_eq!(a.cron.as_deref(), Some("0 3 * * *"));
        assert_eq!(a.restart_delay, Some(Duration::from_secs(5)));
        assert_eq!(a.max_restarts, Some(3));
        for bad in [
            &["pm3", "start", "--max-memory", "lots", "x"][..],
            &["pm3", "start", "--cron", "0 3 * *", "x"],
            &["pm3", "start", "--stop-exit-codes", "300", "x"],
        ] {
            assert!(Cli::try_parse_from(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }
}
