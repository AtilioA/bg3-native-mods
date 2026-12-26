//! Redirects `call rel32` instructions. The called functions stay untouched, so other mods can still hook them.

use core::{ffi::c_void, mem, ptr, slice};
use std::fmt;

use windows_sys::Win32::System::{
    Diagnostics::Debug::FlushInstructionCache,
    Memory::{
        MEM_COMMIT, MEM_FREE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
        PAGE_READWRITE, VirtualAlloc, VirtualProtect, VirtualQuery,
    },
    Threading::GetCurrentProcess,
};

/// Opcode of `call rel32`.
const CALL: u8 = 0xe8;
/// Length of `call rel32`.
const CALL_LEN: usize = 5;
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
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedCode(at) => write!(f, "unexpected code at {at:#x}"),
            Self::NoMemoryNearby => f.write_str("no free memory near the game code"),
            Self::Protected(at) => write!(f, "could not write at {at:#x}"),
            Self::TooFewCpus => f.write_str("too few processor threads"),
        }
    }
}

/// The function a `call rel32` at `at` points at, if it is one.
#[must_use]
pub(crate) fn call_target(at: usize, code: [u8; CALL_LEN]) -> Option<usize> {
    let [CALL, offset @ ..] = code else {
        return None;
    };
    let next = at.checked_add(CALL_LEN)?;
    next.checked_add_signed(i32::from_le_bytes(offset).try_into().ok()?)
}

/// The operand that makes a `call rel32` at `at` reach `target`.
#[must_use]
pub(crate) fn call_offset(at: usize, target: usize) -> Option<i32> {
    let next = at.checked_add(CALL_LEN)?;
    target.checked_signed_diff(next)?.try_into().ok()
}

/// Code at `at` that ends with a relative call or jump, with the operand for `target`.
pub(crate) fn with_target(code: [u8; 5], at: usize, target: usize) -> [u8; 9] {
    // Both are in the same executable, so always in reach.
    let operand = call_offset(at.wrapping_add(4), target).unwrap_or(0).to_le_bytes();
    let mut all = [0; 9];
    for (to, from) in all.iter_mut().zip(code.into_iter().chain(operand)) {
        *to = from;
    }
    all
}

/// Bytes of the game to replace, already checked.
struct Edit {
    at: usize,
    old: Vec<u8>,
    new: Vec<u8>,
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
        write_all(&edits)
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
        edits.push(Edit {
            at: call.at.checked_add(1).ok_or(Error::NoMemoryNearby)?,
            old: old.to_le_bytes().to_vec(),
            new: new.to_le_bytes().to_vec(),
        });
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

/// Makes all changes, or none.
///
/// # Safety
/// The edits must be verified and still match the code.
unsafe fn write_all(edits: &[Edit]) -> Result<(), Error> {
    for (index, edit) in edits.iter().enumerate() {
        // SAFETY: verified code (caller).
        if !unsafe { write_code(edit.at, &edit.new) } {
            for done in edits.iter().take(index) {
                // SAFETY: as above; it was writable a moment ago.
                unsafe { write_code(done.at, &done.old) };
            }
            return Err(Error::Protected(edit.at));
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
        edits.push(Edit {
            at: place.at,
            old: place.expected.to_vec(),
            new,
        });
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
/// The bytes at `at` must be whole instructions, or the operand of one, that `code` can replace.
unsafe fn write_code(at: usize, code: &[u8]) -> bool {
    let address = at as *mut c_void;
    let size = code.len();
    let mut protection = 0;
    // SAFETY: mapped code (caller); the original protection is restored.
    unsafe {
        if VirtualProtect(address, size, PAGE_EXECUTE_READWRITE, &raw mut protection) == 0 {
            return false;
        }
        ptr::copy_nonoverlapping(code.as_ptr(), address.cast(), size);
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

    #[test]
    fn call_encoding_round_trips() {
        for (at, target) in [(0x1000, 0x9000), (0x9000, 0x1000), (0x1000, 0x1005)] {
            let offset = call_offset(at, target).unwrap().to_le_bytes();
            let code = [CALL, offset[0], offset[1], offset[2], offset[3]];
            assert_eq!(call_target(at, code), Some(target));
        }
        assert_eq!(call_target(0x1000, [0xe9, 0, 0, 0, 0]), None);
        assert_eq!(call_offset(0x1000, 0x1_0000_0000), None);
    }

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
            let run: extern "system" fn() -> usize = mem::transmute(memory);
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
            let run: extern "system" fn() -> usize = mem::transmute(memory);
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
}
