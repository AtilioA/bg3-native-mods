//! Threads of other DLLs that end while the game starts.

use core::{ffi::c_void, ptr};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{Game, patch};

type Callback = unsafe extern "system" fn(*mut c_void, u32, *mut c_void);

static CLEANUP: AtomicUsize = AtomicUsize::new(0);
static ALLOCATOR: AtomicUsize = AtomicUsize::new(0);

/// Windows calls the game's cleanup for each ending thread. It creates the game's allocator if there is none yet, with
/// a lock that may not be ready and while the main thread may be creating the allocator too.
///
/// # Safety
/// `game` must be verified.
pub(crate) unsafe fn install(game: &Game) -> Result<(), patch::Error> {
    let Game { base, build, .. } = *game;
    let (entry, cleanup, allocator) = build.threads;
    let cleanup = base.wrapping_add(cleanup);
    CLEANUP.store(cleanup, Ordering::Release);
    ALLOCATOR.store(base.wrapping_add(allocator), Ordering::Release);
    let new = ended as *const () as usize;
    // SAFETY: an entry of the executable's list of thread callbacks; `ended` has the same signature.
    unsafe { patch::replace(&[(base.wrapping_add(entry), &cleanup.to_le_bytes(), &new.to_le_bytes())]) }
}

/// Without an allocator, the thread has nothing of the game to clean up.
unsafe extern "system" fn ended(module: *mut c_void, reason: u32, reserved: *mut c_void) {
    // SAFETY: both are set before this can be called, and belong to the executable, which stays loaded.
    unsafe {
        if ptr::read_volatile(ALLOCATOR.load(Ordering::Acquire) as *const usize) != 0 {
            function!(CLEANUP.load(Ordering::Acquire) => Callback)(module, reason, reserved);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static CALLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "system" fn count(_: *mut c_void, reason: u32, _: *mut c_void) {
        CALLS.fetch_add(reason as usize, Ordering::Relaxed);
    }

    #[test]
    fn cleans_up_only_with_an_allocator() {
        let allocator = AtomicUsize::new(0);
        CLEANUP.store(count as *const () as usize, Ordering::Release);
        ALLOCATOR.store(allocator.as_ptr() as usize, Ordering::Release);
        // SAFETY: both point to live test data.
        unsafe {
            ended(ptr::null_mut(), 3, ptr::null_mut());
            assert_eq!(CALLS.load(Ordering::Relaxed), 0);
            allocator.store(1, Ordering::Relaxed);
            ended(ptr::null_mut(), 3, ptr::null_mut());
        }
        assert_eq!(CALLS.load(Ordering::Relaxed), 3);
    }
}
