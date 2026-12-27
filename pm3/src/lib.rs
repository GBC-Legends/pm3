mod models;
mod tcp_connector;
mod utils;

use crate::tcp_connector::delete::delete_program;
use crate::tcp_connector::describe::describe_program;
use crate::tcp_connector::dump::dump_program;
use crate::tcp_connector::flush::flush_program;
use crate::tcp_connector::metrics::request_metrics;
use crate::tcp_connector::ping::ping_server;
use crate::tcp_connector::restart::restart_program;
use crate::tcp_connector::revive::revive_program;
use crate::tcp_connector::start::{self, start_program};
use crate::tcp_connector::status::request_status;
use crate::tcp_connector::stop::stop_program;
use crate::tcp_connector::{logs::request_logs, monitor::open_monitor};

use clap::{Args, Parser, Subcommand};

#[derive(Parser)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand)]
pub enum Commands {
    Ping,
    Start(StartArgs),
    Stop(StopArgs),
    Restart(RestartArgs),
    Reload(RestartArgs),
    Revive,
    Resurrect,
    Delete(DeleteArgs),
    Remove(DeleteArgs),
    Rm(DeleteArgs),
    Status,
    List,
    Ls,
    Logs(LogsArgs),
    /// Show recent CPU/RAM samples for one process
    Metrics(MetricsArgs),
    /// Show status, definition and log files of one process
    Describe(DescribeArgs),
    Show(DescribeArgs),
    Flush(FlushArgs),
    Clear(FlushArgs),
    Dump,
    Save,
    Monit,
    Monitor,
}

#[derive(Args, Debug)]
pub struct StartArgs {
    program: String,
    args: Vec<String>,

    #[arg(long)]
    interpreter: Option<String>,
    #[arg(long)]
    name: Option<String>,
    /// Rotate each log file at this size (whole MiB, at least 1; default 10)
    #[arg(long, short, value_name = "MB", value_parser = clap::value_parser!(u16).range(1..))]
    max_size: Option<u16>,
    /// Set a variable in the process's .env file, its whole environment (repeatable)
    #[arg(long = "env", short = 'e', value_name = "KEY=VALUE", value_parser = parse_env)]
    env: Vec<(String, String)>,
    /// Working directory for the process (default: the current one)
    #[arg(long, value_name = "DIR")]
    cwd: Option<std::path::PathBuf>,
}

fn parse_env(s: &str) -> Result<(String, String), String> {
    pm3_common::config::parse_env_pair(s)
}

#[derive(Args, Debug)]
pub struct DescribeArgs {
    /// Process id or name
    pub program: String,
}

#[derive(Args, Debug)]
pub struct StopArgs {
    programs: Vec<String>,
}

#[derive(Args, Debug)]
pub struct RestartArgs {
    programs: Vec<String>,
}

#[derive(Args, Debug)]
pub struct DeleteArgs {
    programs: Vec<String>,
}

#[derive(Args, Debug)]
pub struct FlushArgs {
    programs: Vec<String>,
}

#[derive(Args, Debug)]
pub struct MetricsArgs {
    /// Process id or name
    pub program: String,
    /// How far back to read, in seconds (history is kept for 24h)
    #[arg(long, default_value_t = 60)]
    pub since: u64,
}

#[derive(Args, Debug)]
pub struct LogsArgs {
    #[arg(long)]
    pub lines: Option<u64>,
    pub programs: Vec<String>,
}

pub fn process_commands(cmd: Commands) {
    match cmd {
        Commands::Ping => match ping_server() {
            Ok(response) => println!("{}", response),
            Err(err) => command_failed(err),
        },
        Commands::Start(args) => {
            match start_program(start::StartOptions {
                program: args.program,
                args: args.args,
                interpreter: args.interpreter,
                name: args.name,
                max_size: args.max_size,
                env: args.env,
                cwd: args.cwd,
            }) {
                Ok(response) => println!("{}", response),
                Err(err) => command_failed(err),
            }
        }
        Commands::Stop(args) => match stop_program(args.programs) {
            Ok(response) => println!("{}", response),
            Err(err) => command_failed(err),
        },
        Commands::Restart(args) | Commands::Reload(args) => match restart_program(args.programs) {
            Ok(response) => println!("{}", response),
            Err(err) => command_failed(err),
        },
        Commands::Delete(args) | Commands::Remove(args) | Commands::Rm(args) => {
            match delete_program(args.programs) {
                Ok(response) => println!("{}", response),
                Err(err) => command_failed(err),
            }
        }
        Commands::Revive | Commands::Resurrect => match revive_program() {
            Ok(response) => println!("{}", response),
            Err(err) => command_failed(err),
        },
        Commands::Dump | Commands::Save => match dump_program() {
            Ok(response) => println!("{}", response),
            Err(err) => command_failed(err),
        },
        Commands::Flush(args) | Commands::Clear(args) => match flush_program(args.programs) {
            Ok(response) => println!("{}", response),
            Err(err) => command_failed(err),
        },
        Commands::Status | Commands::List | Commands::Ls => match request_status() {
            Ok(_) => {}
            Err(err) => command_failed(err),
        },
        Commands::Logs(args) => match request_logs(args.lines, args.programs) {
            Ok(_) => {}
            Err(err) => command_failed(err),
        },
        Commands::Metrics(args) => match request_metrics(args.program, args.since) {
            Ok(response) => println!("{}", response),
            Err(err) => command_failed(err),
        },
        Commands::Describe(args) | Commands::Show(args) => match describe_program(args.program) {
            Ok(response) => println!("{}", response),
            Err(err) => command_failed(err),
        },
        Commands::Monit | Commands::Monitor => match open_monitor() {
            Ok(_) => {}
            Err(err) => command_failed(err),
        },
    };
}

fn command_failed(error: impl std::fmt::Display) -> ! {
    eprintln!("pm3: {error}");
    std::process::exit(1);
}
