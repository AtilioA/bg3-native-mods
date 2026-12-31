//! Before the main menu or a loaded level appears, the game waits until nothing has streamed in for 7 steps in a row.
//! That includes virtual textures, which stream whenever something is on screen, so the end of the wait is luck. For
//! teleports and cutscenes the game leaves them out of the same check; this does it for loading screens as well.
//!
//! The main menu also stays hidden for at least 0.5 s after it is ready. The second switch shortens only that minimum,
//! and the 0.9 s after which the menu page starts to show its buttons. The animations of the buttons stay as they are.
//!
//! Fast travel waits for the same check. It gets a shorter minimum, and two clear steps in a row are enough.

use core::ffi::c_void;
use std::{
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};

use crate::{
    Game,
    patch::{self, Redirect},
    state::{RUNNING, STARTED, client_state, fast_travel_waiting, travel_pending},
};

/// `Result* (Wait*, Result*, float seconds, u16 what)`
type Ready = unsafe extern "system" fn(*mut c_void, *mut c_void, f32, u16) -> *mut c_void;

/// What teleports pass: 1 = render scene, 4 = visuals, physics, terrain and equipment, without 2 = virtual textures.
const WITHOUT_VIRTUAL_TEXTURES: u16 = 0x105;
/// `Wait` starts with the seconds to wait at least. Change only the stock half-second floor.
const NORMAL_MINIMUM: f32 = 0.5;
const SHORT_MINIMUM: f32 = 0.1;
/// Models start to load about 0.13 s after a trip. Before that, the check finds nothing that loads.
const TRAVEL_MINIMUM: f32 = 0.2;
/// `Wait` counts clear checks in a row here, as `i32`. The one after this many ends the wait.
const CLEAR_CHECKS: usize = 3;
const ENOUGH_CLEAR: i32 = 6;

/// `const void* (DependencyObject*, const DependencyProperty*, u32 size)`
type GetValue = unsafe extern "system" fn(*mut c_void, *const c_void, u32) -> *const c_void;

/// Of all pages, only the main menu has a timer with this time.
const BUTTONS: i32 = 900;
static SHORT_BUTTONS: i32 = 100;

static READY_AT: AtomicUsize = AtomicUsize::new(0);
static GET_VALUE_AT: AtomicUsize = AtomicUsize::new(0);
static SKIP_TEXTURES: AtomicBool = AtomicBool::new(false);
static SHORT_MENU_WAIT: AtomicBool = AtomicBool::new(false);
static FAST_TRAVEL: AtomicBool = AtomicBool::new(false);

/// # Safety
/// `game` must be verified.
pub(crate) unsafe fn install(game: &Game) -> Result<(), patch::Error> {
    let Game {
        base,
        build,
        ref config,
    } = *game;
    let streaming = build.streaming;
    READY_AT.store(base.wrapping_add(streaming.ready), Ordering::Relaxed);
    GET_VALUE_AT.store(base.wrapping_add(streaming.get_value), Ordering::Relaxed);
    SKIP_TEXTURES.store(config.skip_textures, Ordering::Relaxed);
    SHORT_MENU_WAIT.store(config.short_menu_wait, Ordering::Relaxed);
    let calls = [
        (streaming.menu, menu_ready as Ready),
        (streaming.prepare_running, ready),
    ]
    .map(|(at, replacement)| Redirect {
        at: base.wrapping_add(at),
        expected: base.wrapping_add(streaming.ready),
        replacement: replacement as usize,
    });
    // SAFETY: same signature (caller for the rest).
    unsafe { patch::redirect(&calls)? };
    if config.short_menu_wait {
        let calls = streaming.timer_starts.map(|at| Redirect {
            at: base.wrapping_add(at),
            expected: base.wrapping_add(streaming.get_value),
            replacement: timer_time as GetValue as usize,
        });
        // SAFETY: same signature (caller for the rest).
        unsafe { patch::redirect(&calls)? };
    }
    Ok(())
}

unsafe extern "system" fn timer_time(object: *mut c_void, property: *const c_void, size: u32) -> *const c_void {
    let function = GET_VALUE_AT.load(Ordering::Relaxed);
    // SAFETY: the game's own call; the property is an `i32`, which the game reads right after this.
    unsafe {
        let value = function!(function => GetValue)(object, property, size);
        // Only the main menu has a timer of this length, but a mod could use one while playing.
        if value.cast::<i32>().read() == BUTTONS && client_state() != RUNNING {
            (&raw const SHORT_BUTTONS).cast()
        } else {
            value
        }
    }
}

unsafe extern "system" fn menu_ready(wait: *mut c_void, result: *mut c_void, seconds: f32, what: u16) -> *mut c_void {
    STARTED.store(true, Ordering::Relaxed);
    if SHORT_MENU_WAIT.load(Ordering::Relaxed) {
        // SAFETY: same wait object as in the call below.
        unsafe { shorten_minimum(wait, SHORT_MINIMUM) };
    }
    // SAFETY: the game's own arguments.
    unsafe { ready(wait, result, seconds, what) }
}

unsafe extern "system" fn ready(wait: *mut c_void, result: *mut c_void, seconds: f32, what: u16) -> *mut c_void {
    crate::ahead::loading_ends();
    let what = if SKIP_TEXTURES.load(Ordering::Relaxed) {
        WITHOUT_VIRTUAL_TEXTURES
    } else {
        what
    };
    let function = READY_AT.load(Ordering::Relaxed);
    // SAFETY: the game's own call, with its own value or one it passes elsewhere.
    unsafe { function!(function => Ready)(wait, result, seconds, what) }
}

unsafe fn shorten_minimum(wait: *mut c_void, seconds: f32) {
    let minimum = wait.cast::<f32>();
    // SAFETY: the wait belongs to this thread. Leave the timeout and ready counter alone.
    unsafe {
        if minimum.read().to_bits() == NORMAL_MINIMUM.to_bits() {
            minimum.write(seconds);
        }
    }
}

/// # Safety
/// Same as install. A conflict here must not disable menu or level loading.
pub(crate) unsafe fn install_travel(game: &Game) -> Result<(), patch::Error> {
    let Game { base, build, .. } = *game;
    let original = base.wrapping_add(build.streaming.ready);
    READY_AT.store(original, Ordering::Relaxed);
    FAST_TRAVEL.store(game.config.fast_travel, Ordering::Relaxed);
    let calls = build.streaming.fast_travel.map(|at| Redirect {
        at: base.wrapping_add(at),
        expected: original,
        replacement: travel as Ready as usize,
    });
    // SAFETY: both calls use the game's Ready signature.
    unsafe { patch::redirect(&calls) }
}

unsafe extern "system" fn travel(wait: *mut c_void, result: *mut c_void, seconds: f32, what: u16) -> *mut c_void {
    static BEGAN: Mutex<Option<Instant>> = Mutex::new(None);
    let faster = FAST_TRAVEL.load(Ordering::Relaxed);
    let function = READY_AT.load(Ordering::Relaxed);
    // SAFETY: the game owns the wait, and returns its result: whether the wait is over, then why.
    let (out, pending, reason) = unsafe {
        if faster {
            shorten_minimum(wait, TRAVEL_MINIMUM);
            // The game resets the count when something still loads, so this never skips a check that fails.
            let clear = wait.cast::<i32>().add(CLEAR_CHECKS);
            if clear.read() == 1 {
                clear.write(ENOUGH_CLEAR);
            }
        }
        let out = function!(function => Ready)(wait, result, seconds, what);
        let [over, reason] = out.cast::<[u32; 2]>().read_unaligned();
        (out, over == 0, reason)
    };
    let mut began = BEGAN.lock().unwrap_or_else(PoisonError::into_inner);
    if pending {
        // A cancelled trip leaves its start behind.
        if !fast_travel_waiting() {
            *began = None;
        }
        began.get_or_insert_with(Instant::now);
    } else if let Some(began) = began.take() {
        crate::log::line(format_args!(
            "travel: {} us, reason {reason}",
            began.elapsed().as_micros()
        ));
    }
    travel_pending(pending);
    crate::fade::travel(pending);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Like the game: 7 clear checks in a row end the wait.
    unsafe extern "system" fn check(wait: *mut c_void, result: *mut c_void, _: f32, loading: u16) -> *mut c_void {
        // SAFETY: the buffers of `wait` below.
        unsafe {
            let clear = wait.cast::<i32>().add(CLEAR_CHECKS);
            clear.write(if loading == 0 { clear.read().wrapping_add(1) } else { 0 });
            result.cast::<[u32; 2]>().write([u32::from(clear.read() > 6), 0]);
        }
        result
    }

    #[test]
    fn travel_ends_after_two_clear_checks_in_a_row() {
        READY_AT.store(check as Ready as usize, Ordering::Relaxed);
        FAST_TRAVEL.store(true, Ordering::Relaxed);
        let mut wait = [NORMAL_MINIMUM, 10.0, 0.0, 0.0];
        let ends = [1, 0, 1, 1, 0, 0].map(|loading| {
            let mut result = [2_u32; 2];
            // SAFETY: both buffers have the game's layout.
            unsafe { travel(wait.as_mut_ptr().cast(), result.as_mut_ptr().cast(), 0.01, loading) };
            assert_eq!(fast_travel_waiting(), result[0] == 0);
            result[0]
        });
        assert_eq!(ends, [0, 0, 0, 0, 0, 1]);
        assert_eq!(wait[0].to_bits(), TRAVEL_MINIMUM.to_bits());
    }
}
