//! Messages to systemd (`sd_notify`), when it runs the daemon as a service
//! with `NotifyAccess=main`. Without `NOTIFY_SOCKET` they are not sent.

/// Sends one `KEY=VALUE` message; failures are only logged.
pub fn notify(message: &str) {
    #[cfg(target_os = "linux")]
    {
        use std::os::linux::net::SocketAddrExt;
        use std::os::unix::net::{SocketAddr, UnixDatagram};
        let Some(path) = std::env::var_os("NOTIFY_SOCKET") else {
            return;
        };
        let path = path.to_string_lossy().into_owned();
        let addr = match path.strip_prefix('@') {
            Some(name) => SocketAddr::from_abstract_name(name.as_bytes()),
            None => SocketAddr::from_pathname(&path),
        };
        let sent = addr.and_then(|addr| {
            let socket = UnixDatagram::unbound()?;
            socket.send_to_addr(message.as_bytes(), &addr)
        });
        if let Err(e) = sent {
            eprintln!("[pm3] cannot notify systemd ({message}): {e}");
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = message;
}

/// Asks systemd to wait `ms` more for the stop to finish, beyond its
/// `TimeoutStopSec=`: processes may take their `kill-timeout-ms`.
pub fn extend_stop_timeout(ms: u64) {
    notify(&format!(
        "STOPPING=1\nEXTEND_TIMEOUT_USEC={}",
        ms.saturating_mul(1000)
    ));
}
