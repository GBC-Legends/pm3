pub mod apply;
pub mod env_file;
pub mod pm3_process;
pub mod proc_tree;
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
