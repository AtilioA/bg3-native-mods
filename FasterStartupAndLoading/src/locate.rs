//! Finds addresses in executables that are not listed in `game.rs`, by the code around them. The same version of the
//! game from another store (GOG) has the same code in other places.

use core::slice;
use std::collections::BTreeMap;

use windows_sys::Win32::System::{
    Diagnostics::Debug::{IMAGE_NT_HEADERS64, IMAGE_SECTION_HEADER},
    SystemServices::IMAGE_DOS_HEADER,
};

/// Which address a match gives.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Address {
    /// The one this many bytes after the start of the match.
    At(usize),
    /// The code the 4-byte relative operand there points at. The second number: bytes of the instruction after the operand.
    Code(usize, usize),
    /// Likewise, the pointer or table outside the code.
    Data(usize, usize),
}

/// Code to look for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pattern {
    pub(crate) address: Address,
    /// Hexadecimal bytes, `??` for any.
    pub(crate) code: &'static str,
}

/// The code of an executable.
#[derive(Clone, Copy)]
pub(crate) struct Code<'a> {
    /// The section with the code.
    pub(crate) text: &'a [u8],
    /// Address of the section relative to the start of the executable.
    pub(crate) start: usize,
    /// Size of the whole executable.
    pub(crate) image_size: usize,
}

impl Code<'_> {
    /// The code of the executable at `base`.
    ///
    /// # Safety
    /// `base` must be a mapped executable that stays loaded, and nothing may change its code meanwhile.
    pub(crate) unsafe fn of(base: usize) -> Option<Self> {
        // SAFETY: mapped executables start with valid headers, followed by their sections.
        unsafe {
            let dos = (base as *const IMAGE_DOS_HEADER).read();
            let headers = base.checked_add(usize::try_from(dos.e_lfanew).ok()?)?;
            let nt = (headers as *const IMAGE_NT_HEADERS64).read_unaligned();
            let sections = headers
                .checked_add(core::mem::offset_of!(IMAGE_NT_HEADERS64, OptionalHeader))?
                .checked_add(nt.FileHeader.SizeOfOptionalHeader.into())?
                as *const IMAGE_SECTION_HEADER;
            let text = (0..nt.FileHeader.NumberOfSections)
                .map(|index| sections.wrapping_add(index.into()).read_unaligned())
                .find(|section| section.Name == *b".text\0\0\0")?;
            let (start, size) = (text.VirtualAddress as usize, text.Misc.VirtualSize as usize);
            let image_size = nt.OptionalHeader.SizeOfImage as usize;
            if start.checked_add(size)? > image_size {
                return None;
            }
            Some(Self {
                text: slice::from_raw_parts(base.checked_add(start)? as *const u8, size),
                start,
                image_size,
            })
        }
    }

    /// The bytes at an address.
    pub(crate) fn bytes<const N: usize>(&self, at: usize) -> Option<[u8; N]> {
        self.text.get(at.checked_sub(self.start)?..)?.first_chunk().copied()
    }

    /// What a 4-byte relative operand points at. `tail`: bytes of the instruction after it.
    fn operand(&self, at: usize, tail: usize) -> Option<usize> {
        let offset = i32::from_le_bytes(self.bytes(at)?);
        let next = at.checked_add(4)?.checked_add(tail)?;
        next.checked_add_signed(offset.try_into().ok()?)
    }

    /// What a 4-byte relative operand points at, if that is code.
    pub(crate) fn code_operand(&self, at: usize, tail: usize) -> Option<usize> {
        self.operand(at, tail)
            .filter(|&target| self.bytes::<1>(target).is_some())
    }

    /// What a 4-byte relative operand points at, if a pointer can be there: aligned, and in a section after the code.
    pub(crate) fn data_operand(&self, at: usize, tail: usize) -> Option<usize> {
        const SIZE: usize = size_of::<usize>();
        let data = self.start.checked_add(self.text.len())?..self.image_size.checked_sub(SIZE)?;
        self.operand(at, tail)
            .filter(|target| data.contains(target) && target.is_multiple_of(SIZE))
    }

    /// The function a `call` at `at` calls. `None` if another mod already redirected it.
    pub(crate) fn call(&self, at: usize) -> Option<(usize, usize)> {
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
    fn address(&self, code: &Code<'_>) -> Option<usize> {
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
pub(crate) fn find(code: &Code<'_>, patterns: &[(&'static str, Pattern)]) -> BTreeMap<&'static str, usize> {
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
            if search.matches_at(code.text, start)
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
            text: &text,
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
