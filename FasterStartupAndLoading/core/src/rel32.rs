//! Operands of `call rel32` and `jmp rel32`.

/// Opcode of `call rel32`.
pub const CALL: u8 = 0xe8;
/// Length of `call rel32`.
pub const CALL_LEN: usize = 5;

/// The function a `call rel32` at `at` points at, if it is one.
#[must_use]
pub fn call_target(at: usize, code: [u8; CALL_LEN]) -> Option<usize> {
    let [CALL, offset @ ..] = code else {
        return None;
    };
    let next = at.checked_add(CALL_LEN)?;
    next.checked_add_signed(i32::from_le_bytes(offset).try_into().ok()?)
}

/// The operand that makes a `call rel32` at `at` reach `target`.
#[must_use]
pub fn call_offset(at: usize, target: usize) -> Option<i32> {
    let next = at.checked_add(CALL_LEN)?;
    target.checked_signed_diff(next)?.try_into().ok()
}

/// Code at `at` that ends with a relative call or jump, with the operand for `target`.
#[must_use]
pub fn with_target(code: [u8; 5], at: usize, target: usize) -> [u8; 9] {
    // Both are in the same executable, so always in reach.
    let operand = call_offset(at.wrapping_add(4), target).unwrap_or(0).to_le_bytes();
    let mut all = [0; 9];
    for (to, from) in all.iter_mut().zip(code.into_iter().chain(operand)) {
        *to = from;
    }
    all
}

#[cfg(kani)]
#[kani::proof]
fn a_call_reaches_its_target_or_has_no_operand() {
    let (at, target): (usize, usize) = kani::any();
    let next = at as i128 + 5;
    let distance = target as i128 - next;
    let fits = next <= usize::MAX as i128 && (i32::MIN as i128..=i32::MAX as i128).contains(&distance);
    let offset = call_offset(at, target);
    assert_eq!(offset.is_some(), fits);
    if let Some(offset) = offset {
        let [a, b, c, d] = offset.to_le_bytes();
        assert_eq!(call_target(at, [0xe8, a, b, c, d]), Some(target));
    }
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
}
