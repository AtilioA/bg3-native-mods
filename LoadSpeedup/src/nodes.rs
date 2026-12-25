//! Data files are lists of nodes. To find a node inside another, the game starts at the one after it and follows the
//! links from sibling to sibling until one has the right parent and name. If a node has nothing inside, the one after
//! it is its own sibling, so the game goes through all siblings that are left: the time for a file with many simple
//! templates grows with the square of their number.

use crate::patch::{self, Splice};

/// `mov r14, [rdi+78h]; nop`, before that loop: the nodes in `r14`, the index of the first one in `ebx`, the number of
/// the parent in `esi`, and -1 in `r10d`.
const SEARCH: usize = 0x40f_b84a;
const SEARCH_START: [u8; 6] = [0x4c, 0x8b, 0x77, 0x78, 0x66, 0x90];
/// Where the function returns `r10d`: -1, not found.
const NOT_FOUND: usize = 0x40f_b96b;

/// Siblings have the same parent, so if the first one has another one, none can match. A node without a name is left to
/// the game. `rax` is free here.
fn check(not_found: usize) -> Vec<u8> {
    let mut code = vec![
        0x48, 0x63, 0xc3, // movsxd rax, ebx
        0x48, 0xc1, 0xe0, 4, // shl rax, 4
        0x4c, 0x01, 0xf0, // add rax, r14
        0x83, 0x38, 0xff, // cmp dword ptr [rax], -1
        0x74, 0x11, // je search
        0x39, 0x70, 4, // cmp [rax+4], esi
        0x74, 0x0c, // je search
        0x48, 0xb8, // mov rax, not_found
    ];
    code.extend(not_found.to_le_bytes());
    code.extend([0xff, 0xe0]); // jmp rax; search:
    code
}

/// # Safety
/// `base` must be the supported executable, and its code must not have started.
pub(crate) unsafe fn install(base: usize) -> Result<(), patch::Error> {
    let mut code = SEARCH_START.to_vec();
    code.extend(check(base.wrapping_add(NOT_FOUND)));
    // SAFETY: runs the replaced instructions, then either the game's loop or the end of the same function, with the
    // registers it expects.
    unsafe {
        patch::splice(&[Splice {
            at: base.wrapping_add(SEARCH),
            expected: &SEARCH_START,
            code,
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::{ffi::c_void, mem, ptr};
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};

    #[test]
    fn searches_only_siblings_with_the_right_parent() {
        // SAFETY: our own code in our own page, called with a list that has the entry asked for.
        unsafe {
            let page = VirtualAlloc(ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE);
            let not_found = page as usize + 0x800;
            // `push rbx; push rsi; push r14; mov r14, rcx; mov ebx, edx; mov esi, r8d`
            let mut code = vec![0x53, 0x56, 0x41, 0x56, 0x4c, 0x8b, 0xf1, 0x8b, 0xda, 0x41, 0x8b, 0xf0];
            code.extend(check(not_found));
            // `mov eax, result; pop r14; pop rsi; pop rbx; ret`
            let end = |result: u8| [0xb8, result, 0, 0, 0, 0x41, 0x5e, 0x5e, 0x5b, 0xc3];
            code.extend(end(1));
            ptr::copy_nonoverlapping(code.as_ptr(), page.cast(), code.len());
            ptr::copy_nonoverlapping(end(0).as_ptr(), not_found as *mut u8, 10);
            let searches =
                mem::transmute::<*mut c_void, unsafe extern "system" fn(*const [i32; 4], i32, i32) -> u32>(page);
            // Name, parent, next sibling, attributes.
            let nodes = [
                [7, -1, -1, 0],
                [8, 0, 2, 0],
                [8, 0, 4, 0],
                [9, 2, -1, 0],
                [-1, 0, -1, 0],
            ];
            let searches = |parent: i32| searches(nodes.as_ptr(), parent + 1, parent) == 1;
            assert!(searches(0), "has nodes inside");
            assert!(!searches(1), "the next one is a sibling");
            assert!(searches(2));
            assert!(searches(3), "without a name");
        }
    }
}
