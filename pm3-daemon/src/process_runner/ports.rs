//! Before an application with a `port` starts: is the port free? pm3 does
//! not listen on it; the application does. A taken port is reported with
//! the process that holds it, read from `/proc/net/tcp` on Linux.

use std::net::{Ipv4Addr, TcpListener};

/// `Ok` when the port can be bound on 127.0.0.1 and 0.0.0.0; otherwise the
/// text to add to "port N is already in use" (who holds it, if known).
pub fn check_free(port: u16) -> Result<(), String> {
    let taken = [Ipv4Addr::LOCALHOST, Ipv4Addr::UNSPECIFIED]
        .into_iter()
        .any(|ip| matches!(TcpListener::bind((ip, port)), Err(e) if e.kind() == std::io::ErrorKind::AddrInUse));
    if !taken {
        return Ok(());
    }
    Err(match owner(port) {
        Some((pid, name)) => format!(" (by PID {pid}, {name})"),
        None => String::new(),
    })
}

/// The process that listens on `port`, if it can be found.
#[cfg(target_os = "linux")]
pub fn owner(port: u16) -> Option<(u32, String)> {
    let inode = ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .find_map(|text| listening_inode(&text, port))?;
    let wanted = format!("socket:[{inode}]");
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            if std::fs::read_link(fd.path()).is_ok_and(|l| l.to_string_lossy() == wanted) {
                let name = std::fs::read_to_string(entry.path().join("comm"))
                    .map(|c| c.trim().to_string())
                    .unwrap_or_else(|_| "?".into());
                return Some((pid, name));
            }
        }
    }
    None
}

#[cfg(not(target_os = "linux"))]
pub fn owner(_port: u16) -> Option<(u32, String)> {
    None
}

/// The inode of the socket listening on `port` in a `/proc/net/tcp` table.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn listening_inode(table: &str, port: u16) -> Option<u64> {
    table.lines().skip(1).find_map(|line| {
        let cols: Vec<&str> = line.split_whitespace().collect();
        let local = cols.get(1)?;
        let state = cols.get(3)?;
        let p = u16::from_str_radix(local.rsplit(':').next()?, 16).ok()?;
        // 0A: LISTEN.
        (p == port && *state == "0A").then(|| cols.get(9)?.parse().ok())?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_listening_socket() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 424242 1 0000000000000000 100 0 0 10 0\n   1: 0100007F:0BB9 0100007F:9999 01 00000000:00000000 00:00000000 00000000  1000        0 1111 1 0000000000000000 100 0 0 10 0\n";
        assert_eq!(listening_inode(table, 3000), Some(424242));
        assert_eq!(listening_inode(table, 3001), None);
    }

    #[test]
    fn a_taken_port_is_reported() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(check_free(port).is_err());
        drop(l);
        assert!(check_free(port).is_ok());
    }
}
