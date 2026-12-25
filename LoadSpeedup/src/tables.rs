//! Two of the game's hash tables have a small fixed number of slots, and each slot is a list: 37 for the templates of a
//! folder and 13 for the names of all stats. With many of them, finding one means going through a long list.

use crate::patch::{self, Splice};

/// `mov edx, 25h` and `mov edx, 0Dh`: the number of slots, before each table is made. The game reads it from the table
/// everywhere else.
const TEMPLATES: (usize, [u8; 5]) = (0x3f8_0572, [0xba, 0x25, 0, 0, 0]);
const STATS: (usize, [u8; 5]) = (0xed_8262, [0xba, 0x0d, 0, 0, 0]);
/// Prime, like the game's numbers. There is one table of stats, but one of templates for every folder.
const TEMPLATE_SLOTS: u32 = 4099;
const STATS_SLOTS: u32 = 16411;

/// # Safety
/// `base` must be the supported executable, and its code must not have started.
pub(crate) unsafe fn install(base: usize) -> Result<(), patch::Error> {
    let slots = |(at, expected): &'static (usize, [u8; 5]), count: u32| {
        let mut code = vec![0xba]; // mov edx, count
        code.extend(count.to_le_bytes());
        Splice {
            at: base.wrapping_add(*at),
            expected,
            code,
        }
    };
    // SAFETY: the same instructions with other numbers (caller for the rest).
    unsafe { patch::splice(&[slots(&TEMPLATES, TEMPLATE_SLOTS), slots(&STATS, STATS_SLOTS)]) }
}
