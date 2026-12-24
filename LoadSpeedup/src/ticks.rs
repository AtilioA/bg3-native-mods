//! The game limits its client and server loops to a fixed number of ticks per second, also while a loading step is
//! only waiting for a number of ticks. This makes ticks much shorter for exactly those steps.

use core::{ffi::c_void, mem, ptr};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

use crate::patch::{self, Redirect};

/// `void (Limiter*)`: waits for the rest of the tick.
type Limit = unsafe extern "system" fn(*mut c_void);

const LIMIT: usize = 0x412_2c60;
const SERVER_CALL: usize = 0x5e_4ed7;
const CLIENT_CALL: usize = 0x3f7_75c9;
/// Global pointer to the client, its state machine, and the state in that.
const CLIENT: usize = 0x5fd_b270;
const CLIENT_MACHINE: usize = 0x90;
const CLIENT_STATE: usize = 0x08;
/// `i64`: microseconds per tick.
const PERIOD: usize = 0x18;
/// Not 0: the limiter then skips measuring time as well, so fades never end and the load hangs.
const SHORT: i64 = 2000;

static BASE: AtomicUsize = AtomicUsize::new(0);
/// The periods to go back to, 0 if they were never changed.
static SERVER_NORMAL: AtomicI64 = AtomicI64::new(0);
static CLIENT_NORMAL: AtomicI64 = AtomicI64::new(0);

/// Which loops to lift the limit for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Loops {
    pub(crate) server: bool,
    pub(crate) client: bool,
}

/// # Safety
/// `base` must be the supported executable, and its code must not have started.
pub(crate) unsafe fn install(base: usize, loops: Loops) -> Result<(), patch::Error> {
    BASE.store(base, Ordering::Relaxed);
    let call = |at: usize, hook: Limit| Redirect {
        at: base.wrapping_add(at),
        expected: base.wrapping_add(LIMIT),
        replacement: hook as usize,
    };
    let mut calls = Vec::new();
    if loops.server {
        calls.push(call(SERVER_CALL, server));
    }
    if loops.client {
        calls.push(call(CLIENT_CALL, client));
    }
    // SAFETY: same signature (caller for the rest).
    unsafe { patch::redirect(&calls) }
}

/// The client's game state, 0 if there is none yet.
fn client_state() -> u32 {
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the global of the supported build. The client and its state machine live until the game exits.
    unsafe {
        let client = ptr::read_volatile(base.wrapping_add(CLIENT) as *const usize);
        if client == 0 {
            return 0;
        }
        let machine = ptr::read_volatile(client.wrapping_add(CLIENT_MACHINE) as *const usize);
        if machine == 0 {
            return 0;
        }
        ptr::read_volatile(machine.wrapping_add(CLIENT_STATE) as *const u32)
    }
}

/// The client only waits: network setup, Idle, `LoadMenu`, `SwapLevel`, the unload steps, `PrepareRunning`,
/// `StartLoading`, `StopLoading`, `StartServer`.
const fn client_waits(state: u32) -> bool {
    matches!(state, 3..=6 | 9 | 13..=15 | 17 | 22..=24)
}

/// As above, and `LoadLevel` and `LoadSession`, where the client waits for the server.
const fn server_works(state: u32) -> bool {
    client_waits(state) || matches!(state, 10 | 12)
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
    let function = BASE.load(Ordering::Relaxed).wrapping_add(LIMIT);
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
    {
        crate::log(format_args!("uncap: {now} -> {new} us per tick"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_lifts_the_limit_in_the_menu_or_in_play() {
        // Menu, Paused, Running, Disconnect, Join, Save, Movie, Lobby.
        for state in [0, 7, 16, 18, 19, 20, 21, 25, 28] {
            assert!(!client_waits(state) && !server_works(state), "{state}");
        }
        assert!(server_works(12) && !client_waits(12));
    }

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
