//! Redirects `call rel32` instructions. The called functions stay untouched, so other mods can still hook them.

#![expect(clippy::disallowed_methods, reason = "the only module that changes page protection")]

use core::{ffi::c_void, mem, ops::Range, ptr};
use std::fmt;

use windows_sys::Win32::System::{
    Diagnostics::Debug::FlushInstructionCache,
    Memory::{
        MEM_COMMIT, MEM_FREE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
        PAGE_READWRITE, VirtualAlloc, VirtualProtect, VirtualQuery,
    },
    Threading::GetCurrentProcess,
};

use crate::{game::CallSite, hot};
use mod_core::calls::CALL_LEN;
pub use mod_core::calls::{call_offset, call_target};

/// `jmp [rip+0]`, followed by the 8-byte target.
const JUMP: [u8; 6] = [0xff, 0x25, 0, 0, 0, 0];
/// `JUMP`, its target, and padding.
const STUB_LEN: usize = 16;
const PAGE: usize = 0x1000;
/// Allocation granularity of `VirtualAlloc`.
const GRANULARITY: usize = 0x1_0000;

/// One redirected call.
#[derive(Clone, Copy, Debug)]
pub struct Redirect {
    /// Address of the `call` instruction.
    pub at: usize,
    /// The function it has to point at now.
    pub expected: usize,
    /// The function it will point at.
    pub replacement: usize,
}

/// Why nothing was patched.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The instruction at this address is not the expected call.
    UnexpectedCode(usize),
    /// No free memory within reach of this address.
    NoMemoryNearby,
    /// Windows refused to make code writable.
    Protected(usize),
    /// Only in a reload: a thread did not leave the code.
    Busy,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedCode(at) => write!(f, "unexpected code at {at:#x}"),
            Self::NoMemoryNearby => f.write_str("no free memory near the game code"),
            Self::Protected(at) => write!(f, "could not write at {at:#x}"),
            Self::Busy => f.write_str("a thread stayed inside the code to change"),
        }
    }
}

/// The code from the first to the last of these calls in the executable at `base`.
pub(crate) fn span(base: usize, sites: &[CallSite]) -> Range<usize> {
    let at = |site: &CallSite| base.saturating_add(site.at as usize);
    let start = sites.iter().map(at).min().unwrap_or(base);
    start
        ..sites
            .iter()
            .map(at)
            .max()
            .map_or(start, |last| last.saturating_add(CALL_LEN))
}

/// Redirects all calls, or none. A reload waits until no thread is inside a call or a span of `together`.
///
/// # Errors
/// If any call is not what it should be, or memory cannot be set up. Nothing stays patched then.
///
/// # Safety
/// Every `at` must lie in mapped code of this process that no thread is running, and every `replacement` must have
/// the signature of its `expected` function. The spans must lie in mapped code too.
pub(crate) unsafe fn redirect(calls: &[Redirect], together: &[Range<usize>]) -> Result<(), Error> {
    for call in calls {
        // SAFETY: `at` is mapped code (caller).
        let code = unsafe { ptr::read_unaligned(call.at as *const [u8; CALL_LEN]) };
        if call_target(call.at, code) != Some(call.expected) {
            return Err(Error::UnexpectedCode(call.at));
        }
    }
    let Some(first) = calls.first() else {
        return Ok(());
    };
    let size = calls
        .len()
        .checked_mul(STUB_LEN)
        .and_then(|size| size.checked_next_multiple_of(PAGE))
        .ok_or(Error::NoMemoryNearby)?;
    let stubs = allocate_near(first.at, size).ok_or(Error::NoMemoryNearby)?;
    let mut edits = Vec::with_capacity(calls.len());
    for (call, stub) in calls.iter().zip((stubs..).step_by(STUB_LEN)) {
        let target = stub.checked_add(JUMP.len()).ok_or(Error::NoMemoryNearby)?;
        // SAFETY: the allocation has STUB_LEN writable bytes for every call.
        unsafe {
            ptr::write(stub as *mut [u8; JUMP.len()], JUMP);
            ptr::write_unaligned(target as *mut usize, call.replacement);
        }
        let operand = call.at.checked_add(1).ok_or(Error::NoMemoryNearby)?;
        let old = call_offset(call.at, call.expected).ok_or(Error::NoMemoryNearby)?;
        let new = call_offset(call.at, stub).ok_or(Error::NoMemoryNearby)?;
        edits.push((operand, old, new));
    }
    let mut previous = 0;
    // hot: a page of the mod, not of the game.
    // SAFETY: our own allocation.
    if unsafe { VirtualProtect(stubs as *const c_void, size, PAGE_EXECUTE_READ, &raw mut previous) } == 0 {
        return Err(Error::Protected(stubs));
    }
    let alone = calls
        .iter()
        .filter(|call| !together.iter().any(|span| span.contains(&call.at)));
    let ranges: Vec<_> = together
        .iter()
        .map(|span| (span.start, span.len()))
        .chain(alone.map(|call| (call.at, CALL_LEN)))
        .collect();
    // SAFETY: mapped code (caller). `write_all` neither allocates nor locks.
    unsafe { hot::edit(&ranges, || write_all(&edits)) }.unwrap_or(Err(Error::Busy))
}

/// Writes the new operand of every `(address, old, new)`, or puts back the old ones.
///
/// # Safety
/// The addresses must be operands of verified call instructions.
unsafe fn write_all(edits: &[(usize, i32, i32)]) -> Result<(), Error> {
    for (index, &(operand, _, new)) in edits.iter().enumerate() {
        // SAFETY: the operand of a verified call instruction.
        if !unsafe { write_code(operand, new) } {
            for &(operand, old, _) in edits.iter().take(index) {
                // SAFETY: as above; it was writable a moment ago.
                unsafe { write_code(operand, old) };
            }
            return Err(Error::Protected(operand));
        }
    }
    Ok(())
}

/// # Safety
/// `at` must point at the four operand bytes of a call instruction.
unsafe fn write_code(at: usize, operand: i32) -> bool {
    let address = at as *mut c_void;
    let size = mem::size_of::<i32>();
    let mut protection = 0;
    // SAFETY: mapped code (caller); the original protection is restored.
    unsafe {
        if VirtualProtect(address, size, PAGE_EXECUTE_READWRITE, &raw mut protection) == 0 {
            return false;
        }
        ptr::write_unaligned(address.cast(), operand);
        VirtualProtect(address, size, protection, &raw mut protection);
        FlushInstructionCache(GetCurrentProcess(), address, size);
    }
    true
}

/// Writable memory below `origin`, near enough for a `call rel32` anywhere in the executable.
fn allocate_near(origin: usize, size: usize) -> Option<usize> {
    let lowest = origin.saturating_sub(0x4000_0000);
    let mut at = origin.checked_sub(origin.checked_rem(GRANULARITY)?)?;
    while at > lowest {
        let mut region = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: only queries; `region` is a valid out-pointer of the size given.
        let known = unsafe { VirtualQuery(at as *const c_void, &raw mut region, mem::size_of_val(&region)) };
        if known == 0 {
            return None;
        }
        if region.State == MEM_FREE {
            if region.RegionSize >= size {
                // SAFETY: asks for new memory at a free address; null if that fails.
                let memory =
                    unsafe { VirtualAlloc(at as *const c_void, size, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
                if !memory.is_null() {
                    return Some(memory as usize);
                }
            }
        } else {
            // Skips all of it at once. `BaseAddress` is only the page of `at`, and asking for every page of the
            // executable takes about a second.
            at = region.AllocationBase as usize;
        }
        at = at.checked_sub(GRANULARITY)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::slice;

    #[test]
    fn finds_near_memory_quickly() {
        let origin = finds_near_memory_quickly as *const () as usize;
        let started = std::time::Instant::now();
        let memory = allocate_near(origin, PAGE).unwrap();
        assert!(started.elapsed().as_millis() < 50, "{:?}", started.elapsed());
        assert!(call_offset(origin, memory).is_some());
    }

    #[test]
    fn redirects_real_code() {
        extern "system" fn replacement() -> usize {
            42
        }
        // `sub rsp, 28h; call +5; add rsp, 28h; ret`, then `mov eax, 7; ret` as the callee.
        let code: [u8; 20] = [
            0x48, 0x83, 0xec, 0x28, 0xe8, 5, 0, 0, 0, 0x48, 0x83, 0xc4, 0x28, 0xc3, 0xb8, 7, 0, 0, 0, 0xc3,
        ];
        // SAFETY: runs a tiny function from memory made for it.
        unsafe {
            let memory = VirtualAlloc(ptr::null(), PAGE, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE);
            assert!(!memory.is_null());
            ptr::copy_nonoverlapping(code.as_ptr(), memory.cast(), code.len());
            let run = function!(memory as usize => extern "system" fn() -> usize);
            assert_eq!(run(), 7);
            let at = memory as usize + 4;
            let good = Redirect {
                at,
                expected: memory as usize + 14,
                replacement: replacement as *const () as usize,
            };
            let bad = Redirect { expected: at, ..good };
            assert_eq!(redirect(&[good, bad], &[]), Err(Error::UnexpectedCode(at)));
            assert_eq!(run(), 7, "nothing may change when one call is wrong");
            let start = memory as usize;
            let span = start..start + 14;
            assert_eq!(redirect(&[good], slice::from_ref(&span)), Ok(()));
            assert_eq!(run(), 42);
            let mut now = ptr::read(memory.cast::<[u8; 20]>());
            assert_ne!(now, code);
            if cfg!(feature = "debug-tools") {
                hot::overlay(start, &mut now);
                assert_eq!(now, code, "a reload must know the old code");
            }
        }
    }
}
