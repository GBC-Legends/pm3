//! CPU and memory of whole process trees.
//!
//! An application is often a wrapper (`bash run.sh`, `npm start`) around the
//! program that does the work, so the numbers of its first PID alone say
//! little. Its tree is every descendant (by parent PID) plus every member of
//! its process group: pm3 starts each application as the leader of its own
//! group, which children keep even when they double-fork into the background.
//!
//! On Linux one pass over `/proc/*/stat` per second gives the whole table;
//! CPU is the change of user and system time since the previous pass, summed
//! over the tree (a child that lived less than a second is not counted).
//! Memory of a tree of one process is its RSS, as `ps` and `top` show it. A
//! tree of several processes is the sum of their PSS (`/proc/PID/smaps_rollup`),
//! which splits each shared page among the processes that map it: forked
//! workers, or the backends of a database that all map its shared buffers,
//! count their shared memory once instead of once per process. A process whose
//! PSS cannot be read counts its RSS. Elsewhere only the first PID is measured.

#[cfg(target_os = "linux")]
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::time::Instant;

/// One sample of a tree.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TreeStats {
    /// Percent of one CPU core, summed over the tree.
    pub cpu: f32,
    /// Memory in bytes: RSS of a single process, the sum of PSS of a tree.
    pub mem: u64,
    /// Processes in the tree, the first one included.
    pub procs: u32,
    pub root_cpu: f32,
    pub root_mem: u64,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy)]
struct Entry {
    pid: u32,
    ppid: u32,
    pgrp: u32,
    /// Start time in clock ticks after boot: tells a reused PID apart.
    start: u64,
    /// User plus system time, clock ticks.
    ticks: u64,
    rss_pages: u64,
}

/// Reads the process table once per tick and answers for any tree in it.
pub struct Sampler {
    #[cfg(target_os = "linux")]
    linux: Linux,
    #[cfg(not(target_os = "linux"))]
    sys: sysinfo::System,
}

#[cfg(target_os = "linux")]
struct Linux {
    entries: Vec<Entry>,
    /// Index into `entries` by PID.
    by_pid: HashMap<u32, usize>,
    children: HashMap<u32, Vec<usize>>,
    /// CPU percent of each entry over the last interval.
    cpu: Vec<f32>,
    /// (start, ticks) of the previous pass, by PID.
    prev: HashMap<u32, (u64, u64)>,
    prev_at: Option<Instant>,
    page_size: u64,
    clock_ticks: f64,
    buf: String,
    /// PSS of processes in trees of several, by PID: (start, read at, bytes).
    /// Reading it walks the page tables of the process, a few hundred
    /// microseconds for a database backend, so it is read again only after
    /// [`PSS_EVERY`]; memory moves slowly next to CPU.
    pss: HashMap<u32, (u64, Instant, u64)>,
}

/// How long a PSS reading of one process is used.
#[cfg(target_os = "linux")]
const PSS_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

impl Default for Sampler {
    fn default() -> Self {
        Self::new()
    }
}

impl Sampler {
    pub fn new() -> Self {
        #[cfg(target_os = "linux")]
        {
            // SAFETY: sysconf has no preconditions.
            let (page, tck) = unsafe {
                (
                    libc::sysconf(libc::_SC_PAGESIZE),
                    libc::sysconf(libc::_SC_CLK_TCK),
                )
            };
            Sampler {
                linux: Linux {
                    entries: Vec::new(),
                    by_pid: HashMap::new(),
                    children: HashMap::new(),
                    cpu: Vec::new(),
                    prev: HashMap::new(),
                    prev_at: None,
                    page_size: if page > 0 { page as u64 } else { 4096 },
                    clock_ticks: if tck > 0 { tck as f64 } else { 100.0 },
                    buf: String::with_capacity(512),
                    pss: HashMap::new(),
                },
            }
        }
        #[cfg(not(target_os = "linux"))]
        Sampler {
            sys: sysinfo::System::new(),
        }
    }

    /// Takes a new sample of every process.
    pub fn refresh(&mut self) {
        #[cfg(target_os = "linux")]
        self.linux.refresh();
    }

    /// The tree of `root` in the last sample; `None` if `root` is not in it.
    pub fn tree(&mut self, root: u32) -> Option<TreeStats> {
        #[cfg(target_os = "linux")]
        {
            self.linux.tree(root)
        }
        #[cfg(not(target_os = "linux"))]
        {
            use sysinfo::{Pid, ProcessRefreshKind};
            let pid = Pid::from_u32(root);
            self.sys
                .refresh_process_specifics(pid, ProcessRefreshKind::new().with_cpu().with_memory());
            let p = self.sys.process(pid)?;
            Some(TreeStats {
                cpu: p.cpu_usage(),
                mem: p.memory(),
                procs: 1,
                root_cpu: p.cpu_usage(),
                root_mem: p.memory(),
            })
        }
    }

    /// Reads the first PID of a tree on its own, for a process started since
    /// the last sample (no CPU figure yet).
    pub fn root_only(&mut self, root: u32) -> Option<TreeStats> {
        #[cfg(target_os = "linux")]
        {
            let e = self.linux.read_stat(root)?;
            let mem = e.rss_pages * self.linux.page_size;
            Some(TreeStats {
                cpu: 0.0,
                mem,
                procs: 1,
                root_cpu: 0.0,
                root_mem: mem,
            })
        }
        #[cfg(not(target_os = "linux"))]
        self.tree(root)
    }
}

/// Owner of a process, as a user id.
pub fn uid_of(pid: u32) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(format!("/proc/{pid}"))
            .ok()
            .map(|m| m.uid())
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        None
    }
}

/// Fields of `/proc/PID/stat` after the command name.
#[cfg(target_os = "linux")]
fn parse_stat(pid: u32, text: &str) -> Option<Entry> {
    // The name is in parentheses and may itself contain them.
    let rest = &text[text.rfind(')')? + 1..];
    let mut f = rest.split_ascii_whitespace();
    let mut nth = |n: usize| f.nth(n).and_then(|v| v.parse::<u64>().ok());
    // After the name: state ppid pgrp session tty tpgid flags minflt cminflt
    // majflt cmajflt utime stime cutime cstime priority nice threads
    // itrealvalue starttime vsize rss.
    let ppid = nth(1)?;
    let pgrp = nth(0)?;
    let utime = nth(8)?;
    let stime = nth(0)?;
    let start = nth(6)?;
    let rss = nth(1)?;
    Some(Entry {
        pid,
        ppid: ppid as u32,
        pgrp: pgrp as u32,
        start,
        ticks: utime + stime,
        rss_pages: rss,
    })
}

#[cfg(target_os = "linux")]
impl Linux {
    fn read_stat(&mut self, pid: u32) -> Option<Entry> {
        use std::io::Read;
        self.buf.clear();
        let mut file = std::fs::File::open(format!("/proc/{pid}/stat")).ok()?;
        file.read_to_string(&mut self.buf).ok()?;
        parse_stat(pid, &self.buf)
    }

    fn refresh(&mut self) {
        let now = Instant::now();
        let elapsed = self
            .prev_at
            .map(|t| now.duration_since(t).as_secs_f64())
            .filter(|s| *s > 0.0);
        self.entries.clear();
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return;
        };
        for entry in dir.flatten() {
            let name = entry.file_name();
            let Some(pid) = name.to_str().and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            // Gone between the listing and the read: skip it.
            if let Some(e) = self.read_stat(pid) {
                self.entries.push(e);
            }
        }
        self.by_pid.clear();
        self.children.clear();
        self.cpu.clear();
        let mut prev = HashMap::with_capacity(self.entries.len());
        for (i, e) in self.entries.iter().enumerate() {
            self.by_pid.insert(e.pid, i);
            self.children.entry(e.ppid).or_default().push(i);
            let cpu = match (self.prev.get(&e.pid), elapsed) {
                (Some(&(start, ticks)), Some(secs)) if start == e.start => {
                    let used = e.ticks.saturating_sub(ticks) as f64 / self.clock_ticks;
                    (used / secs * 100.0) as f32
                }
                // New since the last pass: measured from the next one on.
                _ => 0.0,
            };
            self.cpu.push(cpu);
            prev.insert(e.pid, (e.start, e.ticks));
        }
        self.prev = prev;
        self.prev_at = Some(now);
        let prev = &self.prev;
        self.pss
            .retain(|pid, (start, _, _)| prev.get(pid).is_some_and(|(s, _)| s == start));
    }

    fn tree(&mut self, root: u32) -> Option<TreeStats> {
        let &first = self.by_pid.get(&root)?;
        let mut members = vec![first];
        let mut seen = std::collections::HashSet::from([first]);
        // Descendants, breadth first.
        let mut i = 0;
        while i < members.len() {
            let pid = self.entries[members[i]].pid;
            for &child in self
                .children
                .get(&pid)
                .map(Vec::as_slice)
                .unwrap_or_default()
            {
                if seen.insert(child) {
                    members.push(child);
                }
            }
            i += 1;
        }
        // Group members that left the tree (double fork, reparented to init).
        for (j, e) in self.entries.iter().enumerate() {
            if e.pgrp == root && seen.insert(j) {
                members.push(j);
            }
        }
        let several = members.len() > 1;
        let mut stats = TreeStats::default();
        for &m in &members {
            let rss = self.entries[m].rss_pages * self.page_size;
            let mem = if several {
                self.pss_of(self.entries[m]).unwrap_or(rss)
            } else {
                rss
            };
            if m == first {
                stats.root_cpu = self.cpu[m];
                stats.root_mem = mem;
            }
            stats.cpu += self.cpu[m];
            stats.mem += mem;
            stats.procs += 1;
        }
        Some(stats)
    }

    /// PSS of a process, read again once the last reading is [`PSS_EVERY`] old.
    fn pss_of(&mut self, e: Entry) -> Option<u64> {
        let now = Instant::now();
        if let Some(&(start, at, bytes)) = self.pss.get(&e.pid)
            && start == e.start
            && now.duration_since(at) < PSS_EVERY
        {
            return Some(bytes);
        }
        let bytes = self.read_pss(e.pid)?;
        self.pss.insert(e.pid, (e.start, now, bytes));
        Some(bytes)
    }

    /// Proportional set size of `pid` in bytes, from `/proc/PID/smaps_rollup`
    /// (Linux 4.14 and later); `None` when it cannot be read.
    fn read_pss(&mut self, pid: u32) -> Option<u64> {
        use std::io::Read;
        self.buf.clear();
        let mut file = std::fs::File::open(format!("/proc/{pid}/smaps_rollup")).ok()?;
        file.read_to_string(&mut self.buf).ok()?;
        parse_pss(&self.buf)
    }
}

/// The `Pss:` line of `smaps_rollup`, in bytes.
#[cfg(target_os = "linux")]
fn parse_pss(text: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.starts_with("Pss:"))?;
    let kb = line["Pss:".len()..]
        .split_ascii_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?;
    Some(kb * 1024)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn stat_lines_parse_even_with_odd_names() {
        let line = "4242 (my (odd) app) S 1 4242 4242 0 -1 4194560 100 0 0 0 250 50 3 4 20 0 1 0 98765 10000000 777 18446744073709551615";
        let e = parse_stat(4242, line).unwrap();
        assert_eq!(
            (e.ppid, e.pgrp, e.ticks, e.start, e.rss_pages),
            (1, 4242, 300, 98765, 777)
        );
        assert!(parse_stat(1, "1 (x) S").is_none());
    }

    #[test]
    fn a_tree_holds_children_and_its_group() {
        let me = std::process::id();
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        let mut s = Sampler::new();
        // Spawn returns as exec begins, before the new image has any pages.
        for _ in 0..100 {
            if s.root_only(child.id()).is_some_and(|t| t.mem > 0) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        s.refresh();
        let tree = s.tree(me).unwrap();
        assert!(tree.procs >= 2, "{tree:?}");
        assert!(tree.mem > tree.root_mem && tree.root_mem > 0, "{tree:?}");
        assert!(s.tree(u32::MAX).is_none());
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn the_pss_line_is_read_in_bytes() {
        let text = "55d0c0de0000-7ffd1234000 ---p 00000000 00:00 0  [rollup]\n\
                    Rss:               12345 kB\n\
                    Pss:                4321 kB\n\
                    Pss_Anon:           1000 kB\n";
        assert_eq!(parse_pss(text), Some(4321 * 1024));
        assert_eq!(parse_pss("Rss: 1 kB\n"), None);
    }

    /// Four processes that all touch one shared 32 MiB mapping, like the
    /// backends of a database over its shared buffers: their RSS adds up to
    /// 128 MiB, but the tree takes about 32.
    #[test]
    fn shared_memory_of_a_tree_counts_once() {
        const SIZE: usize = 32 << 20;
        // SAFETY: a fresh anonymous mapping, checked for failure.
        let map = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                SIZE,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        assert_ne!(map, libc::MAP_FAILED);
        let touch = |p: *mut libc::c_void| {
            for off in (0..SIZE).step_by(4096) {
                // SAFETY: inside the mapping made above.
                unsafe { std::ptr::write_volatile((p as *mut u8).add(off), 1) };
            }
        };
        // SAFETY: after fork the child only touches memory and calls
        // async-signal-safe libc functions until it is killed.
        let leader = unsafe { libc::fork() };
        assert!(leader >= 0);
        if leader == 0 {
            unsafe {
                libc::setpgid(0, 0);
                for _ in 0..3 {
                    if libc::fork() == 0 {
                        break;
                    }
                }
                touch(map);
                loop {
                    libc::pause();
                }
            }
        }
        let leader = leader as u32;
        let mut s = Sampler::new();
        let mut rss_sum = 0;
        let mut tree = None;
        for _ in 0..300 {
            s.refresh();
            let members: Vec<&Entry> = s
                .linux
                .entries
                .iter()
                .filter(|e| e.pgrp == leader)
                .collect();
            rss_sum = members
                .iter()
                .map(|e| e.rss_pages * s.linux.page_size)
                .sum::<u64>();
            if members.len() == 4 && rss_sum >= 4 * SIZE as u64 {
                tree = s.tree(leader);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // SAFETY: the group made by the leader above.
        unsafe {
            libc::kill(-(leader as i32), libc::SIGKILL);
            libc::waitpid(leader as i32, std::ptr::null_mut(), 0);
            libc::munmap(map, SIZE);
        }
        let tree = tree.unwrap_or_else(|| panic!("the tree never filled; rss {rss_sum}"));
        assert_eq!(tree.procs, 4, "{tree:?}");
        assert!(tree.mem >= SIZE as u64, "{tree:?}");
        assert!(tree.mem < 2 * SIZE as u64, "{tree:?}, rss {rss_sum}");
        assert!(tree.root_mem < SIZE as u64, "{tree:?}");
    }
}
