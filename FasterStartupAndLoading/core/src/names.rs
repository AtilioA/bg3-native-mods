//! Kept entries of the game's name table: 65535 chains, each sorted by hash, with up to 16 kept entries per chain.

/// Chains of the table. A hash belongs to the chain of its remainder.
pub const CHAINS: usize = 65535;
/// Kept entries per chain, by the highest bits of the hash.
pub const PARTS: usize = 16;
const ADDRESS_BITS: u32 = 48;

/// The first kept entry of the chain of `hash`, the part `hash` is in, and the bits after those that select the part.
#[must_use]
pub fn place(hash: u32) -> (usize, usize, u64) {
    let chain = (hash as usize).checked_rem(CHAINS).unwrap_or_default();
    (
        chain.saturating_mul(PARTS),
        (hash >> 28) as usize,
        u64::from(hash >> 12 & 0xffff),
    )
}

/// An address and, above it, the bits of its hash from [`place`].
#[must_use]
pub const fn pack(address: u64, bits: u64) -> u64 {
    address | bits << ADDRESS_BITS
}

/// The address of the last kept entry with a lower hash. `kept` gives the packed entry of a part, or 0.
pub fn before(hash: u32, kept: impl Fn(usize) -> u64) -> Option<u64> {
    let (_, part, bits) = place(hash);
    let same = Some(kept(part)).filter(|&entry| entry != 0 && entry >> ADDRESS_BITS < bits);
    let entry = same.or_else(|| (0..part).rev().map(kept).find(|&entry| entry != 0))?;
    Some(entry & ((1 << ADDRESS_BITS) - 1))
}

/// Any two kept entries of a chain: the search starts at the nearest one before the target, never at or after it.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(18)]
fn starts_at_the_nearest_entry_before_the_target() {
    let (one, two, wanted): (u32, u32, u32) = kani::any();
    kani::assume(one >> 28 < two >> 28);
    let found = before(wanted, |part| match part as u32 {
        part if part == one >> 28 => pack(0x7fff_0000_1111, place(one).2),
        part if part == two >> 28 => pack(0x7fff_0000_2222, place(two).2),
        _ => 0,
    });
    // The packed bits leave out the lowest 12 of a hash.
    let expected = if two >> 12 < wanted >> 12 {
        Some(0x7fff_0000_2222)
    } else if one >> 12 < wanted >> 12 {
        Some(0x7fff_0000_1111)
    } else {
        None
    };
    assert_eq!(found, expected);
    let (first, part, _) = place(wanted);
    assert!(part < PARTS && first + PARTS <= CHAINS * PARTS);
}
