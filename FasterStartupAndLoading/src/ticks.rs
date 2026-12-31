//! The game limits its client and server loops to a fixed number of ticks per second, also while a loading step is
//! only waiting for a number of ticks. This makes ticks much shorter for exactly those steps.

use core::ffi::c_void;
use std::sync::{
    OnceLock,
    atomic::{AtomicI64, AtomicUsize, Ordering},
};

use mod_core::shared::{SHORT, set_period};

use crate::{
    Game,
    patch::{self, Redirect},
    state::{client_state, client_waits, fast_travel_waiting, server_works},
};

/// `void (Limiter*)`: waits for the rest of the tick.
type Limit = unsafe extern "system" fn(*mut c_void);

/// `i64`: microseconds per tick.
const PERIOD: usize = 0x18;

static LIMIT_AT: AtomicUsize = AtomicUsize::new(0);
/// The periods of server and client to go back to, 0 if they were never changed. A debug build exports them: after a
/// reload in a loading screen, only the first copy knows them.
#[cfg_attr(feature = "debug-tools", unsafe(no_mangle))]
static UNCAP_PERIODS: [AtomicI64; 2] = [const { AtomicI64::new(0) }; 2];
#[cfg(feature = "debug-tools")]
static FIRST_PERIODS: OnceLock<&'static [AtomicI64; 2]> = OnceLock::new();
static FIRST_LIFT: OnceLock<()> = OnceLock::new();

#[cfg(feature = "debug-tools")]
fn periods() -> &'static [AtomicI64; 2] {
    use windows_sys::{
        Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
        w,
    };
    FIRST_PERIODS.get_or_init(|| {
        // SAFETY: only this mod exports the name, always with this type, and no copy is ever unloaded.
        unsafe {
            let first = GetModuleHandleW(w!("FasterStartupAndLoading.dll"));
            GetProcAddress(first, c"UNCAP_PERIODS".as_ptr().cast())
                .map_or(&UNCAP_PERIODS, |periods| &*(periods as *const [AtomicI64; 2]))
        }
    })
}

#[cfg(not(feature = "debug-tools"))]
const fn periods() -> &'static [AtomicI64; 2] {
    &UNCAP_PERIODS
}

/// Which loops to lift the limit for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Loops {
    pub(crate) server: bool,
    pub(crate) client: bool,
}

/// Fails only if no loop works.
///
/// # Safety
/// `game` must be verified.
pub(crate) unsafe fn install(game: &Game) -> Result<(), patch::Error> {
    let Game { base, build, .. } = *game;
    let loops = game.config.uncap;
    let (limit_fn, server_call, client_call) = build.ticks;
    LIMIT_AT.store(base.wrapping_add(limit_fn), Ordering::Relaxed);
    let _ = periods();
    let mut result = None;
    // A mod that owns the server limiter must not disable client loading.
    for (enabled, site, hook, name) in [
        (loops.client, client_call, client as Limit, "client"),
        (loops.server, server_call, server, "server"),
    ] {
        if !enabled {
            continue;
        }
        let call = Redirect {
            at: base.wrapping_add(site),
            expected: base.wrapping_add(limit_fn),
            replacement: hook as usize,
        };
        // SAFETY: same signature (caller for the rest).
        let installed = unsafe { patch::redirect(&[call]) };
        // A reload must not go on with one loop only.
        if installed == Err(patch::Error::Busy) {
            return installed;
        }
        if let Err(error) = &installed {
            crate::log::line(format_args!("uncap: {name} skipped: {error}"));
        }
        result = match result {
            Some(Ok(())) => result,
            _ => Some(installed),
        };
    }
    result.unwrap_or(Ok(()))
}

unsafe extern "system" fn server(limiter: *mut c_void) {
    // SAFETY: the game's own call.
    unsafe { limit(limiter, server_works(client_state()), 0) }
}

unsafe extern "system" fn client(limiter: *mut c_void) {
    // SAFETY: the game's own call.
    unsafe {
        limit(limiter, client_waits(client_state()) || fast_travel_waiting(), 1);
    }
}

/// # Safety
/// `limiter` must be the game's limiter of the calling thread, the one of loop `which`.
unsafe fn limit(limiter: *mut c_void, lift: bool, which: usize) {
    let function = LIMIT_AT.load(Ordering::Relaxed);
    // SAFETY: the unmodified function of the supported build; the period is an aligned field of the limiter.
    unsafe {
        let period = AtomicI64::from_ptr(limiter.byte_add(PERIOD).cast());
        if let Some(normal) = periods().get(which)
            && let Some(before) = set_period(period, lift, normal)
            && FIRST_LIFT.set(()).is_ok()
        {
            crate::log::line(format_args!("uncap: works, first {before} -> {SHORT} us per tick"));
        }
        function!(function => Limit)(limiter);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{RUNNING, in_state, travel_pending};

    static USED: AtomicI64 = AtomicI64::new(0);

    unsafe extern "system" fn game_limit(limiter: *mut c_void) {
        // SAFETY: a limiter of the test.
        USED.store(
            unsafe { limiter.byte_add(PERIOD).cast::<i64>().read() },
            Ordering::Relaxed,
        );
    }

    #[test]
    fn each_loop_runs_free_only_while_it_makes_progress() {
        const NORMAL: i64 = 33_333;
        LIMIT_AT.store(game_limit as *const () as usize, Ordering::Relaxed);
        let mut limiters = [[0, 0, 0, NORMAL]; 2];
        let mut tick = |state, travels| {
            in_state(state, || {
                travel_pending(travels);
                let [first, second] = limiters.each_mut().map(|limiter| limiter.as_mut_ptr().cast());
                // SAFETY: laid out like the limiters of the game.
                unsafe {
                    server(first);
                    let used = USED.load(Ordering::Relaxed);
                    client(second);
                    (used, USED.load(Ordering::Relaxed))
                }
            })
        };
        let level = 12;
        let menu = 11;
        assert_eq!(tick(RUNNING, false), (NORMAL, NORMAL));
        assert_eq!(tick(level, false), (SHORT, NORMAL), "only the server works");
        assert_eq!(tick(menu, false), (SHORT, SHORT));
        assert_eq!(tick(menu, false), (SHORT, SHORT));
        assert_eq!(tick(RUNNING, true), (NORMAL, SHORT), "the client waits for fast travel");
        assert_eq!(tick(RUNNING, false), (NORMAL, NORMAL), "both go back");
    }
}
