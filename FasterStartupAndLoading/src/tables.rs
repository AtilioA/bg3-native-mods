//! The game has tables of loaded interface textures and other assets, by number. When a number does not fit, the table
//! grows to exactly that size and everything in it moves, so with new numbers in order it moves for every new asset.
//! This makes the table twice as large as needed instead.
//!
//! Numbers without an asset are normal in these tables: a set of bits tells which ones have one, and it grows along.

use crate::{
    game::Build,
    patch::{self, Splice},
};

/// `lea r12d, [r15+1]; cmp eax, r12d; je`: the new size from the number in `r15d`. The jump is never taken, because the
/// old size in `eax` is not larger than the number.
const GROW_TEXTURES: [u8; 13] = [0x45, 0x8d, 0x67, 1, 0x41, 0x3b, 0xc4, 0x0f, 0x84, 0x29, 1, 0, 0];
/// `lea r12d, [r15+r15+1]`
const GROW_TEXTURES_MORE: [u8; 5] = [0x47, 0x8d, 0x64, 0x3f, 1];
/// `lea r15d, [rbp+1]; cmp eax, r15d; je`: likewise, from the number in `ebp`.
const GROW_NAMES: [u8; 13] = [0x44, 0x8d, 0x7d, 1, 0x41, 0x3b, 0xc7, 0x0f, 0x84, 0xc1, 0, 0, 0];
/// `lea r15d, [rbp+rbp+1]`
const GROW_NAMES_MORE: [u8; 5] = [0x44, 0x8d, 0x7c, 0x2d, 1];

/// # Safety
/// `base` must be the executable matching `build`, and its code must not have started.
pub(crate) unsafe fn install(base: usize, build: &Build) -> Result<(), patch::Error> {
    let splice = |at: usize, expected: &'static [u8], code: [u8; 5]| Splice {
        at: base.wrapping_add(at),
        expected,
        code: code.to_vec(),
    };
    let (textures, names) = build.tables;
    // SAFETY: sets the same register to a larger size. The numbers have 16 bits, so it fits. The flags are not used
    // after the replaced jump.
    unsafe {
        patch::splice(&[
            splice(textures, &GROW_TEXTURES, GROW_TEXTURES_MORE),
            splice(names, &GROW_NAMES, GROW_NAMES_MORE),
        ])
    }
}
