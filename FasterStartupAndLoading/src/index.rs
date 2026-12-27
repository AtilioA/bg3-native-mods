//! When the game opens a pak, it sorts all files in it into folders. To put an entry into a folder, it moves the ones
//! after it one by one, so a folder with tens of thousands of files takes seconds. This moves them at once.

use core::ptr;

use crate::{
    game::Build,
    patch::{self, Splice},
};

/// `mov edx, [rdi+0ch]; cmp rdx, rsi; jbe; nop`, before that loop: the list in `rdi`, where the entry goes in `rsi`.
const MOVE_START: [u8; 9] = [0x8b, 0x57, 0x0c, 0x48, 0x3b, 0xd6, 0x76, 0x17, 0x90];
/// From there to the code after the loop.
const MOVE_LENGTH: usize = 0x1f;

/// The entries of a folder.
#[repr(C)]
struct List {
    entries: *mut usize,
    capacity: u32,
    count: u32,
}

/// Makes room for an entry at `at`. The game has made sure that one more fits.
unsafe extern "system" fn make_room(list: *const List, at: usize) {
    // SAFETY: the game's own list, which only this thread uses.
    unsafe {
        let List { entries, count, .. } = list.read();
        if let Some(after) = (count as usize).checked_sub(at) {
            let from = entries.wrapping_add(at);
            ptr::copy(from, from.wrapping_add(1), after);
        }
    }
}

/// # Safety
/// `base` must be the executable matching `build`, and its code must not have started.
pub(crate) unsafe fn install(base: usize, build: &Build) -> Result<(), patch::Error> {
    let at = base.wrapping_add(build.pak_index);
    let mut code = vec![
        0x48, 0x89, 0xf9, // mov rcx, rdi
        0x48, 0x89, 0xf2, // mov rdx, rsi
    ];
    patch::call(&mut code, make_room as *const () as usize);
    patch::jump(&mut code, at.wrapping_add(MOVE_LENGTH));
    // SAFETY: does what the loop does, then goes on after it. The function makes calls right before, so the stack is
    // ready for one, and the code after the loop uses only registers that a call keeps.
    unsafe {
        patch::splice(&[Splice {
            at,
            expected: &MOVE_START,
            code,
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_room_like_the_game() {
        for at in 0..=5 {
            let mut entries = [1, 2, 3, 4, 5, 0];
            let mut expected = entries;
            for to in (at + 1..=5).rev() {
                expected[to] = expected[to - 1];
            }
            let list = List {
                entries: entries.as_mut_ptr(),
                capacity: 6,
                count: 5,
            };
            // SAFETY: a list with room for one more.
            unsafe { make_room(&raw const list, at) };
            assert_eq!(entries, expected, "{at}");
        }
    }
}
