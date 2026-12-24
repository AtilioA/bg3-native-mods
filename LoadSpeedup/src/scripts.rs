//! The server's Lua scripts while a save loads.

use core::{ffi::c_void, mem, ptr};
use std::{
    sync::{
        Mutex, OnceLock, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{
    patch::{self, Redirect, Splice},
    state::{client_state, server_works},
};

/// `void (Scripts*, World*, Owner*)`: makes a new Lua state and runs every script file in it, about a second.
type SetUp = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void);

const SET_UP: usize = 0x387_9c30;
/// Called when the active mods or levels change, so also at the start of every session. When the first scripted
/// character or object appears, the game throws the result away and does all of it again (`0x382bcb4`).
const EARLY_CALL: usize = 0x280_07f6;
/// In `Scripts`: the Lua state, null before the first setup of a session.
const LUA: usize = 0x80;
/// In `Owner`: `i32` number of functions to call after the early setup.
const LISTENERS: usize = 0x24;

/// `void (State*, u8 what, i32 steps)`: garbage collection.
const COLLECT: usize = 0x396_c480;
/// `mov [rsp+10h], rsi`, its first instruction.
const COLLECT_START: [u8; 5] = [0x48, 0x89, 0x74, 0x24, 0x10];
/// Its `what` for a number of steps. 0 and 1 stop collecting and collect everything.
const STEPS: u8 = 2;
/// A little less than a tick of the game, 33 ms.
const TICK: Duration = Duration::from_millis(30);

static BASE: AtomicUsize = AtomicUsize::new(0);
/// Lua states and when their garbage was last collected.
static COLLECTED: Mutex<Vec<(usize, Instant)>> = Mutex::new(Vec::new());
static FIRST_SKIP: OnceLock<()> = OnceLock::new();

/// Skips the setup that is thrown away.
///
/// # Safety
/// `base` must be the supported executable, and its code must not have started.
pub(crate) unsafe fn install_setup(base: usize) -> Result<(), patch::Error> {
    BASE.store(base, Ordering::Relaxed);
    // SAFETY: same signature (caller for the rest).
    unsafe {
        patch::redirect(&[Redirect {
            at: base.wrapping_add(EARLY_CALL),
            expected: base.wrapping_add(SET_UP),
            replacement: early as *const () as usize,
        }])
    }
}

unsafe extern "system" fn early(scripts: *mut c_void, world: *mut c_void, owner: *mut c_void) {
    // SAFETY: fields of the game's own arguments.
    let (lua, listeners) = unsafe {
        (
            ptr::read(scripts.byte_add(LUA).cast::<usize>()),
            ptr::read(owner.byte_add(LISTENERS).cast::<i32>()),
        )
    };
    // With a Lua state the session is already running, and nothing would set the scripts up later.
    if lua == 0 && listeners == 0 {
        crate::log(format_args!("one_script_setup: skipped the early one"));
        return;
    }
    crate::log(format_args!(
        "one_script_setup: kept (state {lua:#x}, {listeners} listeners)"
    ));
    let function = BASE.load(Ordering::Relaxed).wrapping_add(SET_UP);
    // SAFETY: the game's own call.
    unsafe { mem::transmute::<usize, SetUp>(function)(scripts, world, owner) }
}

/// The game collects some garbage in every tick. With `uncap` a loading step has up to 15 times as many ticks, so this
/// keeps to the normal rate.
///
/// # Safety
/// As [`install_setup`].
pub(crate) unsafe fn install_cleanup(base: usize) -> Result<(), patch::Error> {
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
            at: base.wrapping_add(COLLECT),
            expected: &COLLECT_START,
            code,
        }])
    }
}

extern "system" fn too_early(state: usize, what: u8) -> bool {
    if what != STEPS || !server_works(client_state()) {
        return false;
    }
    let mut collected = COLLECTED.lock().unwrap_or_else(PoisonError::into_inner);
    let early = !due(&mut collected, state, Instant::now());
    if early && FIRST_SKIP.set(()).is_ok() {
        crate::log(format_args!("script_cleanup: at the normal rate"));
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
