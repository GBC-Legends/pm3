use crate::tcp_connector::{decode_reply_line, open_command_stream, send_command};
use pm3_common::protocol::{Command, parse_log_line};
use std::collections::HashMap;

use crossterm::style::{Color, Stylize};
use std::io::{BufRead, ErrorKind, Result};

pub fn request_logs(lines: Option<u64>, mut programs: Vec<String>) -> Result<()> {
    let process_names = get_process_names()?;

    if programs.iter().any(|p| p == "all") {
        if programs.len() > 1 {
            eprintln!(
                "{}",
                "pm3: warning: 'all' overrides other program arguments".with(Color::Red)
            );

            std::thread::sleep(std::time::Duration::from_secs(1));
        }

        programs.clear();
    }

    // The daemon resolves ids and names; no targets means every process.
    let (mut reader, key) = open_command_stream(Command::Logs {
        targets: programs,
        lines: lines.unwrap_or(25),
    })?;

    loop {
        let mut line = String::new();

        match reader.read_line(&mut line) {
            Ok(0) => break,

            Ok(_) => {
                let mut msg = decode_reply_line(&key, &line)?;

                if let Some(rest) = msg.strip_prefix("OK ") {
                    msg = rest.to_string();
                }

                if msg == "EOF" {
                    break;
                }

                if msg == "LOGS" {
                    continue;
                }

                if let Some(err) = msg.strip_prefix("ERR ") {
                    return Err(std::io::Error::other(err.to_string()));
                }

                if let Some(rest) = msg.strip_prefix("LOG ") {
                    let Some(log) = parse_log_line(rest) else {
                        continue;
                    };
                    let pid = log.id.to_string();
                    let name = process_names.get(&pid).map(|s| s.as_str()).unwrap_or("?");
                    let color = if log.stderr { Color::Red } else { Color::Green };

                    // Live output arrives as whole lines, possibly several at once.
                    for text in log.text.lines() {
                        let text = text.trim_end();
                        if text.is_empty() {
                            continue;
                        }
                        println!(
                            "[{}:{}] {}",
                            pid.as_str().with(Color::Blue),
                            name.with(Color::Cyan),
                            text.with(color)
                        );
                    }

                    continue;
                }

                println!("{msg}");
            }

            Err(e) => match e.kind() {
                ErrorKind::TimedOut | ErrorKind::WouldBlock => continue,
                _ => return Err(e),
            },
        }
    }

    Ok(())
}

fn get_process_names() -> Result<HashMap<String, String>> {
    let mut names = HashMap::new();

    let reply = send_command(pm3_common::protocol::Command::ListPrograms)?;

    let clean = if let Some(rest) = reply.strip_prefix("OK ") {
        rest
    } else {
        &reply
    };

    let parts: Vec<&str> = clean.split_whitespace().collect();

    let mut i = 0;

    while i + 1 < parts.len() {
        names.insert(parts[i].to_string(), parts[i + 1].to_string());
        i += 2;
    }

    Ok(names)
}
