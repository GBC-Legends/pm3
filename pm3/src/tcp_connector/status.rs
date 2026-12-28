use crate::models::process::{PmProcessStatusInfo, ProcessStatus};
use crate::tcp_connector::{Result, send_command};
use crate::utils::table;
use pm3_common::protocol::Command;

/// Every process, as the daemon reports it.
pub fn fetch() -> Result<Vec<PmProcessStatusInfo>> {
    let reply = send_command(Command::List)?;
    // First line: the count; then one `key=value&...` line per process.
    Ok(reply
        .lines()
        .skip(1)
        .filter_map(|l| parse_process(l.as_bytes()))
        .collect())
}

/// `pm3 list`.
pub fn list() -> Result<()> {
    let processes = fetch()?;
    if crate::ui::json() {
        let rows: Vec<_> = processes.iter().map(table::json_row).collect();
        println!("{}", serde_json::Value::Array(rows));
    } else {
        print!("{}", table::render(&processes, crate::ui::width()));
    }
    Ok(())
}

pub(crate) fn parse_process(line: &[u8]) -> Option<PmProcessStatusInfo> {
    let mut id = 0;
    let mut name: Option<String> = None;
    let mut status = ProcessStatus::Stopped;
    let mut pid = None;
    let mut uptime = None;
    let mut cpu = None;
    let mut mem = None;
    let mut user = None;
    let mut exit_code = None;
    let mut restarts = 0;
    let mut last_exit = None;
    let mut procs = None;

    for field in line.split(|b| *b == b'&') {
        let eq = match memchr::memchr(b'=', field) {
            Some(p) => p,
            None => continue,
        };

        let (key, value) = (&field[..eq], &field[eq + 1..]);

        match key {
            b"id" => {
                id = atoi(value);
            }
            b"name" => {
                name = Some(String::from_utf8_lossy(value).into_owned());
            }
            b"status" => {
                status = match value {
                    b"running" => ProcessStatus::Running,
                    b"exited" => ProcessStatus::Exited,
                    b"restarting" => ProcessStatus::Restarting,
                    b"errored" => ProcessStatus::Errored,
                    _ => ProcessStatus::Stopped,
                };
            }
            b"pid" => {
                pid = Some(atoi(value) as u32);
            }
            b"uptime" => {
                uptime = Some(atoi(value));
            }
            b"cpu" => {
                cpu = fast_atof(value);
            }
            b"mem" => {
                mem = Some(atoi(value));
            }
            b"user" => {
                user = Some(String::from_utf8_lossy(value).into_owned());
            }
            b"exit_code" => {
                exit_code = std::str::from_utf8(value).ok().and_then(|v| v.parse().ok());
            }
            b"restarts" => {
                restarts = atoi(value) as u32;
            }
            b"procs" => {
                procs = Some(atoi(value) as u32);
            }
            b"last_exit" => {
                last_exit = std::str::from_utf8(value).ok().and_then(|v| v.parse().ok());
            }
            _ => {}
        }
    }

    Some(PmProcessStatusInfo {
        id,
        name: name?,
        status,
        pid,
        uptime,
        cpu,
        mem,
        user,
        exit_code,
        restarts,
        last_exit,
        procs,
    })
}

#[inline]
fn atoi(bytes: &[u8]) -> u64 {
    let mut n = 0u64;
    for &b in bytes {
        if !b.is_ascii_digit() {
            break;
        }
        n = n * 10 + (b - b'0') as u64;
    }
    n
}

#[inline]
fn fast_atof(bytes: &[u8]) -> Option<f32> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
}
