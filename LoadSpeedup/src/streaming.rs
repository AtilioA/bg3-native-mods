//! Before the main menu or a loaded level appears, the game waits until nothing has streamed in for 7 steps in a row.
//! That includes virtual textures, which stream whenever something is on screen, so the end of the wait is luck. For
//! teleports and cutscenes the game leaves them out of the same check; this does it for loading screens as well.

use core::{ffi::c_void, mem};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::patch::{self, Redirect};

/// `Result* (Wait*, Result*, float seconds, u16 what)`
type Ready = unsafe extern "system" fn(*mut c_void, *mut c_void, f32, u16) -> *mut c_void;

const READY: usize = 0x3d0_1a10;
/// In the main menu, and in the client state `PrepareRunning`. Both pass 0, which stands for everything.
const CALLS: [usize; 2] = [0x184_9b80, 0x424_f0c8];
/// What teleports pass: 1 = render scene, 4 = visuals, physics, terrain and equipment, without 2 = virtual textures.
const WITHOUT_VIRTUAL_TEXTURES: u16 = 0x105;

static BASE: AtomicUsize = AtomicUsize::new(0);

/// # Safety
/// `base` must be the supported executable, and its code must not have started.
pub(crate) unsafe fn install(base: usize) -> Result<(), patch::Error> {
    BASE.store(base, Ordering::Relaxed);
    let calls = CALLS.map(|at| Redirect {
        at: base.wrapping_add(at),
        expected: base.wrapping_add(READY),
        replacement: ready as *const () as usize,
    });
    // SAFETY: same signature (caller for the rest).
    unsafe { patch::redirect(&calls) }
}

unsafe extern "system" fn ready(wait: *mut c_void, result: *mut c_void, seconds: f32, _: u16) -> *mut c_void {
    let function = BASE.load(Ordering::Relaxed).wrapping_add(READY);
    // SAFETY: the game's own call, with a value it passes elsewhere.
    unsafe { mem::transmute::<usize, Ready>(function)(wait, result, seconds, WITHOUT_VIRTUAL_TEXTURES) }
}
