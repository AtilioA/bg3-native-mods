//! When objects go away, also during a load, the game looks for each one in the list of its kind, one entry at a time.

use crate::{
    game::Build,
    patch::{self, Splice},
};

/// `mov r8, [r9]; nop`, before that loop: the length in `edx` (not 0), the index 0 in `ecx`, the object in `rsi`.
const SEARCH_START: [u8; 8] = [0x4d, 0x8b, 0x01, 0x0f, 0x1f, 0x44, 0, 0];
/// Moves the index ahead by 4 while the next 4 do not match and are not the last ones: the game's loop does the rest,
/// and it compares one entry before it looks at the length. `rax` and `xmm0` to `xmm2` are free here.
const SKIP: [u8; 56] = [
    0x66, 0x48, 0x0f, 0x6e, 0xc6, // movq xmm0, rsi
    0x66, 0x0f, 0x6c, 0xc0, // punpcklqdq xmm0, xmm0
    0x8d, 0x41, 4, // next: lea eax, [rcx+4]
    0x3b, 0xc2, // cmp eax, edx
    0x73, 0x28, // jae done
    0xf3, 0x41, 0x0f, 0x6f, 0x0c, 0xc8, // movdqu xmm1, [r8+rcx*8]
    0x66, 0x0f, 0x38, 0x29, 0xc8, // pcmpeqq xmm1, xmm0
    0xf3, 0x41, 0x0f, 0x6f, 0x54, 0xc8, 0x10, // movdqu xmm2, [r8+rcx*8+10h]
    0x66, 0x0f, 0x38, 0x29, 0xd0, // pcmpeqq xmm2, xmm0
    0x66, 0x0f, 0xeb, 0xca, // por xmm1, xmm2
    0x66, 0x0f, 0xd7, 0xc1, // pmovmskb eax, xmm1
    0x85, 0xc0, // test eax, eax
    0x75, 5, // jne done
    0x83, 0xc1, 4, // add ecx, 4
    0xeb, 0xd1, // jmp next; done:
];

/// # Safety
/// `base` must be the executable matching `build`, and its code must not have started.
pub(crate) unsafe fn install(base: usize, build: &Build) -> Result<(), patch::Error> {
    let at = base.wrapping_add(build.removal_search);
    if !std::arch::is_x86_feature_detected!("sse4.1") {
        return Err(patch::Error::UnexpectedCode(at));
    }
    let mut code = SEARCH_START.to_vec();
    code.extend(SKIP);
    // SAFETY: runs the replaced instructions and changes only what the loop after it sets itself.
    unsafe {
        patch::splice(&[Splice {
            at,
            expected: &SEARCH_START,
            code,
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::{mem, ptr};
    use std::ffi::c_void;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};

    /// The new code, followed by the game's own loop.
    #[test]
    fn finds_the_first_match() {
        // `push rsi; mov r9, rcx; mov rsi, r8; xor ecx, ecx`: the arguments are `(list**, length, object)`.
        let mut code = vec![0x56, 0x4c, 0x8b, 0xc9, 0x49, 0x8b, 0xf0, 0x33, 0xc9];
        code.extend(SEARCH_START);
        code.extend(SKIP);
        // The game's bytes from 0x3f17f10 to 0x3f17f21, then `mov eax, ecx; pop rsi; ret`.
        code.extend([0x49, 0x39, 0x34, 0xc8, 0x74, 0x0b, 0xff, 0xc1, 0x3b, 0xca, 0x72, 0xf4]);
        code.extend([0xb9, 0xff, 0xff, 0xff, 0xff, 0x8b, 0xc1, 0x5e, 0xc3]);
        // SAFETY: our own code in our own page, called with a list of the length given.
        unsafe {
            let page = VirtualAlloc(ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE);
            ptr::copy_nonoverlapping(code.as_ptr(), page.cast(), code.len());
            let find = mem::transmute::<*mut c_void, unsafe extern "system" fn(&*const u64, u32, u64) -> i32>(page);
            for length in 1..40_u32 {
                // Values that share a half with others, and each twice, so that only the first one counts. One more
                // behind the end must never be found.
                let value = |index: u64| ((index % 3) << 32) + index / 2;
                let list: Vec<u64> = (0..u64::from(length)).map(value).chain([99]).collect();
                for wanted in list.iter().copied().chain([0x7_0000_0000, 0x1_0000_0500, 99]) {
                    let inside = &list[..length as usize];
                    let first = inside.iter().position(|&other| other == wanted);
                    let expected = first.map_or(-1, |index| i32::try_from(index).unwrap());
                    assert_eq!(
                        find(&list.as_ptr(), length, wanted),
                        expected,
                        "{wanted:#x} of {length}"
                    );
                }
            }
        }
    }
}
