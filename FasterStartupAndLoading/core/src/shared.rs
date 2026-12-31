//! State that several threads change without a lock. Loom runs this same file, see `verification/loom`.

use std::sync::PoisonError;

use super::sync::{
    Condvar, Mutex, MutexGuard,
    atomic::{AtomicI32, AtomicI64, AtomicU64, AtomicUsize, Ordering},
};

/// Locks the state, also after a panic of another thread.
pub fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Changes the state and wakes all threads in [`wait`], because each may wait for something else.
pub fn change<T>(state: &Mutex<T>, changed: &Condvar, edit: impl FnOnce(&mut T)) {
    edit(&mut lock(state));
    changed.notify_all();
}

/// Waits until the state is `ready`. Every edit that can make it so must go through [`change`].
pub fn wait<T>(state: &Mutex<T>, changed: &Condvar, ready: impl Fn(&T) -> bool) {
    let mut now = lock(state);
    while !ready(&now) {
        now = changed.wait(now).unwrap_or_else(PoisonError::into_inner);
    }
}

/// Microseconds per tick while the limit is lifted. Not 0: the limiter then skips measuring time as well, so fades
/// never end and the load hangs.
pub const SHORT: i64 = 2000;

/// Sets the period for this tick. It has to stay until the next one: after the limiter, the loop compares the time
/// since the last tick with the period again, and does nothing if it is too early. Other threads set the period too;
/// what they set becomes the new normal one. Returns the period that this lifted, if it did.
pub fn set_period(period: &AtomicI64, lift: bool, normal: &AtomicI64) -> Option<i64> {
    let now = period.load(Ordering::Relaxed);
    let (new, lifting) = match (lift, now) {
        (true, now) if now > SHORT => (SHORT, true),
        (false, SHORT) => (normal.load(Ordering::Relaxed), false),
        _ => return None,
    };
    if lifting {
        normal.store(now, Ordering::Relaxed);
    }
    // If another thread was faster, the next tick handles its value.
    let set = new != 0
        && period
            .compare_exchange(now, new, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok();
    (set && lifting).then_some(now)
}

/// Keeps an entry the caller is a user of, unless `place` has one. A kept entry has one more user, so it stays.
pub fn keep(place: &AtomicU64, entry: u64, users: &AtomicI32) -> bool {
    if place.load(Ordering::Relaxed) != 0 {
        return false;
    }
    users.fetch_add(1, Ordering::Relaxed);
    let kept = place
        .compare_exchange(0, entry, Ordering::Release, Ordering::Relaxed)
        .is_ok();
    if !kept {
        // Another thread was faster. The caller still is a user, so this is never the last one.
        users.fetch_sub(1, Ordering::Relaxed);
    }
    kept
}

/// How often the game has something open.
pub struct Users(AtomicUsize);

impl Users {
    /// That many users.
    #[must_use]
    pub fn new(count: usize) -> Self {
        Self(AtomicUsize::new(count))
    }

    /// One user more.
    pub fn add(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    /// One user less. The game can close something twice, also from two threads at once.
    pub fn remove(&self) {
        let mut count = self.0.load(Ordering::Relaxed);
        while let Some(fewer) = count.checked_sub(1) {
            match self
                .0
                .compare_exchange_weak(count, fewer, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => return,
                Err(now) => count = now,
            }
        }
    }

    /// Whether anyone uses it.
    #[must_use]
    pub fn any(&self) -> bool {
        self.0.load(Ordering::Relaxed) != 0
    }
}
