//! `COsiSmartBuf` writers. Allocation, I/O and final partial flush stay in Osiris.

use crate::{
    function,
    game::{self, Each},
    log,
    patch::{self, ABS_JUMP, BytePatch, Plan},
};
use core::{
    ffi::CStr,
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

pub(crate) const BUILD: (u32, u32) = (0x683d_959f, 0x9e000);
const FLUSH: usize = 0x32e80;
const STRING: usize = 0x34230;
const UINT: usize = 0x34350;
const THRESHOLD: Each<usize> = Each(0x2aa_bccc, 0x2aa_bbdc);
const STRING_CODE: &[u8] = &[
    0x48, 0x89, 0x5c, 0x24, 8, 0x48, 0x89, 0x74, 0x24, 0x10, 0x57, 0x48, 0x83, 0xec, 0x20,
];
const UINT_CODE: &[u8] = &[
    0x48, 0x89, 0x5c, 0x24, 8, 0x89, 0x54, 0x24, 0x10, 0x57, 0x48, 0x83, 0xec, 0x20,
];
const SMALL: &[u8] = &[0x41, 0xb9, 0, 4, 0, 0];
const LARGE: &[u8] = &[0x41, 0xb9, 0, 0, 1, 0];

static FLUSH_ADDR: AtomicUsize = AtomicUsize::new(0);
type Flush = unsafe extern "system" fn(*mut Buffer) -> u8;

#[repr(C)]
struct Buffer {
    native: u8,
    wire: u8,
    key: u8,
    reading: u8,
    base: *mut u8,
    cursor: *mut u8,
    allocated: usize,
    threshold: usize,
}
const _: () = {
    assert!(size_of::<Buffer>() == 0x28 && align_of::<Buffer>() == 8);
    assert!(core::mem::offset_of!(Buffer, key) == 2);
    assert!(core::mem::offset_of!(Buffer, base) == 8);
    assert!(core::mem::offset_of!(Buffer, cursor) == 0x10);
    assert!(core::mem::offset_of!(Buffer, allocated) == 0x18);
    assert!(core::mem::offset_of!(Buffer, threshold) == 0x20);
};

/// The loaded `Osiris.dll`, if it is the known build.
pub(crate) fn module() -> Option<usize> {
    // SAFETY: Osiris is a static import of the pinned executable.
    let base = unsafe { GetModuleHandleW(windows_sys::w!("Osiris.dll")) } as usize;
    // SAFETY: a nonzero module handle is a mapped PE.
    let build = (base != 0).then(|| unsafe { game::build(base) }).flatten();
    if build == Some(BUILD) {
        return Some(base);
    }
    log::line(format_args!("osiris: skipped (unknown build {build:x?})"));
    None
}

pub(crate) fn install(plan: &mut Plan, exe: usize, base: usize) {
    // SAFETY: both images have passed their PE guards.
    let result = unsafe { apply(plan, exe, base) };
    if plan.check("osiris", result) {
        log::line(format_args!("osiris: bulk string/uint writes, 64 KiB buffer"));
    }
}

unsafe fn apply(plan: &mut Plan, exe: usize, base: usize) -> Result<(), patch::Error> {
    let flush = base.wrapping_add(FLUSH);
    // SAFETY: these sequences are inside the pinned module, including the 64-bit allocation doubling.
    for (offset, expected) in [
        (FLUSH, &[0x48, 0x89, 0x74, 0x24, 0x10, 0x57, 0x48, 0x83, 0xec, 0x20][..]),
        (
            0x33d65,
            &[0x48, 0x8b, 0x73, 0x20, 0x48, 0x03, 0xf6, 0x48, 0x89, 0x73, 0x18][..],
        ),
    ] {
        let at = base.wrapping_add(offset);
        // SAFETY: caller has verified the mapped module.
        if unsafe { core::slice::from_raw_parts(at as *const u8, expected.len()) } != expected {
            return Err(patch::Error::UnexpectedCode(at));
        }
    }
    FLUSH_ADDR.store(flush, Ordering::Release);
    // RIP-indirect jumps replace whole prologues; no instructions are relocated.
    let string = [
        ABS_JUMP.as_slice(),
        &(write_string as *const () as usize).to_le_bytes(),
        &[0x90],
    ]
    .concat();
    let uint = [ABS_JUMP.as_slice(), &(write_uint as *const () as usize).to_le_bytes()].concat();
    // SAFETY: both PE images were checked; the plan checks all three sites.
    unsafe {
        plan.bytes(&[
            BytePatch {
                at: base.wrapping_add(STRING),
                expected: STRING_CODE,
                replacement: &string,
            },
            BytePatch {
                at: base.wrapping_add(UINT),
                expected: UINT_CODE,
                replacement: &uint,
            },
            BytePatch {
                at: exe.wrapping_add(THRESHOLD.get()),
                expected: SMALL,
                replacement: LARGE,
            },
        ])
    }
}

unsafe extern "system" fn write_string(buf: *mut Buffer, src: *const u8) -> u8 {
    if buf.is_null() || src.is_null() {
        return 0;
    }
    // SAFETY: installed only after publishing the pinned COsiSmartBuf flush function.
    let flush = unsafe { function!(FLUSH_ADDR.load(Ordering::Acquire) => Flush) };
    // SAFETY: the original writer consumes a NUL-terminated string separate from its output.
    unsafe { copy_string(buf, CStr::from_ptr(src.cast()).to_bytes_with_nul(), flush) }
}

unsafe fn copy_string(buf: *mut Buffer, mut src: &[u8], flush: Flush) -> u8 {
    let mut first = true;
    while !src.is_empty() {
        // SAFETY: caller owns the writable buffer prefix; never borrow it across the native flush.
        let b = unsafe { &mut *buf };
        let used = (b.cursor as usize).wrapping_sub(b.base as usize);
        let n = src.len().min(b.threshold.saturating_sub(used).max(1));
        if b.reading != 0 || b.base.is_null() || n > b.allocated.saturating_sub(used) {
            return 0;
        }
        let (chunk, rest) = src.split_at(n);
        // SAFETY: the chunk fits the allocation and is disjoint from the input.
        unsafe {
            let dst = core::slice::from_raw_parts_mut(b.cursor, n);
            for (out, byte) in dst.iter_mut().zip(chunk) {
                *out = *byte ^ b.key;
            }
            b.cursor = b.cursor.add(n);
        }
        if used.saturating_add(n) >= b.threshold {
            // 34288 ignores the first byte's flush result; 342c2 checks every subsequent one.
            // SAFETY: the cursor has advanced as in the original writer.
            if unsafe { flush(buf) } == 0 && !(first && n == 1) {
                return 0;
            }
        }
        first = false;
        src = rest;
    }
    1
}

unsafe extern "system" fn write_uint(buf: *mut Buffer, value: u32) -> u8 {
    if buf.is_null() {
        return 0;
    }
    // SAFETY: original ABI supplies a live COsiSmartBuf.
    let b = unsafe { &mut *buf };
    let used = (b.cursor as usize).wrapping_sub(b.base as usize);
    if b.reading != 0 || b.base.is_null() || b.allocated.saturating_sub(used) < 4 {
        return 0;
    }
    let encoded = if b.native == b.wire { value } else { value.swap_bytes() };
    // SAFETY: stock reserves twice the threshold, allowing a word to straddle the boundary.
    unsafe {
        ptr::write_unaligned(b.cursor.cast::<u32>(), encoded);
        b.cursor = b.cursor.add(4);
    }
    if used.saturating_add(4) < b.threshold {
        return 1;
    }
    // SAFETY: preserve the two stock flushes at 343c4/343d6, including retry on short write.
    unsafe {
        let flush = function!(FLUSH_ADDR.load(Ordering::Acquire) => Flush);
        flush(buf);
        flush(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "system" fn advance(buf: *mut Buffer) -> u8 {
        // SAFETY: test provides consecutive writable windows.
        unsafe {
            (*buf).base = (*buf).cursor;
        }
        1
    }
    unsafe extern "system" fn fail(_: *mut Buffer) -> u8 {
        0
    }

    #[test]
    fn xor_includes_nul_and_preserves_short_write_behavior() {
        let mut bytes = [0_u8; 16];
        let mut b = Buffer {
            native: 0,
            wire: 0,
            key: 0x39,
            reading: 0,
            base: bytes.as_mut_ptr(),
            cursor: bytes.as_mut_ptr(),
            allocated: 8,
            threshold: 4,
        };
        let input = *b"abCDefgH\0";
        // SAFETY: input and test output do not overlap.
        unsafe {
            assert_eq!(copy_string(&raw mut b, &input, advance), 1);
            assert_eq!(bytes.get(..9), Some(input.map(|v| v ^ 0x39).as_slice()));
            assert_eq!(copy_string(&raw mut b, b"abc\0", fail), 0);
            b.cursor = b.base.add(3);
            assert_eq!(copy_string(&raw mut b, b"\0", fail), 1);
        }
    }

    #[test]
    fn uint_obeys_byte_order_on_unaligned_cursor() {
        let mut bytes = [0_u8; 16];
        let mut b = Buffer {
            native: 0,
            wire: 1,
            key: 0x39,
            reading: 0,
            base: bytes.as_mut_ptr(),
            cursor: bytes.as_mut_ptr().wrapping_add(1),
            allocated: 16,
            threshold: 8,
        };
        // SAFETY: four bytes fit without a flush.
        assert_eq!(unsafe { write_uint(&raw mut b, 0x0102_0304) }, 1);
        assert_eq!(bytes.get(1..5), Some([1, 2, 3, 4].as_slice()));
    }

    #[test]
    #[cfg_attr(miri, ignore = "calls through an address stored as a number")]
    fn a_string_is_written_with_its_end_and_null_is_refused() {
        FLUSH_ADDR.store(advance as *const () as usize, Ordering::Release);
        let mut bytes = [0xff_u8; 8];
        let mut b = Buffer {
            native: 0,
            wire: 0,
            key: 0,
            reading: 0,
            base: bytes.as_mut_ptr(),
            cursor: bytes.as_mut_ptr(),
            allocated: 4,
            threshold: 2,
        };
        // SAFETY: a live buffer and a text with its end.
        unsafe {
            assert_eq!(write_string(&raw mut b, c"abcd".as_ptr().cast()), 1);
            assert_eq!(write_string(&raw mut b, ptr::null()), 0);
            assert_eq!(write_string(ptr::null_mut(), c"abcd".as_ptr().cast()), 0);
        }
        assert_eq!(bytes, *b"abcd\0\xff\xff\xff");
    }
}
