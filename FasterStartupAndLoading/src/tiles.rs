//! When the game starts, it loads the first tiles of each set of virtual textures. It asks again and again whether they
//! are ready, and sleeps 1 ms in between, but at that time Windows still turns this into 10 ms or more. With many or
//! large sets that adds up to seconds. This really sleeps that short.
//!
//! The game gives up after 2 seconds without progress. It measures that, so it does not depend on how long this sleeps.

use std::{thread, time::Duration};

use crate::{
    game::Build,
    patch::{self, Redirect},
};

/// Windows has timers this precise since Windows 10 1803, and the standard library uses them. Before that, this sleeps as
/// long as the game does.
const SLEEP: Duration = Duration::from_micros(500);

/// # Safety
/// `base` must be the executable matching `build`, and its code must not have started.
pub(crate) unsafe fn install(base: usize, build: &Build) -> Result<(), patch::Error> {
    let (at, function) = build.tile_sleep;
    // SAFETY: same signature as the game's function (caller for the rest).
    unsafe {
        patch::redirect(&[Redirect {
            at: base.wrapping_add(at),
            expected: base.wrapping_add(function),
            replacement: sleep as *const () as usize,
        }])
    }
}

/// Instead of `Sleep`, which gets the milliseconds.
unsafe extern "system" fn sleep(_: u32) {
    thread::sleep(SLEEP);
}
