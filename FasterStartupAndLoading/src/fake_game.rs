//! Stand-in for the game's image in tests, the same file in every mod. Hooks find test functions at the game's offsets.
//!
//! It shows what a hook does if the game works as we believe. It does not show that the game works that way.

use core::ptr;

use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};

/// Zeroed memory of `size` bytes that is never freed, with a jump to each `(offset, function)`.
pub(crate) fn map(size: usize, functions: &[(usize, usize)]) -> usize {
    // SAFETY: new private memory.
    let base = unsafe { VirtualAlloc(ptr::null(), size, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) } as usize;
    assert_ne!(base, 0, "no memory for the stand-in image");
    put(base, functions);
    base
}

/// Adds jumps to memory from [`map`], for tests that share it.
pub(crate) fn put(base: usize, functions: &[(usize, usize)]) {
    for &(offset, function) in functions {
        // jmp qword ptr [rip+0], followed by the address
        let jump = [&[0xff, 0x25, 0, 0, 0, 0][..], &function.to_le_bytes()].concat();
        // SAFETY: inside the new memory, at a function that no test calls yet. Outside it, the write faults.
        unsafe { ptr::copy_nonoverlapping(jump.as_ptr(), base.wrapping_add(offset) as *mut u8, jump.len()) };
    }
}
