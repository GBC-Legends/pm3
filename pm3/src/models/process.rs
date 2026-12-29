#[derive(Debug, Clone, Default)]
pub struct PmProcessStatusInfo {
    pub id: u64,
    pub name: String,
    pub status: ProcessStatus,

    pub pid: Option<u32>,
    pub uptime: Option<u64>,
    pub cpu: Option<f32>,
    pub mem: Option<u64>,
    pub user: Option<String>,
    pub exit_code: Option<i32>,
    /// Automatic restarts since the process was started by hand.
    pub restarts: u32,
    /// Exit code of the previous run (also while the process runs again).
    pub last_exit: Option<i32>,
    /// Processes in its tree, the first one included.
    pub procs: Option<u32>,
    /// process, job or cluster.
    pub kind: Kind,
    pub project: Option<String>,
    /// The project file.
    pub file: Option<String>,
    /// Instance k of a cluster, and how many it has.
    pub instance: Option<u32>,
    pub instances: u32,
    /// The port it gets (an instance's own).
    pub port: Option<u16>,
    /// The cluster's first port, for its range.
    pub base_port: Option<u16>,
    /// Whether it should run.
    pub active: bool,
    /// starting, healthy or unhealthy; `None` without a health check.
    pub health: Option<String>,
    /// The instances its project file says, when that differs (after `pm3 scale`).
    pub declared: Option<u32>,
    /// A job's last run: ok, failed or running; `None`: never ran.
    pub job_last: Option<String>,
    /// When the last run started (Unix seconds).
    pub job_at: Option<u64>,
    /// When it runs next (Unix seconds).
    pub job_next: Option<i64>,
    /// A database's backup blocks.
    pub backups: Vec<BackupRow>,
}

/// One backup block of a database, as `pm3 ls` shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackupRow {
    /// `None`: the unnamed block.
    pub name: Option<String>,
    /// ok or failed; `None`: it has not run.
    pub last: Option<String>,
    pub at: Option<u64>,
    pub next: Option<i64>,
    /// The `to` the last run reached, of how many.
    pub sent: (u32, u32),
}

impl BackupRow {
    /// `shop-db,ok,1798000000,1798100000,1/2` (after `bk=`).
    pub fn parse(v: &str) -> Self {
        let f: Vec<&str> = v.split(',').collect();
        let get = |i: usize| f.get(i).copied().filter(|s| !s.is_empty());
        let (ok, total) = get(4)
            .and_then(|s| s.split_once('/'))
            .map(|(a, b)| (a.parse().unwrap_or(0), b.parse().unwrap_or(0)))
            .unwrap_or((0, 0));
        BackupRow {
            name: get(0).map(str::to_string),
            last: get(1).map(str::to_string),
            at: get(2).and_then(|s| s.parse().ok()),
            next: get(3).and_then(|s| s.parse().ok()),
            sent: (ok, total),
        }
    }

    pub fn label(&self) -> String {
        match &self.name {
            Some(n) => format!("backup:{n}"),
            None => "backup".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Process,
    Job,
    Cluster,
    Database,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Process => "process",
            Kind::Job => "job",
            Kind::Cluster => "cluster",
            Kind::Database => "database",
        }
    }
}

impl PmProcessStatusInfo {
    /// `web` or `web:2`.
    pub fn display_name(&self) -> String {
        match self.instance {
            Some(k) => format!("{}:{k}", self.name),
            None => self.name.clone(),
        }
    }
    /// `2` or `2:0`.
    pub fn id_label(&self) -> String {
        match self.instance {
            Some(k) => format!("{}:{k}", self.id),
            None => self.id.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum ProcessStatus {
    Running,
    #[default]
    Stopped,
    Exited,
    /// Exited; the daemon restarts it after a back-off delay.
    Restarting,
    /// Kept crashing; the daemon gave up restarting it.
    Errored,
    /// A database without a process (sqlite): its file is there.
    Ready,
}

impl ProcessStatus {
    /// Running, or a database file that is ready.
    pub fn is_up(&self) -> bool {
        matches!(self, ProcessStatus::Running | ProcessStatus::Ready)
    }
}
