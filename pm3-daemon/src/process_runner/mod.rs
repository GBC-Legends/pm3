pub mod apply;
pub mod env_file;
pub mod health;
pub mod jobs;
pub mod pm3_process;
pub mod ports;
pub mod proc_tree;
pub mod projects;
pub mod runner;

mod idx {

    use std::sync::atomic::{AtomicU64, Ordering};

    pub static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    pub fn alloc_id() -> u64 {
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    }

    /// Makes sure `alloc_id` never hands out `id` (kept from a saved config).
    pub fn reserve(id: u64) {
        NEXT_ID.fetch_max(id.saturating_add(1), Ordering::Relaxed);
    }
}

/// The key of instance `k` of entity `id`: logs and metrics are kept under
/// it. Instance 0 shares the entity's id, so a process that becomes a
/// cluster keeps its history.
pub fn instance_key(id: u64, k: u32) -> u64 {
    if k == 0 {
        id
    } else {
        id | (u64::from(k) << 40)
    }
}
