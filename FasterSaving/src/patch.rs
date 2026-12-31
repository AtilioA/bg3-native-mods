//! Collects checked edits of game code and writes them all at once. Relays reach hooks beyond 2 GB.

#![expect(clippy::disallowed_methods, reason = "The only module that changes page protection")]

use core::{ffi::c_void, fmt, mem, ptr, slice};
use std::collections::{HashMap, hash_map};

use mod_core::address::{CALL, CALL_LEN, call_offset, call_target};
use windows_sys::Win32::System::{
    Diagnostics::Debug::FlushInstructionCache,
    Memory::{
        MEM_COMMIT, MEM_FREE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
        PAGE_READWRITE, VirtualAlloc, VirtualProtect, VirtualQuery,
    },
    Threading::GetCurrentProcess,
};

use crate::{hot, log};

/// Opcode of `jmp rel32`.
pub(crate) const JUMP: u8 = 0xe9;
/// `jmp qword ptr [rip + 0]`, followed by an 8-byte absolute target.
pub(crate) const ABS_JUMP: [u8; 6] = [0xff, 0x25, 0, 0, 0, 0];
const GRANULARITY: usize = 0x1_0000;
const PAGE: usize = 0x1000;

/// One exact byte replacement.
pub(crate) struct BytePatch<'a> {
    pub(crate) at: usize,
    pub(crate) expected: &'a [u8],
    pub(crate) replacement: &'a [u8],
}

/// Rollback failure means some changes or page protections may remain.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    UnexpectedCode(usize),
    LengthMismatch(usize),
    NoMemoryNearby,
    Protected(usize),
    OutOfRange(usize),
    Overlap(usize),
    Flush(usize),
    Rollback(usize),
    Busy,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedCode(at) => write!(f, "unexpected bytes at {at:#x}"),
            Self::LengthMismatch(at) => write!(f, "patch length mismatch at {at:#x}"),
            Self::NoMemoryNearby => f.write_str("no free memory within 2 GB of game code"),
            Self::Protected(at) => write!(f, "VirtualProtect failed at {at:#x}"),
            Self::OutOfRange(at) => write!(f, "relative call out of range at {at:#x}"),
            Self::Overlap(at) => write!(f, "overlapping edits at {at:#x}"),
            Self::Flush(at) => write!(f, "could not flush the instruction cache at {at:#x}"),
            Self::Rollback(at) => write!(f, "rollback failed at {at:#x}; changes may remain"),
            Self::Busy => f.write_str("a save is running"),
        }
    }
}

struct Edit {
    at: usize,
    old: Vec<u8>,
    new: Vec<u8>,
    protection: Option<u32>,
}

/// Verified edits that `commit` writes together, so no save ever meets only some of them.
#[derive(Default)]
pub(crate) struct Plan {
    edits: Vec<Edit>,
    /// Hook address to the relay that jumps to it.
    relays: HashMap<usize, usize>,
    /// Number of parts left out because the game code differs.
    pub(crate) skipped: u32,
}

impl Plan {
    /// Logs the reason if a part was left out.
    pub(crate) fn check(&mut self, label: &str, result: Result<(), Error>) -> bool {
        let Err(err) = result else { return true };
        self.skipped = self.skipped.saturating_add(1);
        log::line(format_args!("{label}: skipped ({err})"));
        false
    }

    /// Adds a group of byte patches, or nothing if one of them does not match.
    ///
    /// # Safety
    /// Every expected range must be readable, plus one byte.
    pub(crate) unsafe fn bytes(&mut self, patches: &[BytePatch<'_>]) -> Result<(), Error> {
        let mut edits = Vec::with_capacity(patches.len());
        for patch in patches {
            let (mut old, mut new) = (patch.expected.to_vec(), patch.replacement.to_vec());
            if old.len() != new.len() || old.is_empty() {
                return Err(Error::LengthMismatch(patch.at));
            }
            // SAFETY: `at` is mapped memory (caller).
            if unsafe { slice::from_raw_parts(patch.at as *const u8, old.len()) } != old {
                return Err(Error::UnexpectedCode(patch.at));
            }
            // A call returns to the byte after it. With that byte in the range, `hot` sees a thread that is still in
            // the hook and refuses the reload.
            if new.starts_with(&[CALL]) && new.len() == CALL_LEN {
                // SAFETY: the caller allows one byte more.
                let next = unsafe { (patch.at.wrapping_add(CALL_LEN) as *const u8).read() };
                old.push(next);
                new.push(next);
            }
            edits.push(Edit {
                at: patch.at,
                old,
                new,
                protection: None,
            });
        }
        self.edits.append(&mut edits);
        Ok(())
    }

    /// Encodes a near call or jump to `hook`, with NOPs up to `len` bytes.
    pub(crate) fn branch(&mut self, at: usize, len: usize, hook: usize, opcode: u8) -> Result<Vec<u8>, Error> {
        let mut bytes = vec![0x90; len];
        let Some([op, disp @ ..]) = bytes.get_mut(..CALL_LEN) else {
            return Err(Error::LengthMismatch(at));
        };
        *op = opcode;
        let relay = match self.relays.entry(hook) {
            hash_map::Entry::Occupied(entry) => *entry.get(),
            hash_map::Entry::Vacant(entry) => {
                *entry.insert(executable(at, &[ABS_JUMP.as_slice(), &hook.to_le_bytes()].concat())?)
            }
        };
        disp.copy_from_slice(&call_offset(at, relay).ok_or(Error::OutOfRange(at))?.to_le_bytes());
        Ok(bytes)
    }

    /// Replaces a whole instruction sequence with a near call or jump.
    ///
    /// # Safety
    /// As for `bytes`. The hook must follow the register and stack contract of the sequence.
    pub(crate) unsafe fn sequence(&mut self, at: usize, expected: &[u8], hook: usize, opcode: u8) -> Result<(), Error> {
        let replacement = self.branch(at, expected.len(), hook, opcode)?;
        // SAFETY: inherited contract.
        unsafe {
            self.bytes(&[BytePatch {
                at,
                expected,
                replacement: &replacement,
            }])
        }
    }

    /// Redirects `(site, target, hook)` calls and adds the dependent `extra` patches, or adds nothing.
    ///
    /// # Safety
    /// As for `bytes`. Each hook must have the ABI of its target.
    pub(crate) unsafe fn calls(
        &mut self,
        base: usize,
        calls: &[(usize, usize, *const ())],
        extra: Option<BytePatch<'_>>,
    ) -> Result<(), Error> {
        let mut encoded = Vec::with_capacity(calls.len());
        for &(site, target, hook) in calls {
            let at = base.wrapping_add(site);
            // SAFETY: a call in mapped code (caller).
            let old = unsafe { ptr::read_unaligned(at as *const [u8; CALL_LEN]) };
            if call_target(at, old) != Some(base.wrapping_add(target)) {
                return Err(Error::UnexpectedCode(at));
            }
            encoded.push((at, old, self.branch(at, CALL_LEN, hook as usize, CALL)?));
        }
        let patches: Vec<_> = encoded
            .iter()
            .map(|(at, old, new)| BytePatch {
                at: *at,
                expected: old,
                replacement: new,
            })
            .chain(extra)
            .collect();
        // SAFETY: inherited contract.
        unsafe { self.bytes(&patches) }
    }

    /// Writes all edits, or none. The one way to change the game: a debug build must know every edit to undo it.
    ///
    /// # Safety
    /// All sites must still be mapped. At startup, no thread may execute them.
    pub(crate) unsafe fn commit(self) -> Result<(), Error> {
        let mut edits = self.edits;
        let ranges: Vec<_> = edits.iter().map(|edit| (edit.at, edit.new.len())).collect();
        // SAFETY: `bytes` verified all sites. `write_all` neither allocates nor locks.
        unsafe { hot::edit(&ranges, || write_all(&mut edits, VirtualProtect)) }.unwrap_or(Err(Error::Busy))
    }
}

/// Code bytes as the game ships them, even under an edit of this mod.
///
/// # Safety
/// `at` must be mapped for `N` bytes.
pub(crate) unsafe fn stock<const N: usize>(at: usize) -> [u8; N] {
    // SAFETY: inherited contract.
    let mut bytes = unsafe { (at as *const [u8; N]).read_unaligned() };
    hot::overlay(at, &mut bytes);
    bytes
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

/// Puts `code` (at most one page) in its own executable page within reach of `near`.
pub(crate) fn executable(near: usize, code: &[u8]) -> Result<usize, Error> {
    if code.len() > PAGE {
        return Err(Error::LengthMismatch(near));
    }
    let max_dist = 0x7000_0000_usize;
    let lo = near.saturating_sub(max_dist);
    let hi = near.saturating_add(max_dist);

    let mut addr = lo.div_ceil(GRANULARITY).saturating_mul(GRANULARITY);
    while addr < hi {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: querying virtual address space layout.
        let queried = unsafe {
            VirtualQuery(
                addr as *const c_void,
                &raw mut info,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if queried == 0 {
            break;
        }
        let region_base = info.BaseAddress as usize;
        let region_end = region_base.saturating_add(info.RegionSize);
        if info.State == MEM_FREE {
            let candidate = region_base.max(addr).div_ceil(GRANULARITY).saturating_mul(GRANULARITY);
            if candidate.saturating_add(PAGE) <= region_end && candidate < hi {
                // SAFETY: reserves and commits one private page near `near`.
                let ptr = unsafe {
                    VirtualAlloc(
                        candidate as *const c_void,
                        PAGE,
                        MEM_RESERVE | MEM_COMMIT,
                        PAGE_READWRITE,
                    )
                };
                if !ptr.is_null() {
                    let at = ptr as usize;
                    let mut old = 0_u32;
                    // SAFETY: the fresh page is writable and holds all of `code`. It is executable before first use.
                    let ready = unsafe {
                        ptr::copy_nonoverlapping(code.as_ptr(), ptr.cast::<u8>(), code.len());
                        FlushInstructionCache(GetCurrentProcess(), ptr, code.len());
                        VirtualProtect(ptr, PAGE, PAGE_EXECUTE_READ, &raw mut old) != 0
                    };
                    if !ready {
                        return Err(Error::Protected(at));
                    }
                    return Ok(at);
                }
            }
        }
        let next = region_end.max(addr.saturating_add(GRANULARITY));
        if next <= addr {
            break;
        }
        addr = next;
    }
    Err(Error::NoMemoryNearby)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch<'a>(at: usize, expected: &'a [u8], replacement: &'a [u8]) -> BytePatch<'a> {
        BytePatch {
            at,
            expected,
            replacement,
        }
    }

    #[test]
    fn groups_are_added_whole_and_overlaps_write_nothing() {
        let mut code = [1_u8, 2, 3, 4];
        let at = code.as_mut_ptr() as usize;
        let mut plan = Plan::default();
        // SAFETY: all ranges lie in this local buffer.
        unsafe {
            let mismatch = plan.bytes(&[patch(at, &[1], &[9]), patch(at + 2, &[9], &[8])]);
            assert_eq!(mismatch, Err(Error::UnexpectedCode(at + 2)));
            assert!(plan.edits.is_empty());
            plan.bytes(&[patch(at + 1, &[2, 3], &[8, 8]), patch(at, &[1, 2], &[9, 9])])
                .unwrap();
            assert_eq!(plan.commit(), Err(Error::Overlap(at + 1)));
        }
        assert_eq!(code, [1, 2, 3, 4]);
    }

    #[test]
    fn hooked_call_covers_its_return_address() {
        extern "system" fn hook() {}
        // Calls the byte after itself.
        let original = [CALL, 0, 0, 0, 0, 0x57];
        let site = executable(hook as *const () as usize, &original).unwrap();
        let mut plan = Plan::default();
        // SAFETY: the page belongs to this test, and nothing executes it.
        unsafe {
            plan.calls(0, &[(site, site + CALL_LEN, hook as *const ())], None)
                .unwrap();
            assert_eq!(plan.edits.first().map(|edit| edit.new.len()), Some(CALL_LEN + 1));
            plan.commit().unwrap();
            let code = (site as *const [u8; 6]).read_unaligned();
            assert!(code[..5] != original[..5] && code[5] == original[5]);
            // Only a debug build remembers the original.
            let known = if cfg!(feature = "debug-tools") { original } else { code };
            assert_eq!(stock::<6>(site), known);
        }
    }

    #[test]
    fn failed_restore_rolls_back_current_and_previous_pages() {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        use windows_sys::Win32::System::Memory::{MEM_RELEASE, PAGE_READONLY, VirtualFree};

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
}
