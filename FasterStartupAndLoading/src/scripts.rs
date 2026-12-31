//! The server's Lua scripts while a save loads.

use std::{
    sync::{Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};

use crate::{
    Game,
    patch::{self, Splice},
    state::{client_state, fast_travel_waiting, server_works},
};

/// `mov [rsp+10h], rsi`, first instruction of garbage collection (`void (State*, u8 what, i32 steps)`).
const COLLECT_START: [u8; 5] = [0x48, 0x89, 0x74, 0x24, 0x10];
/// Its `what` for a number of steps. 0 and 1 stop collecting and collect everything.
const STEPS: u8 = 2;
/// A little less than a tick of the game, 33 ms.
const TICK: Duration = Duration::from_millis(30);

/// `mov [rsp+10h], rbp`, first instruction of a step of garbage collection (`void (State*)`), which Lua takes by itself
/// after it has allocated some memory.
const STEP_START: [u8; 5] = [0x48, 0x89, 0x6c, 0x24, 0x10];
/// Offset from a Lua state to what it shares with its coroutines.
const SHARED: usize = 0x18;
/// Lua counts from here to 0, where it takes the next step.
const NEXT_STEP: isize = -(4 << 20);
/// Scripts that use more memory than this are cleaned up as usual.
const MOST_BYTES: isize = 512 << 20;

/// Memory of a Lua state: together, the two are the bytes in use.
#[repr(C)]
struct Shared {
    allocate: [usize; 2],
    total: isize,
    /// Bytes since the last step.
    debt: isize,
}

/// Lua states and when their garbage was last collected.
static COLLECTED: Mutex<Vec<(usize, Instant)>> = Mutex::new(Vec::new());
static FIRST_SKIP: OnceLock<()> = OnceLock::new();

/// The game collects some garbage in every tick. With `uncap` a loading step has up to 15 times as many ticks, so this
/// keeps to the normal rate.
///
/// # Safety
/// `game` must be verified.
pub(crate) unsafe fn install(game: &Game) -> Result<(), patch::Error> {
    let Game { base, build, .. } = *game;
    // `push rcx; push rdx; push r8; sub rsp, 20h`: keeps the arguments and aligns the stack.
    let mut code = vec![0x51, 0x52, 0x41, 0x50, 0x48, 0x83, 0xec, 0x20];
    patch::call(&mut code, too_early as *const () as usize);
    // `add rsp, 20h; pop r8; pop rdx; pop rcx; test al, al; jz +1; ret`.
    code.extend([
        0x48, 0x83, 0xc4, 0x20, 0x41, 0x58, 0x5a, 0x59, 0x84, 0xc0, 0x74, 1, 0xc3,
    ]);
    code.extend(COLLECT_START);
    // SAFETY: runs the replaced instruction with the registers and stack it had, or returns to the caller.
    unsafe {
        patch::splice(&[Splice {
            at: base.wrapping_add(build.collect_scripts),
            expected: &COLLECT_START,
            code,
        }])
    }
}

extern "system" fn too_early(state: usize, what: u8) -> bool {
    if what != STEPS || !(server_works(client_state()) || fast_travel_waiting()) {
        return false;
    }
    let mut collected = COLLECTED.lock().unwrap_or_else(PoisonError::into_inner);
    let early = !due(&mut collected, state, Instant::now());
    if early && FIRST_SKIP.set(()).is_ok() {
        crate::log::line(format_args!("script_cleanup: at the normal rate"));
    }
    early
}

/// Whether the garbage of `state` can be collected now, and remembers it.
fn due(collected: &mut Vec<(usize, Instant)>, state: usize, now: Instant) -> bool {
    if let Some((_, last)) = collected.iter_mut().find(|(known, _)| *known == state) {
        if now.saturating_duration_since(*last) < TICK {
            return false;
        }
        *last = now;
    } else {
        // States of earlier sessions are gone.
        collected.retain(|(_, last)| now.saturating_duration_since(*last) < Duration::from_secs(10));
        collected.push((state, now));
    }
    true
}

/// Loading allocates much memory that stays in use, so looking for garbage again and again finds little. This leaves it
/// for later: the game also collects garbage in every tick.
///
/// # Safety
/// `game` must be verified.
pub(crate) unsafe fn install_later(game: &Game) -> Result<(), patch::Error> {
    let Game { base, build, .. } = *game;
    // `push rcx; sub rsp, 20h`: keeps the argument and aligns the stack.
    let mut code = vec![0x51, 0x48, 0x83, 0xec, 0x20];
    patch::call(&mut code, later as *const () as usize);
    // `add rsp, 20h; pop rcx; test al, al; jz +1; ret`.
    code.extend([0x48, 0x83, 0xc4, 0x20, 0x59, 0x84, 0xc0, 0x74, 1, 0xc3]);
    code.extend(STEP_START);
    // SAFETY: as in `install`.
    unsafe {
        patch::splice(&[Splice {
            at: base.wrapping_add(build.script_step),
            expected: &STEP_START,
            code,
        }])
    }
}

/// # Safety
/// `state` must be a Lua state of the game, on the thread that uses it.
unsafe extern "system" fn later(state: usize) -> bool {
    if !(server_works(client_state()) || fast_travel_waiting()) {
        return false;
    }
    // SAFETY: the state is valid and only this thread uses it (caller).
    unsafe { postpone(&mut **(state.wrapping_add(SHARED) as *const *mut Shared)) }
}

/// Does what Lua does while garbage collection is stopped, but only for the next few MB.
fn postpone(shared: &mut Shared) -> bool {
    let used = shared.total.saturating_add(shared.debt);
    if used > MOST_BYTES {
        return false;
    }
    shared.total = used.saturating_sub(NEXT_STEP);
    shared.debt = NEXT_STEP;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postpones_steps_up_to_a_limit() {
        let mut shared = Shared {
            allocate: [0; 2],
            total: 100 << 20,
            debt: 100,
        };
        assert!(postpone(&mut shared));
        assert_eq!((shared.total, shared.debt), ((104 << 20) + 100, NEXT_STEP));
        assert_eq!(std::mem::offset_of!(Shared, debt), 0x18);
        shared.total = MOST_BYTES;
        shared.debt = 1;
        assert!(!postpone(&mut shared));
        assert_eq!(shared.debt, 1);
    }

    #[test]
    fn collects_once_per_normal_tick() {
        let mut collected = Vec::new();
        let start = Instant::now();
        let mut at = |state, ms| due(&mut collected, state, start + Duration::from_millis(ms));
        assert!(at(1, 0) && at(2, 1), "states are independent");
        assert!(!at(1, 2) && !at(1, 29) && at(1, 33) && !at(1, 40));
        assert!(at(3, 20_000));
        assert_eq!(collected.len(), 1, "old states are forgotten");
    }

    #[test]
    fn garbage_waits_only_during_a_load() {
        use crate::state::{RUNNING, in_state, travel_pending};

        let level = 12;
        let mut shared = Shared {
            allocate: [0; 2],
            total: 100,
            debt: 0,
        };
        let state = [0, 0, 0, &raw mut shared as usize];
        // SAFETY: laid out like a Lua state.
        let step = || unsafe { later(state.as_ptr() as usize) };
        assert!(!in_state(RUNNING, step));
        assert!(in_state(level, step));
        assert!(in_state(RUNNING, || {
            travel_pending(true);
            step()
        }));

        let collect = |what| too_early(77, what);
        assert!(!in_state(RUNNING, || collect(STEPS) || collect(STEPS)));
        in_state(level, || {
            assert!(!collect(STEPS) && collect(STEPS), "once per normal tick");
            assert!(
                !collect(0) && !collect(1),
                "stopping and a full collection are never late"
            );
        });
    }
}
