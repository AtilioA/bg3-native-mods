//! Address and index arithmetic for patches and game containers.

/// Length of a `call rel32` or `jmp rel32` instruction.
pub const CALL_LEN: usize = 5;
/// Opcode of `call rel32`.
pub const CALL: u8 = 0xe8;

/// Resolves the target of a `call rel32` instruction.
#[must_use]
pub fn call_target(at: usize, bytes: [u8; CALL_LEN]) -> Option<usize> {
    let [CALL, rel @ ..] = bytes else {
        return None;
    };
    let next = at.checked_add(CALL_LEN)?;
    next.checked_add_signed(isize::try_from(i32::from_le_bytes(rel)).ok()?)
}

/// The operand that makes a `call` or `jmp` at `at` reach `target`.
#[must_use]
pub fn call_offset(at: usize, target: usize) -> Option<i32> {
    let next = at.checked_add(CALL_LEN)?;
    i32::try_from(target.checked_signed_diff(next)?).ok()
}

/// How many chunks of `1 << shift` entries hold `count` entries.
#[must_use]
pub const fn chunk_count(count: usize, shift: u32) -> Option<usize> {
    match count.checked_sub(1) {
        Some(last) if shift < usize::BITS => (last >> shift).checked_add(1),
        _ => None,
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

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
            assert_eq!(call_target(site, [CALL, a, b, c, d]), Some(target));
        }
    }

    /// `OverrideMap` checks this many chunk pointers, then reads any entry without a check.
    #[kani::proof]
    fn chunk_count_covers_every_entry_and_no_more() {
        let (count, index): (usize, usize) = kani::any();
        let shift: u32 = kani::any();
        kani::assume(index < count && shift < 32);
        let chunks = chunk_count(count, shift).unwrap();
        assert!(index >> shift < chunks);
        assert!((chunks - 1) << shift < count);
    }
}
