//! To compare paths, the game makes every letter lower case with a search in a table of 1,414 letters. Of the ASCII
//! characters, only A to Z are in it.

use mod_core::rel32::with_target;

use crate::{
    Game,
    patch::{self, Splice},
};

/// `sub rsp, 28h; call`, before the 4 bytes that say where `decode` is.
const START: [u8; 5] = [0x48, 0x83, 0xec, 0x28, 0xe8];

const ASCII: [u8; 19] = [
    0x0f, 0xb6, 0x01, // movzx eax, byte ptr [rcx]
    0x84, 0xc0, // test al, al
    0x78, 0x0c, // js other
    0x8d, 0x50, 0xbf, // lea edx, [rax-'A']
    0x83, 0xfa, 25, // cmp edx, 25
    0x77, 3, // ja done
    0x83, 0xc8, 0x20, // or eax, 20h
    0xc3, // done: ret; other:
];

/// # Safety
/// `game` must be verified.
pub(crate) unsafe fn install(game: &Game) -> Result<(), patch::Error> {
    let Game { base, build, .. } = *game;
    let (lower, decode) = build.letters;
    let mut code = ASCII.to_vec();
    code.extend([0x48, 0x83, 0xec, 0x28]);
    let expected = with_target(START, base.wrapping_add(lower), base.wrapping_add(decode));
    patch::call(&mut code, base.wrapping_add(decode));
    // SAFETY: either the same result as the function, or its first instructions.
    unsafe {
        patch::splice(&[Splice {
            at: base.wrapping_add(lower),
            expected: &expected,
            code,
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ptr;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};

    #[test]
    #[cfg_attr(miri, ignore = "runs machine code")]
    fn lowers_ascii_and_leaves_the_rest() {
        // SAFETY: our own code in our own page. `mov eax, -1; ret` stands for the rest of the function.
        unsafe {
            let page = VirtualAlloc(ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE);
            let code = [&ASCII[..], &[0xb8, 0xff, 0xff, 0xff, 0xff, 0xc3]].concat();
            ptr::copy_nonoverlapping(code.as_ptr(), page.cast(), code.len());
            let lower = function!(page as usize => unsafe extern "system" fn(*const u8) -> u32);
            for byte in 0..=u8::MAX {
                let expected = if byte.is_ascii() {
                    byte.to_ascii_lowercase().into()
                } else {
                    u32::MAX
                };
                assert_eq!(lower(&raw const byte), expected, "{byte}");
            }
        }
    }
}
