//! Every write to the game: redirected `call rel32` instructions, replaced instructions, and numbers or pointers. The
//! called functions stay untouched, so other mods can still hook them.

#![expect(clippy::disallowed_methods, reason = "the only module that changes page protection")]

use core::{ffi::c_void, mem, ptr, slice};
use std::fmt;

use mod_core::rel32::{CALL_LEN, call_offset, call_target};
use windows_sys::Win32::System::{
    Diagnostics::Debug::FlushInstructionCache,
    Memory::{
        MEM_COMMIT, MEM_FREE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
        PAGE_READWRITE, VirtualAlloc, VirtualProtect, VirtualQuery,
    },
    Threading::GetCurrentProcess,
};

use crate::hot;

/// `jmp [rip+0]`, followed by the 8-byte target.
const JUMP: [u8; 6] = [0xff, 0x25, 0, 0, 0, 0];
/// `JUMP`, its target, and padding.
const STUB_LEN: usize = 16;
const PAGE: usize = 0x1000;
/// Allocation granularity of `VirtualAlloc`.
const GRANULARITY: usize = 0x1_0000;

/// One redirected call.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Redirect {
    /// Address of the `call` instruction.
    pub(crate) at: usize,
    /// The function it has to point at now.
    pub(crate) expected: usize,
    /// The function it will point at.
    pub(crate) replacement: usize,
}

/// Why nothing was patched.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    /// The instruction at this address is not the expected call.
    UnexpectedCode(usize),
    /// No free memory within reach of this address.
    NoMemoryNearby,
    /// Windows refused to make code writable.
    Protected(usize),
    /// The processor runs too few threads at once for this change.
    TooFewCpus,
    /// Two changes of a group are in the same place.
    Overlap(usize),
    /// Undoing a failed change failed as well.
    Rollback(usize),
    /// A thread stayed inside the code to change, or a newer copy of a debug build took over.
    Busy,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedCode(at) => write!(f, "unexpected code at {at:#x}"),
            Self::NoMemoryNearby => f.write_str("no free memory near the game code"),
            Self::Protected(at) => write!(f, "could not write at {at:#x}"),
            Self::TooFewCpus => f.write_str("too few processor threads"),
            Self::Overlap(at) => write!(f, "overlapping changes at {at:#x}"),
            Self::Rollback(at) => write!(f, "could not undo the change at {at:#x}"),
            Self::Busy => f.write_str("a thread stayed inside the code to change"),
        }
    }
}

/// Bytes of the game to replace, already checked.
struct Edit {
    at: usize,
    old: Vec<u8>,
    new: Vec<u8>,
    /// Access to its page before the first write.
    access: Option<u32>,
}

impl Edit {
    fn new(at: usize, old: &[u8], new: &[u8]) -> Self {
        Self {
            at,
            old: old.to_vec(),
            new: new.to_vec(),
            access: None,
        }
    }
}

/// Redirects all calls, or none.
///
/// # Errors
/// If any call is not what it should be, or memory cannot be set up. Nothing stays patched then.
///
/// # Safety
/// Every `at` must lie in mapped code of this process that no thread is running, and every `replacement` must have
/// the signature of its `expected` function.
pub(crate) unsafe fn redirect(calls: &[Redirect]) -> Result<(), Error> {
    // SAFETY: as here.
    unsafe { both(calls, &[]) }
}

/// Redirects all calls and replaces instructions in all places, or changes nothing.
///
/// # Errors
/// As [`redirect`].
///
/// # Safety
/// As [`redirect`] and [`splice`].
pub(crate) unsafe fn both(calls: &[Redirect], places: &[Splice<'_>]) -> Result<(), Error> {
    // SAFETY: as here. Everything is checked before the first write.
    unsafe {
        let mut edits = redirect_edits(calls)?;
        edits.extend(splice_edits(places)?);
        commit(&mut edits)
    }
}

/// # Safety
/// As [`redirect`].
unsafe fn redirect_edits(calls: &[Redirect]) -> Result<Vec<Edit>, Error> {
    for call in calls {
        // SAFETY: `at` is mapped code (caller).
        let code = unsafe { ptr::read_unaligned(call.at as *const [u8; CALL_LEN]) };
        if call_target(call.at, code) != Some(call.expected) {
            return Err(Error::UnexpectedCode(call.at));
        }
    }
    let Some(first) = calls.first() else {
        return Ok(Vec::new());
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
        let old = call_offset(call.at, call.expected).ok_or(Error::NoMemoryNearby)?;
        let new = call_offset(call.at, stub).ok_or(Error::NoMemoryNearby)?;
        let at = call.at.checked_add(1).ok_or(Error::NoMemoryNearby)?;
        edits.push(Edit::new(at, &old.to_le_bytes(), &new.to_le_bytes()));
    }
    // SAFETY: our own allocation.
    unsafe { make_executable(stubs, size)? };
    Ok(edits)
}

/// # Safety
/// `at` must be `size` bytes of our own memory, with finished code.
unsafe fn make_executable(at: usize, size: usize) -> Result<(), Error> {
    let mut previous = 0;
    // SAFETY: our own memory (caller).
    unsafe {
        if VirtualProtect(at as *const c_void, size, PAGE_EXECUTE_READ, &raw mut previous) == 0 {
            return Err(Error::Protected(at));
        }
        FlushInstructionCache(GetCurrentProcess(), at as *const c_void, size);
    }
    Ok(())
}

/// Replaces bytes in all places, `(at, expected, new)`, or none. Numbers and pointers change at once for other threads.
///
/// # Errors
/// If any place does not hold what it should. Nothing changes then.
///
/// # Safety
/// Every `at` must be mapped memory of the game or a library, and whoever reads the new bytes must be fine with them.
pub(crate) unsafe fn replace(places: &[(usize, &[u8], &[u8])]) -> Result<(), Error> {
    let mut edits = Vec::with_capacity(places.len());
    for &(at, expected, new) in places {
        // SAFETY: mapped memory (caller).
        if expected.len() != new.len() || unsafe { slice::from_raw_parts(at as *const u8, expected.len()) } != expected
        {
            return Err(Error::UnexpectedCode(at));
        }
        edits.push(Edit::new(at, expected, new));
    }
    // SAFETY: verified above (caller for the rest).
    unsafe { commit(&mut edits) }
}

/// The only way to the game: a debug build must know every change to undo it for a reload.
///
/// # Safety
/// The edits must be verified and still match the code.
unsafe fn commit(edits: &mut [Edit]) -> Result<(), Error> {
    let ranges: Vec<_> = edits.iter().map(|edit| (edit.at, edit.new.len())).collect();
    // SAFETY: as here. `write_all` neither allocates nor locks.
    unsafe { hot::edit(&ranges, || write_all(edits, VirtualProtect)) }.unwrap_or(Err(Error::Busy))
}

type Protect = unsafe extern "system" fn(*const c_void, usize, u32, *mut u32) -> i32;

/// Makes all changes, or none.
///
/// # Safety
/// As [`commit`]; `protect` must do what `VirtualProtect` does.
unsafe fn write_all(edits: &mut [Edit], protect: Protect) -> Result<(), Error> {
    edits.sort_unstable_by_key(|edit| edit.at);
    let mut end = 0;
    for edit in edits.iter() {
        if edit.at < end {
            return Err(Error::Overlap(edit.at));
        }
        end = edit.at.saturating_add(edit.new.len());
    }
    for edit in edits.iter_mut() {
        // SAFETY: verified code (caller).
        if let Err(mut failure) = unsafe { write_code(edit, protect) } {
            // Also this one, if only the old access could not be restored.
            for done in edits.iter_mut().rev().filter(|edit| edit.access.is_some()) {
                mem::swap(&mut done.old, &mut done.new);
                // SAFETY: as above; it was writable a moment ago.
                if unsafe { write_code(done, protect) }.is_err() {
                    failure = Error::Rollback(done.at);
                }
            }
            return Err(failure);
        }
    }
    Ok(())
}

/// Code to run in place of some instructions.
pub(crate) struct Splice<'a> {
    pub(crate) at: usize,
    /// The instructions to replace: whole ones, at least 5 bytes, nothing jumps between them.
    pub(crate) expected: &'a [u8],
    /// Runs instead, then the code after the replaced instructions.
    pub(crate) code: Vec<u8>,
}

/// Appends a call of `function`.
pub(crate) fn call(code: &mut Vec<u8>, function: usize) {
    // `call [rip+2]; jmp +8`, then the address.
    code.extend([0xff, 0x15, 2, 0, 0, 0, 0xeb, 8]);
    code.extend(function.to_le_bytes());
}

/// Appends a jump to `target`, which changes no register.
pub(crate) fn jump(code: &mut Vec<u8>, target: usize) {
    code.extend(JUMP);
    code.extend(target.to_le_bytes());
}

/// Replaces instructions in all places, or none.
///
/// # Errors
/// As [`redirect`].
///
/// # Safety
/// Every `at` must lie in mapped code of this process that no thread is running, and the new code must do what the
/// code around it needs.
pub(crate) unsafe fn splice(places: &[Splice<'_>]) -> Result<(), Error> {
    // SAFETY: as here.
    unsafe { both(&[], places) }
}

/// # Safety
/// As [`splice`].
unsafe fn splice_edits(places: &[Splice<'_>]) -> Result<Vec<Edit>, Error> {
    for place in places {
        // SAFETY: mapped code (caller).
        let code = unsafe { slice::from_raw_parts(place.at as *const u8, place.expected.len()) };
        if code != place.expected || code.len() < CALL_LEN {
            return Err(Error::UnexpectedCode(place.at));
        }
    }
    let Some(first) = places.first() else {
        return Ok(Vec::new());
    };
    let memory = allocate_near(first.at, PAGE).ok_or(Error::NoMemoryNearby)?;
    let mut code = Vec::new();
    let mut edits = Vec::with_capacity(places.len());
    for place in places {
        let start = memory.checked_add(code.len()).ok_or(Error::NoMemoryNearby)?;
        let offset = call_offset(place.at, start).ok_or(Error::NoMemoryNearby)?;
        let mut new = vec![0xe9];
        new.extend(offset.to_le_bytes());
        new.resize(place.expected.len(), 0x90);
        edits.push(Edit::new(place.at, place.expected, &new));
        code.extend(&place.code);
        let next = place.at.checked_add(place.expected.len());
        jump(&mut code, next.ok_or(Error::NoMemoryNearby)?);
    }
    if code.len() > PAGE {
        return Err(Error::NoMemoryNearby);
    }
    // SAFETY: our own page, large enough.
    unsafe {
        ptr::copy_nonoverlapping(code.as_ptr(), memory as *mut u8, code.len());
        make_executable(memory, PAGE)?;
    }
    Ok(edits)
}

/// # Safety
/// The bytes at `edit.at` must be whole instructions, or the operand of one, or data that the new bytes can replace.
unsafe fn write_code(edit: &mut Edit, protect: Protect) -> Result<(), Error> {
    let address = edit.at as *mut c_void;
    let size = edit.new.len();
    let mut previous = 0;
    // SAFETY: mapped code (caller); the original protection is restored. Only aligned numbers are written as such.
    unsafe {
        if protect(address, size, PAGE_EXECUTE_READWRITE, &raw mut previous) == 0 {
            return Err(Error::Protected(edit.at));
        }
        let access = *edit.access.get_or_insert(previous);
        // Other threads may use a pointer or an entry of an export table meanwhile, so they must never see half of it.
        if let (Ok(new), true) = (edit.new.as_slice().try_into(), edit.at.is_multiple_of(8)) {
            ptr::write_volatile(address.cast(), u64::from_le_bytes(new));
        } else if let (Ok(new), true) = (edit.new.as_slice().try_into(), edit.at.is_multiple_of(4)) {
            ptr::write_volatile(address.cast(), u32::from_le_bytes(new));
        } else {
            ptr::copy_nonoverlapping(edit.new.as_ptr(), address.cast(), size);
        }
        let restored = protect(address, size, access, &raw mut previous) != 0;
        FlushInstructionCache(GetCurrentProcess(), address, size);
        if restored {
            Ok(())
        } else {
            Err(Error::Protected(edit.at))
        }
    }
}

/// A jump to `target` in new memory that an export table of `module` can point at: at most 4 GB above it.
pub(crate) fn jump_above(module: usize, target: usize) -> Option<usize> {
    let mut code = Vec::new();
    jump(&mut code, target);
    let memory = (1..0xf000_usize).step_by(16).find_map(|step| {
        let at = module.checked_add(step.checked_mul(GRANULARITY)?)?;
        // SAFETY: asks for new memory; null if the address is taken.
        let memory = unsafe { VirtualAlloc(at as *const c_void, PAGE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
        (!memory.is_null()).then_some(memory as usize)
    })?;
    // SAFETY: our own page, large enough.
    unsafe {
        ptr::copy_nonoverlapping(code.as_ptr(), memory as *mut u8, code.len());
        make_executable(memory, PAGE).ok()?;
    }
    Some(memory)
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

    #[test]
    fn finds_near_memory_quickly() {
        let origin = finds_near_memory_quickly as *const () as usize;
        let started = std::time::Instant::now();
        let memory = allocate_near(origin, PAGE).unwrap();
        assert!(started.elapsed().as_millis() < 50, "{:?}", started.elapsed());
        assert!(call_offset(origin, memory).is_some());
    }

    #[test]
    fn splices_real_code() {
        extern "system" fn twice(value: usize) -> usize {
            value * 2
        }
        // `sub rsp, 28h; mov rcx, 5; mov rax, rcx; add rsp, 28h; ret`.
        let code: [u8; 19] = [
            0x48, 0x83, 0xec, 0x28, 0x48, 0xc7, 0xc1, 5, 0, 0, 0, 0x48, 0x89, 0xc8, 0x48, 0x83, 0xc4, 0x28, 0xc3,
        ];
        // SAFETY: runs a tiny function from memory made for it.
        unsafe {
            let memory = VirtualAlloc(ptr::null(), PAGE, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE);
            assert!(!memory.is_null());
            ptr::copy_nonoverlapping(code.as_ptr(), memory.cast(), code.len());
            let run = function!(memory as usize => extern "system" fn() -> usize);
            assert_eq!(run(), 5);
            let mut replacement = code[4..11].to_vec();
            call(&mut replacement, twice as *const () as usize);
            let good = || Splice {
                at: memory as usize + 4,
                expected: &code[4..14],
                code: replacement.clone(),
            };
            let bad = Splice {
                at: memory as usize,
                ..good()
            };
            assert_eq!(splice(&[good(), bad]), Err(Error::UnexpectedCode(memory as usize)));
            assert_eq!(run(), 5, "nothing may change when one place is wrong");
            assert_eq!(splice(&[good()]), Ok(()));
            assert_eq!(run(), 10);
        }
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
            assert_eq!(redirect(&[good, bad]), Err(Error::UnexpectedCode(at)));
            assert_eq!(run(), 7, "nothing may change when one call is wrong");
            let wrong = Splice {
                at: memory as usize,
                expected: &[0x90; 5],
                code: Vec::new(),
            };
            assert_eq!(both(&[good], &[wrong]), Err(Error::UnexpectedCode(memory as usize)));
            assert_eq!(run(), 7, "nothing may change when other code is wrong");
            assert_eq!(redirect(&[good]), Ok(()));
            assert_eq!(run(), 42);
        }
    }
    #[test]
    fn overlapping_places_change_nothing() {
        let memory = [1_u8, 2, 3];
        let at = memory.as_ptr() as usize;
        // SAFETY: both places lie in this array.
        let result = unsafe { replace(&[(at + 1, &[2, 3], &[8, 8]), (at, &[1, 2], &[9, 9])]) };
        assert_eq!(result, Err(Error::Overlap(at + 1)));
        assert_eq!(memory, [1, 2, 3]);
    }

    #[test]
    fn a_failed_change_undoes_the_others() {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        use windows_sys::Win32::System::Memory::PAGE_READONLY;

        unsafe extern "system" fn fail_once(at: *const c_void, size: usize, access: u32, old: *mut u32) -> i32 {
            static FAILED: AtomicBool = AtomicBool::new(false);
            if access == PAGE_READONLY && !FAILED.swap(true, Relaxed) {
                return 0;
            }
            // SAFETY: as here.
            unsafe { VirtualProtect(at, size, access, old) }
        }

        // SAFETY: two pages that only this test uses.
        unsafe {
            let pages = VirtualAlloc(ptr::null(), 2 * PAGE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
            assert!(!pages.is_null());
            let second = pages.byte_add(PAGE);
            let mut previous = 0;
            assert_ne!(VirtualProtect(second, PAGE, PAGE_READONLY, &raw mut previous), 0);
            let mut edits = [pages, second].map(|page| Edit::new(page as usize, &[0], &[1]));
            assert_eq!(write_all(&mut edits, fail_once), Err(Error::Protected(second as usize)));
            assert_eq!([pages.cast::<u8>().read(), second.cast::<u8>().read()], [0, 0]);
            let mut region = MEMORY_BASIC_INFORMATION::default();
            assert_ne!(VirtualQuery(second, &raw mut region, mem::size_of_val(&region)), 0);
            assert_eq!(region.Protect, PAGE_READONLY);
        }
    }
}
