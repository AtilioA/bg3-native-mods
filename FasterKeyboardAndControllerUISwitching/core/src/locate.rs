//! Finds code by its bytes, and what relative operands point at.

use std::collections::BTreeMap;

/// Which address a match gives.
#[derive(Clone, Copy, Debug)]
pub enum Address {
    /// The one this many bytes after the start of the match.
    At(usize),
    /// The code the 4-byte relative operand there points at. The second number: bytes of the instruction after the operand.
    Code(usize, usize),
    /// Likewise, the pointer or table outside the code.
    Data(usize, usize),
}

/// Code to look for.
#[derive(Clone, Copy, Debug)]
pub struct Pattern {
    /// What the match stands for.
    pub address: Address,
    /// Hexadecimal bytes, `??` for any.
    pub code: &'static str,
}

/// The code of an executable, as the game was built.
#[derive(Debug)]
pub struct Code {
    /// The section with the code.
    pub text: Vec<u8>,
    /// Address of the section relative to the start of the executable.
    pub start: usize,
    /// Size of the whole executable.
    pub image_size: usize,
}

impl Code {
    /// The bytes at an address.
    #[must_use]
    pub fn bytes<const N: usize>(&self, at: usize) -> Option<[u8; N]> {
        self.text.get(at.checked_sub(self.start)?..)?.first_chunk().copied()
    }

    /// What a 4-byte relative operand points at. `tail`: bytes of the instruction after it.
    fn operand(&self, at: usize, tail: usize) -> Option<usize> {
        let offset = i32::from_le_bytes(self.bytes(at)?);
        let next = at.checked_add(4)?.checked_add(tail)?;
        next.checked_add_signed(offset.try_into().ok()?)
    }

    /// What a 4-byte relative operand points at, if that is code.
    #[must_use]
    pub fn code_operand(&self, at: usize, tail: usize) -> Option<usize> {
        self.operand(at, tail)
            .filter(|&target| self.bytes::<1>(target).is_some())
    }

    /// What a 4-byte relative operand points at, if a pointer can be there: aligned, and in a section after the code.
    #[must_use]
    pub fn data_operand(&self, at: usize, tail: usize) -> Option<usize> {
        const SIZE: usize = size_of::<usize>();
        let data = self.start.checked_add(self.text.len())?..self.image_size.checked_sub(SIZE)?;
        self.operand(at, tail)
            .filter(|target| data.contains(target) && target.is_multiple_of(SIZE))
    }

    /// The function a `call` at `at` calls. `None` if another mod already redirected it.
    #[must_use]
    pub fn call(&self, at: usize) -> Option<(usize, usize)> {
        let [0xe8] = self.bytes(at)? else { return None };
        Some((at, self.code_operand(at.checked_add(1)?, 0)?))
    }
}

/// Length of the part of a pattern that is looked up first.
const KEY: usize = 4;
/// Bits of a key's hash.
const HASH_BITS: u32 = 16;

fn hash(key: [u8; KEY]) -> usize {
    (u32::from_le_bytes(key).wrapping_mul(0x9e37_79b1) >> (u32::BITS.wrapping_sub(HASH_BITS))) as usize
}

struct Search {
    name: &'static str,
    address: Address,
    code: Vec<Option<u8>>,
    /// Where in `code` the key is.
    key_at: usize,
    key: [u8; KEY],
    /// Starts of the first two matches.
    matches: [Option<usize>; 2],
}

impl Search {
    fn new(name: &'static str, pattern: Pattern) -> Option<Self> {
        let code: Vec<Option<u8>> = pattern
            .code
            .split_ascii_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).ok())
            .collect();
        // Zeros and int3 are the most common bytes, so prefer a key with few of them.
        let (key_at, key) = code
            .windows(KEY)
            .enumerate()
            .filter_map(|(at, window)| {
                let mut key = [0; KEY];
                for (to, from) in key.iter_mut().zip(window) {
                    *to = (*from)?;
                }
                Some((at, key))
            })
            .min_by_key(|(_, key)| key.iter().filter(|&&byte| matches!(byte, 0 | 0x48 | 0xcc)).count())?;
        Some(Self {
            name,
            address: pattern.address,
            code,
            key_at,
            key,
            matches: [None; 2],
        })
    }

    fn matches_at(&self, text: &[u8], at: usize) -> bool {
        text.get(at..)
            .and_then(|text| text.get(..self.code.len()))
            .is_some_and(|text| {
                text.iter()
                    .zip(&self.code)
                    .all(|(have, want)| want.is_none_or(|want| want == *have))
            })
    }

    /// The address, if there is exactly one match.
    fn address(&self, code: &Code) -> Option<usize> {
        let [Some(at), None] = self.matches else { return None };
        let at = code.start.checked_add(at)?;
        match self.address {
            Address::At(offset) => at.checked_add(offset),
            Address::Code(offset, tail) => code.code_operand(at.checked_add(offset)?, tail),
            Address::Data(offset, tail) => code.data_operand(at.checked_add(offset)?, tail),
        }
    }
}

/// Finds the address for each name. Names without one are missing: none of their patterns matches exactly once, or two
/// of them do in different places.
#[must_use]
pub fn find(code: &Code, patterns: &[(&'static str, Pattern)]) -> BTreeMap<&'static str, usize> {
    let mut searches: Vec<Search> = patterns
        .iter()
        .filter_map(|&(name, pattern)| Search::new(name, pattern))
        .collect();
    let mut by_hash = vec![false; 1 << HASH_BITS];
    for search in &searches {
        if let Some(known) = by_hash.get_mut(hash(search.key)) {
            *known = true;
        }
    }
    // One pass over all of the code: there is a lot of it.
    for (at, window) in code.text.array_windows::<KEY>().enumerate() {
        if !by_hash.get(hash(*window)).is_some_and(|&known| known) {
            continue;
        }
        for search in searches.iter_mut().filter(|search| search.key == *window) {
            let Some(start) = at.checked_sub(search.key_at) else {
                continue;
            };
            if search.matches_at(&code.text, start)
                && let Some(place) = search.matches.iter_mut().find(|place| place.is_none())
            {
                *place = Some(start);
            }
        }
    }
    let mut found: BTreeMap<&'static str, Option<usize>> = BTreeMap::new();
    for search in &searches {
        if let Some(address) = search.address(code) {
            found
                .entry(search.name)
                .and_modify(|known| *known = known.filter(|&known| known == address))
                .or_insert(Some(address));
        }
    }
    found
        .into_iter()
        .filter_map(|(name, address)| Some((name, address?)))
        .collect()
}

/// For every address and operand: the result is the exact sum, or nothing if it is not an address.
#[cfg(kani)]
#[kani::proof]
fn relative_operand_is_exact() {
    let (start, displacement, tail): (usize, i32, u8) = kani::any();
    let code = Code {
        text: displacement.to_le_bytes().to_vec(),
        start,
        image_size: usize::MAX,
    };
    let next = start as i128 + 4 + tail as i128;
    let target = next + displacement as i128;
    let valid = next <= usize::MAX as i128 && (0..=usize::MAX as i128).contains(&target);
    let found = code.operand(start, tail.into());
    assert_eq!(found.map(|found| found as i128), valid.then_some(target));
}

/// Whatever the operand is: a pointer that is accepted lies in the image, after the code, and is aligned.
#[cfg(kani)]
#[kani::proof]
fn data_pointers_stay_in_the_image() {
    let (start, displacement, tail, image_size): (usize, i32, u8, usize) = kani::any();
    let code = Code {
        text: displacement.to_le_bytes().to_vec(),
        start,
        image_size,
    };
    if let Some(target) = code.data_operand(start, tail.into()) {
        assert!(target % 8 == 0 && target as i128 >= start as i128 + 4);
        assert!(target as i128 + 8 <= image_size as i128);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn pattern(address: Address, code: &'static str) -> Pattern {
        Pattern { address, code }
    }

    #[test]
    fn finds_only_what_is_certain() {
        // `call 0x1020` at 0x1008, and the same bytes twice from 0x1010.
        let mut text = [0x90_u8; 0x40];
        text[8..13].copy_from_slice(&[0xe8, 0x13, 0, 0, 0]);
        text[13..18].copy_from_slice(&[1, 2, 3, 4, 5]);
        for at in [0x18, 0x20] {
            text[at..at + 5].copy_from_slice(&[9, 8, 7, 6, 5]);
        }
        // Its operand points at 0x1050, 8 bytes of data after the code.
        text[0x30..0x39].copy_from_slice(&[0xa1, 0x17, 0, 0, 0, 0x11, 0x12, 0x13, 0x14]);
        let code = Code {
            text: text.to_vec(),
            start: 0x1000,
            image_size: 0x1060,
        };
        let found = find(
            &code,
            &[
                ("at", pattern(Address::At(0), "e8 ?? ?? ?? ?? 01 02 03 04 05")),
                ("target", pattern(Address::Code(1, 0), "e8 ?? ?? ?? ?? 01 02 03 04")),
                ("twice", pattern(Address::At(0), "09 08 07 06 05")),
                ("never", pattern(Address::At(0), "01 02 03 04 06")),
                // One of two is enough, unless they disagree.
                ("one", pattern(Address::At(1), "01 02 03 04 05")),
                ("one", pattern(Address::At(0), "09 08 07 06 05")),
                ("two", pattern(Address::At(0), "01 02 03 04 05")),
                ("two", pattern(Address::At(1), "01 02 03 04 05")),
                ("outside", pattern(Address::Code(0, 0), "01 02 03 04 05")),
                ("data", pattern(Address::Data(1, 4), "a1 ?? ?? ?? ?? 11 12 13 14")),
                ("not data", pattern(Address::Data(1, 0), "e8 ?? ?? ?? ?? 01 02 03 04")),
                ("not code", pattern(Address::Code(1, 4), "a1 ?? ?? ?? ?? 11 12 13 14")),
                (
                    "not aligned",
                    pattern(Address::Data(1, 3), "a1 ?? ?? ?? ?? 11 12 13 14"),
                ),
            ],
        );
        assert_eq!(
            found,
            BTreeMap::from([("at", 0x1008), ("target", 0x1020), ("one", 0x100e), ("data", 0x1050)])
        );
        assert_eq!(code.call(0x1008), Some((0x1008, 0x1020)));
        assert_eq!(code.call(0x100d), None);
    }
}
