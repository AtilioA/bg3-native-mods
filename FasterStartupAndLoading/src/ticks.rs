//! The game limits its client and server loops to a fixed number of ticks per second, also while a loading step is
//! only waiting for a number of ticks. This makes ticks much shorter for exactly those steps.

use core::{ffi::c_void, mem};
use std::sync::{
    OnceLock,
    atomic::{AtomicI64, AtomicUsize, Ordering},
};

use crate::{
    game::Build,
    patch::{self, Redirect},
    state::{client_state, client_waits, server_works},
};

/// `void (Limiter*)`: waits for the rest of the tick.
type Limit = unsafe extern "system" fn(*mut c_void);

/// `i64`: microseconds per tick.
const PERIOD: usize = 0x18;
/// Not 0: the limiter then skips measuring time as well, so fades never end and the load hangs.
const SHORT: i64 = 2000;

static LIMIT_AT: AtomicUsize = AtomicUsize::new(0);
/// The periods to go back to, 0 if they were never changed.
static SERVER_NORMAL: AtomicI64 = AtomicI64::new(0);
static CLIENT_NORMAL: AtomicI64 = AtomicI64::new(0);
static FIRST_LIFT: OnceLock<()> = OnceLock::new();

/// Which loops to lift the limit for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Loops {
    pub(crate) server: bool,
    pub(crate) client: bool,
}

/// # Safety
/// `base` must be the executable matching `build`, and its code must not have started.
pub(crate) unsafe fn install(base: usize, build: &Build, loops: Loops) -> Result<(), patch::Error> {
    let (limit_fn, server_call, client_call) = build.ticks;
    LIMIT_AT.store(base.wrapping_add(limit_fn), Ordering::Relaxed);
    let call = |at: usize, hook: Limit| Redirect {
        at: base.wrapping_add(at),
        expected: base.wrapping_add(limit_fn),
        replacement: hook as usize,
    };
    let mut calls = Vec::new();
    if loops.server {
        calls.push(call(server_call, server));
    }
    if loops.client {
        calls.push(call(client_call, client));
    }
    // SAFETY: same signature (caller for the rest).
    unsafe { patch::redirect(&calls) }
}

unsafe extern "system" fn server(limiter: *mut c_void) {
    // SAFETY: the game's own call.
    unsafe { limit(limiter, server_works(client_state()), &SERVER_NORMAL) }
}

unsafe extern "system" fn client(limiter: *mut c_void) {
    // SAFETY: the game's own call.
    unsafe { limit(limiter, client_waits(client_state()), &CLIENT_NORMAL) }
}

/// # Safety
/// `limiter` must be the game's limiter of the calling thread.
unsafe fn limit(limiter: *mut c_void, lift: bool, normal: &AtomicI64) {
    let function = LIMIT_AT.load(Ordering::Relaxed);
    // SAFETY: the unmodified function of the supported build; the period is an aligned field of the limiter.
    unsafe {
        set_period(AtomicI64::from_ptr(limiter.byte_add(PERIOD).cast()), lift, normal);
        mem::transmute::<usize, Limit>(function)(limiter);
    }
}

/// Sets the period for this tick. It has to stay until the next one: after the limiter, the loop compares the time
/// since the last tick with the period again, and does nothing if it is too early. Other threads set the period too;
/// what they set becomes the new normal one.
fn set_period(period: &AtomicI64, lift: bool, normal: &AtomicI64) {
    let now = period.load(Ordering::Relaxed);
    let (new, lifting) = match (lift, now) {
        (true, now) if now > SHORT => (SHORT, true),
        (false, SHORT) => (normal.load(Ordering::Relaxed), false),
        _ => return,
    };
    if lifting {
        normal.store(now, Ordering::Relaxed);
    }
    // If another thread was faster, the next tick handles its value.
    if new != 0
        && period
            .compare_exchange(now, new, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        && lifting
        && FIRST_LIFT.set(()).is_ok()
    {
        crate::log(format_args!("uncap: works, first {now} -> {new} us per tick"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_to_the_normal_period() {
        let (period, normal) = (AtomicI64::new(33_333), AtomicI64::new(0));
        let tick = |lift| {
            set_period(&period, lift, &normal);
            period.load(Ordering::Relaxed)
        };
        assert_eq!(
            [false, true, true, false, false].map(tick),
            [33_333, SHORT, SHORT, 33_333, 33_333]
        );
        // Set by the game in between.
        assert_eq!(tick(true), SHORT);
        period.store(16_666, Ordering::Relaxed);
        assert_eq!([true, false].map(tick), [SHORT, 16_666]);
        period.store(0, Ordering::Relaxed);
        assert_eq!([true, false].map(tick), [0, 0], "the game's own \"no limit\" stays");
    }

    #[test]
    fn leaves_an_unknown_short_period_alone() {
        let (period, normal) = (AtomicI64::new(SHORT), AtomicI64::new(0));
        set_period(&period, false, &normal);
        assert_eq!(period.load(Ordering::Relaxed), SHORT);
    }
}
