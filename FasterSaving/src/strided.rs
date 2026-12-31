//! Fast extraction of the level grid's 16-bit fields at `0xe4_bcd1`.
use core::arch::x86_64::{
    _mm_loadl_epi64, _mm_packs_epi32, _mm_slli_epi32, _mm_srai_epi32, _mm_storel_epi64, _mm_unpacklo_epi32,
    _mm_unpacklo_epi64,
};

use mod_core::address::{CALL, call_target};

use crate::patch::{self, BytePatch, Plan};

const GRID: usize = 0xe4_bcd1;
const GRID_TEST: [u8; 15] = [
    0x8b, 0x46, 0x18, 0x0f, 0xaf, 0x46, 0x1c, 0x85, 0xc0, 0x7e, 0x33, 0x0f, 0x1f, 0x40, 0,
];
const GRID_LOOP: [u8; 47] = [
    0x48, 0x8b, 0x46, 0x30, 0x48, 0x63, 0xd7, 0x48, 0x8b, 0xca, 0x48, 0x03, 0xc9, 0x48, 0x8b, 0x40, 0x10, 0x0f, 0xb7,
    0x44, 0xc8, 0x08, 0x48, 0x8b, 0x4d, 0x10, 0x48, 0x8b, 0x49, 0x10, 0x66, 0x89, 0x04, 0x51, 0xff, 0xc7, 0x8b, 0x46,
    0x1c, 0x0f, 0xaf, 0x46, 0x18, 0x3b, 0xf8, 0x7c, 0xd1,
];

pub(crate) unsafe fn install(plan: &mut Plan, base: usize) -> Result<(), patch::Error> {
    let site = base.wrapping_add(0x2b2_8563);
    let at = base.wrapping_add(GRID);
    // SAFETY: sole direct grid caller and original scalar loop in the pinned image.
    if unsafe {
        call_target(site, patch::stock(site)) != Some(base.wrapping_add(0xe4_bad0))
            || patch::stock(at.wrapping_add(15)) != GRID_LOOP
    } {
        return Err(patch::Error::UnexpectedCode(at));
    }
    // Nonzero AL skips to e4bd0f. Otherwise fall through to the untouched scalar loop with EDI=0.
    let mut bytes = plan.branch(at, 5, grid_args as *const () as usize, CALL)?;
    bytes.extend([0x84, 0xc0, 0x75, 0x35, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90]);
    // SAFETY: EDI is dead at loop exit. The function has caller shadow space.
    unsafe {
        plan.bytes(&[BytePatch {
            at,
            expected: &GRID_TEST,
            replacement: &bytes,
        }])
    }
}

#[unsafe(naked)]
unsafe extern "system" fn grid_args() {
    core::arch::naked_asm!("mov rcx,rsi","mov rdx,[rbp+0x10]","jmp {}",sym grid);
}

unsafe extern "system" fn grid(src: *const u8, dst: *const u8) -> u8 {
    // SAFETY: the stock loop reads dimensions and the two data pointers at these offsets.
    unsafe {
        let width = src.add(0x18).cast::<i32>().read_unaligned();
        let height = src.add(0x1c).cast::<i32>().read_unaligned();
        let n = width.wrapping_mul(height);
        if n <= 0 {
            return 1;
        }
        if n < 4 || width <= 0 || height <= 0 || width.checked_mul(height).is_none() || dst.is_null() {
            return 0;
        }
        let source = src.add(0x30).cast::<*const u8>().read_unaligned();
        if source.is_null() {
            return 0;
        }
        let input = source.add(0x10).cast::<*const u8>().read_unaligned();
        let out = dst.add(0x10).cast::<*mut u8>().read_unaligned();
        let end = dst.add(0x18).cast::<*mut u8>().read_unaligned();
        let count = n.cast_unsigned() as usize;
        if input.is_null()
            || out.is_null()
            || out.wrapping_add(count << 1) != end
            || ((out as usize) < (input as usize).saturating_add(count << 4) && (input as usize) < end as usize)
        {
            return 0;
        }
        extract(input, out, count);
    }
    1
}

unsafe fn extract(mut input: *const u8, mut out: *mut u8, mut count: usize) {
    // SAFETY: x64 SSE2. Each unaligned load stays inside one record; sign extension makes PACKSSDW lossless.
    unsafe {
        while count >= 4 {
            let a = _mm_loadl_epi64(input.add(8).cast());
            let b = _mm_loadl_epi64(input.add(24).cast());
            let c = _mm_loadl_epi64(input.add(40).cast());
            let d = _mm_loadl_epi64(input.add(56).cast());
            let words = _mm_unpacklo_epi64(_mm_unpacklo_epi32(a, b), _mm_unpacklo_epi32(c, d));
            let signed = _mm_srai_epi32::<16>(_mm_slli_epi32::<16>(words));
            _mm_storel_epi64(out.cast(), _mm_packs_epi32(signed, signed));
            input = input.add(64);
            out = out.add(8);
            count = count.wrapping_sub(4);
        }
        for _ in 0..count {
            out.cast::<u16>()
                .write_unaligned(input.add(8).cast::<u16>().read_unaligned());
            input = input.add(16);
            out = out.add(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unaligned_grid_matches_scalar() {
        for n in 0_usize..=100 {
            let mut input = vec![0u8; (n << 4).saturating_add(1)];
            let mut expected = vec![0xcc];
            for (i, record) in input.iter_mut().skip(1).collect::<Vec<_>>().chunks_mut(16).enumerate() {
                let word = u16::try_from(i).unwrap_or_default().wrapping_mul(0xabcd).to_le_bytes();
                for (dst, byte) in record.iter_mut().skip(8).zip(word) {
                    **dst = byte;
                }
                expected.extend(word);
            }
            expected.push(0xcc);
            let mut out = vec![0xcc; expected.len()];
            // SAFETY: exact record and output lengths with unaligned starts.
            unsafe { extract(input.as_ptr().add(1), out.as_mut_ptr().add(1), n) };
            assert_eq!(out, expected);
        }
    }
}
