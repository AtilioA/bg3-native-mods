//! Logic that needs neither Windows nor the game. Miri, Kani and Loom can run all of it.

#![cfg_attr(not(test), forbid(unsafe_code))]

pub mod gts;

#[cfg(test)]
pub(crate) mod alloc_stats {
    #![allow(
        clippy::arithmetic_side_effects,
        reason = "test-only allocator accounting uses allocation sizes"
    )]
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub(crate) struct Counting;

    static CURRENT: AtomicUsize = AtomicUsize::new(0);
    static PEAK: AtomicUsize = AtomicUsize::new(0);

    fn add(size: usize) {
        let now = CURRENT.fetch_add(size, Ordering::Relaxed) + size;
        let mut peak = PEAK.load(Ordering::Relaxed);
        while now > peak {
            match PEAK.compare_exchange_weak(peak, now, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break,
                Err(actual) => peak = actual,
            }
        }
    }

    fn sub(size: usize) {
        CURRENT.fetch_sub(size, Ordering::Relaxed);
    }

    pub(crate) fn start() -> (usize, usize) {
        let live = CURRENT.load(Ordering::Relaxed);
        PEAK.store(live, Ordering::Relaxed);
        (live, live)
    }

    pub(crate) fn finish(live_at_start: usize) -> (usize, usize) {
        let peak = PEAK.load(Ordering::Relaxed);
        let live = CURRENT.load(Ordering::Relaxed);
        (peak.saturating_sub(live_at_start), live.saturating_sub(live_at_start))
    }

    // SAFETY: each method forwards to the system allocator unchanged and only adjusts counters.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            // SAFETY: the caller of GlobalAlloc::alloc provides a valid layout.
            let ptr = unsafe { System.alloc(layout) };
            if !ptr.is_null() {
                add(layout.size());
            }
            ptr
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            sub(layout.size());
            // SAFETY: ptr and layout come from the caller of GlobalAlloc::dealloc.
            unsafe { System.dealloc(ptr, layout) };
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            // SAFETY: ptr, layout and new_size come from the caller of GlobalAlloc::realloc.
            let new_ptr = unsafe { System.realloc(ptr, layout, new_size) };
            if !new_ptr.is_null() {
                if new_size >= layout.size() {
                    add(new_size - layout.size());
                } else {
                    sub(layout.size() - new_size);
                }
            }
            new_ptr
        }
    }
}

#[cfg(test)]
#[global_allocator]
static GLOBAL_ALLOCATOR: alloc_stats::Counting = alloc_stats::Counting;
