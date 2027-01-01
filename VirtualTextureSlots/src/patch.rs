//! Preflight and rollback for byte patches and `call rel32` redirects on quiescent code.

#![expect(clippy::disallowed_methods, reason = "The only module that changes page protection")]

use core::{ffi::c_void, mem, ptr, slice};
use std::fmt;

use crate::hot;

use windows_sys::Win32::System::{
    Diagnostics::Debug::FlushInstructionCache,
    Memory::{
        MEM_COMMIT, MEM_FREE, MEM_RELEASE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ,
        PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect, VirtualQuery,
    },
    Threading::GetCurrentProcess,
};

const CALL: u8 = 0xe8;
const CALL_LEN: usize = 5;
const JUMP: [u8; 6] = [0xff, 0x25, 0, 0, 0, 0];
const STUB_LEN: usize = 16;
const PAGE: usize = 0x1000;
const GRANULARITY: usize = 0x1_0000;

/// One redirected `call rel32` site.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Redirect {
    pub(crate) at: usize,
    pub(crate) expected: usize,
    pub(crate) replacement: usize,
}

/// One exact byte replacement.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BytePatch<'a> {
    pub(crate) at: usize,
    pub(crate) expected: &'a [u8],
    pub(crate) replacement: &'a [u8],
}

/// Rollback failure means some changes or page protections may remain.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    UnexpectedCode(usize),
    NoMemoryNearby,
    Protected(usize),
    Overlap(usize),
    Flush(usize),
    Rollback(usize),
    Busy,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedCode(at) => write!(f, "unexpected code at {at:#x}"),
            Self::NoMemoryNearby => f.write_str("no free memory near the game code"),
            Self::Protected(at) => write!(f, "could not change protection at {at:#x}"),
            Self::Overlap(at) => write!(f, "overlapping edits at {at:#x}"),
            Self::Flush(at) => write!(f, "could not flush the instruction cache at {at:#x}"),
            Self::Rollback(at) => write!(f, "rollback failed at {at:#x}; changes may remain"),
            Self::Busy => f.write_str("a thread stayed inside the code to change"),
        }
    }
}

/// Target of a `call rel32` instruction at `at`.
#[must_use]
pub(crate) fn call_target(at: usize, code: [u8; CALL_LEN]) -> Option<usize> {
    let [CALL, offset @ ..] = code else {
        return None;
    };
    let next = at.checked_add(CALL_LEN)?;
    next.checked_add_signed(i32::from_le_bytes(offset).try_into().ok()?)
}

/// Relative 32-bit operand making a `call`/`jmp` at `at` reach `target`.
#[must_use]
pub(crate) fn call_offset(at: usize, target: usize) -> Option<i32> {
    let next = at.checked_add(CALL_LEN)?;
    target.checked_signed_diff(next)?.try_into().ok()
}

#[cfg(kani)]
#[kani::proof]
fn rel32_round_trip() {
    let (site, target): (usize, usize) = kani::any();
    let next = site as i128 + 5;
    let delta = target as i128 - next;
    let fits = next <= usize::MAX as i128 && (i32::MIN as i128..=i32::MAX as i128).contains(&delta);
    let result = call_offset(site, target);
    assert_eq!(result.is_some(), fits);
    if let Some(offset) = result {
        let [a, b, c, d] = offset.to_le_bytes();
        assert_eq!(call_target(site, [0xe8, a, b, c, d]), Some(target));
    }
}

struct Edit {
    at: usize,
    old: Vec<u8>,
    new: Vec<u8>,
    protection: Option<u32>,
}

/// Preflights a group, then restores the original bytes and protections on failure.
///
/// # Errors
/// Fails on mismatches, overlap, page protection or cache errors. Reports a failed rollback separately.
///
/// # Safety
/// Every expected range must be readable. Keep all other threads from executing or mutating these sites.
pub(crate) unsafe fn apply_bytes(patches: &[BytePatch<'_>]) -> Result<(), Error> {
    let mut edits = Vec::with_capacity(patches.len());
    for patch in patches {
        if patch.expected.len() != patch.replacement.len() || patch.expected.is_empty() {
            return Err(Error::UnexpectedCode(patch.at));
        }
        // SAFETY: `at` is mapped memory (caller).
        let current = unsafe { slice::from_raw_parts(patch.at as *const u8, patch.expected.len()) };
        if current != patch.expected {
            return Err(Error::UnexpectedCode(patch.at));
        }
        edits.push(Edit {
            at: patch.at,
            old: patch.expected.to_vec(),
            new: patch.replacement.to_vec(),
            protection: None,
        });
    }
    // SAFETY: all sites were verified above.
    unsafe { commit(&mut edits) }
}

/// Redirects a group of calls after validating all targets.
///
/// # Errors
/// Fails on target mismatch, allocation, overlap, page protection or cache errors.
///
/// # Safety
/// Every call must be readable and free from concurrent execution or mutation. Each `replacement` must match
/// the ABI of `expected`.
pub(crate) unsafe fn redirect(calls: &[Redirect]) -> Result<(), Error> {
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
        .and_then(|n| n.checked_next_multiple_of(PAGE))
        .ok_or(Error::NoMemoryNearby)?;
    let stubs = allocate_near(first.at, size).ok_or(Error::NoMemoryNearby)?;
    // SAFETY: verified calls and a fresh writable allocation large enough for all stubs.
    let result = unsafe { install_redirects(calls, stubs, size) };
    if !matches!(result, Ok(()) | Err(Error::Rollback(_))) {
        // SAFETY: no call can reach these stubs after a successful rollback or failed preflight.
        unsafe { VirtualFree(stubs as *mut c_void, 0, MEM_RELEASE) };
    }
    result
}

unsafe fn install_redirects(calls: &[Redirect], stubs: usize, size: usize) -> Result<(), Error> {
    let mut edits = Vec::with_capacity(calls.len());
    for (call, stub) in calls.iter().zip((stubs..).step_by(STUB_LEN)) {
        let target = stub.checked_add(JUMP.len()).ok_or(Error::NoMemoryNearby)?;
        // SAFETY: freshly allocated writable stub page.
        unsafe {
            ptr::write(stub as *mut [u8; JUMP.len()], JUMP);
            ptr::write_unaligned(target as *mut usize, call.replacement);
        }
        let encode = |to| {
            let [a, b, c, d] = call_offset(call.at, to).ok_or(Error::NoMemoryNearby)?.to_le_bytes();
            Ok::<_, Error>(vec![CALL, a, b, c, d])
        };
        edits.push(Edit {
            at: call.at,
            old: encode(call.expected)?,
            new: encode(stub)?,
            protection: None,
        });
    }
    let mut prev = 0;
    // SAFETY: our freshly written stub allocation.
    unsafe {
        if VirtualProtect(stubs as *const c_void, size, PAGE_EXECUTE_READ, &raw mut prev) == 0 {
            return Err(Error::Protected(stubs));
        }
        if FlushInstructionCache(GetCurrentProcess(), stubs as *const c_void, size) == 0 {
            return Err(Error::Flush(stubs));
        }
        commit(&mut edits)
    }
}

/// The only way to the game: a debug build must know every edit to undo it for a reload.
unsafe fn commit(edits: &mut [Edit]) -> Result<(), Error> {
    let ranges: Vec<_> = edits.iter().map(|edit| (edit.at, edit.new.len())).collect();
    // SAFETY: the caller verified all sites. `write_all` neither allocates nor locks.
    unsafe { hot::edit(&ranges, || write_all(edits, VirtualProtect)) }.unwrap_or(Err(Error::Busy))
}

type Protect = unsafe extern "system" fn(*const c_void, usize, u32, *mut u32) -> i32;

unsafe fn write_all(edits: &mut [Edit], protect: Protect) -> Result<(), Error> {
    edits.sort_unstable_by_key(|edit| edit.at);
    let mut end = 0;
    for edit in edits.iter() {
        if edit.at < end {
            return Err(Error::Overlap(edit.at));
        }
        end = edit
            .at
            .checked_add(edit.new.len())
            .ok_or(Error::UnexpectedCode(edit.at))?;
        // VirtualProtect reports the prior protection of the first page only.
        let mut region = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: the region information is written into a local structure of the requested size.
        let known = unsafe { VirtualQuery(edit.at as *const c_void, &raw mut region, mem::size_of_val(&region)) };
        if known == 0
            || region.State != MEM_COMMIT
            || end > (region.BaseAddress as usize).saturating_add(region.RegionSize)
        {
            return Err(Error::Protected(edit.at));
        }
    }
    for edit in edits.iter_mut() {
        // SAFETY: all sites were verified before the first write.
        if let Err(mut failure) = unsafe { write_code(edit, protect) } {
            for done in edits.iter_mut().rev().filter(|e| e.protection.is_some()) {
                mem::swap(&mut done.old, &mut done.new);
                // SAFETY: includes the current edit if the copy succeeded but restore or flush failed.
                if unsafe { write_code(done, protect) }.is_err() {
                    failure = Error::Rollback(done.at);
                }
            }
            return Err(failure);
        }
    }
    Ok(())
}

unsafe fn write_code(edit: &mut Edit, protect: Protect) -> Result<(), Error> {
    let address = edit.at as *mut c_void;
    let size = edit.new.len();
    let mut previous = 0;
    // SAFETY: caller verified this single-protection range and owns the independent source bytes.
    unsafe {
        if protect(address, size, PAGE_EXECUTE_READWRITE, &raw mut previous) == 0 {
            return Err(Error::Protected(edit.at));
        }
        let original = *edit.protection.get_or_insert(previous);
        ptr::copy_nonoverlapping(edit.new.as_ptr(), address.cast(), size);
        let restored = protect(address, size, original, &raw mut previous) != 0;
        let flushed = FlushInstructionCache(GetCurrentProcess(), address, size) != 0;
        if !restored {
            return Err(Error::Protected(edit.at));
        }
        if !flushed {
            return Err(Error::Flush(edit.at));
        }
        Ok(())
    }
}

fn allocate_near(origin: usize, size: usize) -> Option<usize> {
    let lowest = origin.saturating_sub(0x4000_0000);
    let mut at = origin.checked_sub(origin.checked_rem(GRANULARITY)?)?;
    while at > lowest {
        let mut region = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: queries virtual memory info into a valid struct.
        let known = unsafe { VirtualQuery(at as *const c_void, &raw mut region, mem::size_of_val(&region)) };
        if known == 0 {
            return None;
        }
        if region.State == MEM_FREE {
            if region.RegionSize >= size {
                // SAFETY: allocates fresh RW memory at a free address.
                let mem_ptr =
                    unsafe { VirtualAlloc(at as *const c_void, size, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
                if !mem_ptr.is_null() {
                    return Some(mem_ptr as usize);
                }
            }
        } else {
            at = region.AllocationBase as usize;
        }
        at = at.checked_sub(GRANULARITY)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_encoding_round_trips() {
        for (at, target) in [(0x1000, 0x9000), (0x9000, 0x1000), (0x1000, 0x1005)] {
            let offset = call_offset(at, target).unwrap().to_le_bytes();
            let code = [CALL, offset[0], offset[1], offset[2], offset[3]];
            assert_eq!(call_target(at, code), Some(target));
        }
        assert_eq!(call_offset(0x1000, 0x1_0000_0000), None);
    }

    #[test]
    fn overlapping_sites_leave_the_buffer_unchanged() {
        let mut buf = [1_u8, 2, 3];
        let at = buf.as_mut_ptr() as usize;
        let patches = [
            BytePatch {
                at: at.wrapping_add(1),
                expected: &[2, 3],
                replacement: &[8, 8],
            },
            BytePatch {
                at,
                expected: &[1, 2],
                replacement: &[9, 9],
            },
        ];
        // SAFETY: both ranges lie in this local buffer.
        let result = unsafe { apply_bytes(&patches) };
        assert_eq!(result, Err(Error::Overlap(at.wrapping_add(1))));
        assert_eq!(buf, [1, 2, 3]);
    }

    #[test]
    fn failed_restore_rolls_back_current_and_previous_pages() {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        use windows_sys::Win32::System::Memory::PAGE_READONLY;

        unsafe extern "system" fn fail_first_restore(at: *const c_void, len: usize, mode: u32, old: *mut u32) -> i32 {
            static FAILED: AtomicBool = AtomicBool::new(false);
            if mode == PAGE_READONLY && !FAILED.swap(true, Relaxed) {
                return 0;
            }
            // SAFETY: all other operations forward the caller's verified ranges.
            unsafe { VirtualProtect(at, len, mode, old) }
        }

        // SAFETY: both pages belong exclusively to this test until VirtualFree.
        unsafe {
            let pages = VirtualAlloc(ptr::null(), 2 * PAGE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
            assert!(!pages.is_null());
            let second = pages.byte_add(PAGE);
            let mut previous = 0;
            assert_ne!(VirtualProtect(second, PAGE, PAGE_READONLY, &raw mut previous), 0);
            let mut edits = [pages, second].map(|page| Edit {
                at: page as usize,
                old: vec![0],
                new: vec![1],
                protection: None,
            });
            let result = write_all(&mut edits, fail_first_restore);
            let bytes = [pages.cast::<u8>().read(), second.cast::<u8>().read()];
            let mut info = MEMORY_BASIC_INFORMATION::default();
            let queried = VirtualQuery(second, &raw mut info, mem::size_of_val(&info));
            assert_ne!(VirtualFree(pages, 0, MEM_RELEASE), 0);
            assert_eq!(result, Err(Error::Protected(second as usize)));
            assert_eq!(bytes, [0, 0]);
            assert_ne!(queried, 0);
            assert_eq!(info.Protect, PAGE_READONLY);
        }
    }

    #[test]
    fn byte_patch_rejects_mismatch_without_partial_writes() {
        let mut buf = [1_u8, 2, 3, 4];
        let base = buf.as_mut_ptr() as usize;
        let bad = [
            BytePatch {
                at: base,
                expected: &[1, 2],
                replacement: &[9, 9],
            },
            BytePatch {
                at: base + 2,
                expected: &[9, 9],
                replacement: &[8, 8],
            },
        ];
        // SAFETY: `buf` is owned stack memory.
        assert_eq!(unsafe { apply_bytes(&bad) }, Err(Error::UnexpectedCode(base + 2)));
        assert_eq!(buf, [1, 2, 3, 4]);
    }
}
