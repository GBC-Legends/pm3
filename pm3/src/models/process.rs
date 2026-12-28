#[derive(Debug, Clone)]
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
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProcessStatus {
    Running,
    Stopped,
    Exited,
    /// Exited; the daemon restarts it after a back-off delay.
    Restarting,
    /// Kept crashing; the daemon gave up restarting it.
    Errored,
}
