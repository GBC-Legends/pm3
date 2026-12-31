//! CPU, memory and disks of the server itself: sampled once a second into
//! the server's history (`~/.pm3/server/metrics.pm3m`, by
//! [`super::metrics_service`]) and kept as a snapshot for `pm3 monit`,
//! `pm3 metrics --server` and the export.
//!
//! CPU is the share of the whole machine (all cores together make 100%),
//! memory is what is in use (total less available). Inside a container with
//! a memory limit, the limit is the total. Disks are the real file systems
//! (not tmpfs, overlays, or Windows drives seen from WSL), plus the one
//! `~/.pm3` is on.

use super::metrics_service::{MetricsLog, MetricsService, SERVER_ID};
use pm3_common::protocol::{ServerDisk, ServerSnapshot};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static SNAPSHOT: Mutex<Option<ServerSnapshot>> = Mutex::new(None);

/// The latest snapshot; `None` before the first second has passed.
pub fn snapshot() -> Option<ServerSnapshot> {
    SNAPSHOT.lock().ok().and_then(|g| g.clone())
}

/// File systems that are not disks of this machine.
const NOT_DISKS: &[&str] = &[
    "tmpfs",
    "devtmpfs",
    "ramfs",
    "overlay",
    "squashfs",
    "9p",
    "drvfs",
    "nsfs",
    "autofs",
    "proc",
    "sysfs",
    "cgroup",
    "cgroup2",
    "efivarfs",
];

fn is_disk(fs: &str) -> bool {
    !NOT_DISKS.contains(&fs) && !fs.starts_with("fuse")
}

/// Percent of `used` in `total`, rounded.
fn pct(used: u64, total: u64) -> u8 {
    if total == 0 {
        return 0;
    }
    ((used as u128 * 100 + total as u128 / 2) / total as u128).min(100) as u8
}

/// The real disks, the one `home` is on marked; that one is added from
/// statvfs when the list leaves it out.
fn disks(home: &Path) -> Vec<ServerDisk> {
    let list = sysinfo::Disks::new_with_refreshed_list();
    let mut out: Vec<ServerDisk> = Vec::new();
    for d in list.list() {
        let fs = d.file_system().to_string_lossy().to_string();
        let mount = d.mount_point().to_string_lossy().to_string();
        if !is_disk(&fs) || d.total_space() == 0 || out.iter().any(|o| o.mount == mount) {
            continue;
        }
        let used = d.total_space().saturating_sub(d.available_space());
        out.push(ServerDisk {
            mount,
            fs,
            total: d.total_space(),
            used,
            pct: pct(used, d.total_space()),
            home: false,
        });
    }
    // The longest mount point that holds `home`.
    let at = out
        .iter()
        .enumerate()
        .filter(|(_, d)| home.starts_with(&d.mount))
        .max_by_key(|(_, d)| d.mount.len())
        .map(|(i, _)| i);
    match at {
        Some(i) => out[i].home = true,
        None => {
            if let Some(fs) = crate::disk::usage(home) {
                let used = fs.total.saturating_sub(fs.avail);
                out.push(ServerDisk {
                    mount: home.to_string_lossy().to_string(),
                    fs: String::new(),
                    total: fs.total,
                    used,
                    pct: fs.pct,
                    home: true,
                });
            }
        }
    }
    out.sort_by(|a, b| b.home.cmp(&a.home).then(a.mount.cmp(&b.mount)));
    out
}

/// Starts the sampler thread.
pub fn start() {
    let home: PathBuf = crate::utils::pm3_safe_dir::pm3_home_dir_safe();
    let spawned = std::thread::Builder::new()
        .name("pm3-server-stats".into())
        .spawn(move || run(&home));
    if let Err(e) = spawned {
        eprintln!("[pm3] cannot start the server metrics thread: {e}");
    }
}

fn run(home: &Path) {
    let mut sys = sysinfo::System::new();
    sys.refresh_cpu_usage();
    let host = sysinfo::System::host_name().unwrap_or_default();
    let tx = MetricsService::get_metrics_handle();
    let mut disks_at: Option<Instant> = None;
    let mut last_disks = Vec::new();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        let cpu = sys.global_cpu_info().cpu_usage().clamp(0.0, 100.0);
        let (mut total, mut available) = (sys.total_memory(), sys.available_memory());
        if let Some(limits) = sys.cgroup_limits()
            && limits.total_memory > 0
            && limits.total_memory < total
        {
            total = limits.total_memory;
            available = limits.free_memory.min(total);
        }
        let used = total.saturating_sub(available);
        if disks_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
            last_disks = disks(home);
            disks_at = Some(Instant::now());
        }
        let load = sysinfo::System::load_average();
        let snap = ServerSnapshot {
            host: host.clone(),
            cores: sys.cpus().len() as u32,
            cpu_percent: cpu,
            load: [load.one, load.five, load.fifteen],
            mem_total: total,
            mem_used: used,
            swap_total: sys.total_swap(),
            swap_used: sys.used_swap(),
            uptime_s: sysinfo::System::uptime(),
            disks: last_disks.clone(),
            limits: crate::daemon_config::settings().disk,
        };
        if let Ok(mut g) = SNAPSHOT.lock() {
            *g = Some(snap);
        }
        let log = MetricsLog {
            external_id: SERVER_ID,
            cpu_usage: cpu,
            memory_usage: used,
        };
        if tx.blocking_send(log).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_disks_count() {
        assert!(is_disk("ext4"));
        assert!(is_disk("xfs"));
        assert!(!is_disk("tmpfs"));
        assert!(!is_disk("fuse.sshfs"));
        assert!(!is_disk("9p"));
        assert_eq!(pct(1, 3), 33);
        assert_eq!(pct(0, 0), 0);
    }

    #[cfg(unix)]
    #[test]
    fn the_home_disk_is_listed_and_marked() {
        let home = std::env::temp_dir();
        let all = disks(&home);
        assert_eq!(all.iter().filter(|d| d.home).count(), 1, "{all:?}");
        assert!(all[0].home);
        assert!(all[0].total > 0);
    }
}
