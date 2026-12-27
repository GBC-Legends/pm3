use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use sysinfo::{Uid, Users};

/// How long the user list (`/etc/passwd` and friends) is trusted.
const USERS_TTL: Duration = Duration::from_secs(60);

struct Cache {
    users: Users,
    read_at: Instant,
}

static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

/// Name of the account `uid`. The user list is read at most once a minute,
/// and again on a miss so a newly created account shows up at once.
pub fn username_by_user_id(uid: &Uid) -> Option<String> {
    let cache = CACHE.get_or_init(|| {
        Mutex::new(Cache {
            users: Users::new_with_refreshed_list(),
            read_at: Instant::now(),
        })
    });
    // A panic elsewhere while holding the lock must not take this down too.
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    let stale = cache.read_at.elapsed() >= USERS_TTL;
    let known = cache.users.get_user_by_id(uid).is_some();
    if stale || (!known && cache.read_at.elapsed() >= Duration::from_secs(1)) {
        cache.users.refresh_list();
        cache.read_at = Instant::now();
    }
    cache
        .users
        .get_user_by_id(uid)
        .map(|u| u.name().to_string())
}
