//! Before the main menu or a loaded level appears, the game waits until nothing has streamed in for 7 steps in a row.
//! That includes virtual textures, which stream whenever something is on screen, so the end of the wait is luck. For
//! teleports and cutscenes the game leaves them out of the same check; this does it for loading screens as well.
//!
//! The main menu also stays hidden for at least 0.5 s after it is ready. The second switch shortens only that minimum,
//! and the 0.9 s after which the menu page starts to show its buttons. The animations of the buttons stay as they are.

use core::{ffi::c_void, mem};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::{
    game::Build,
    patch::{self, Redirect},
    state::{RUNNING, STARTED, client_state},
};

/// `Result* (Wait*, Result*, float seconds, u16 what)`
type Ready = unsafe extern "system" fn(*mut c_void, *mut c_void, f32, u16) -> *mut c_void;

/// What teleports pass: 1 = render scene, 4 = visuals, physics, terrain and equipment, without 2 = virtual textures.
const WITHOUT_VIRTUAL_TEXTURES: u16 = 0x105;
/// `Wait` starts with the seconds to wait at least. The menu asks for the first value and gets the second.
const MENU_MINIMUM: f32 = 0.5;
const SHORT_MINIMUM: f32 = 0.1;

/// `const void* (DependencyObject*, const DependencyProperty*, u32 size)`
type GetValue = unsafe extern "system" fn(*mut c_void, *const c_void, u32) -> *const c_void;

/// Of all pages, only the main menu has a timer with this time.
const BUTTONS: i32 = 900;
static SHORT_BUTTONS: i32 = 100;

static READY_AT: AtomicUsize = AtomicUsize::new(0);
static GET_VALUE_AT: AtomicUsize = AtomicUsize::new(0);
static SKIP_TEXTURES: AtomicBool = AtomicBool::new(false);
static SHORT_MENU_WAIT: AtomicBool = AtomicBool::new(false);

/// # Safety
/// `base` must be the executable matching `build`, and its code must not have started.
pub(crate) unsafe fn install(
    base: usize,
    build: &Build,
    skip_textures: bool,
    short_menu_wait: bool,
) -> Result<(), patch::Error> {
    let streaming = build.streaming;
    READY_AT.store(base.wrapping_add(streaming.ready), Ordering::Relaxed);
    GET_VALUE_AT.store(base.wrapping_add(streaming.get_value), Ordering::Relaxed);
    SKIP_TEXTURES.store(skip_textures, Ordering::Relaxed);
    SHORT_MENU_WAIT.store(short_menu_wait, Ordering::Relaxed);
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
    if short_menu_wait {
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
        let value = mem::transmute::<usize, GetValue>(function)(object, property, size);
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
        let minimum = wait.cast::<f32>();
        // SAFETY: the game reads and writes this struct in the call below; only this thread uses it.
        unsafe {
            if minimum.read().to_bits() == MENU_MINIMUM.to_bits() {
                minimum.write(SHORT_MINIMUM);
            }
        }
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
    unsafe { mem::transmute::<usize, Ready>(function)(wait, result, seconds, what) }
}
