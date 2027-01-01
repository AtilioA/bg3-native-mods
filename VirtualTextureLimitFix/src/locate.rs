//! Finds addresses by unique masked code patterns.

use core::ops::Range;
use std::collections::BTreeMap;

use windows_sys::Win32::System::{
    Diagnostics::Debug::{IMAGE_SECTION_HEADER, ReadProcessMemory},
    Threading::GetCurrentProcess,
};

/// Which address a match gives.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code, reason = "the generated signatures select the required address kinds")]
pub(crate) enum Address {
    /// This many bytes after the start of the match.
    At(usize),
    /// Code targeted by a 4-byte RIP-relative operand at `offset` with `tail` trailing bytes.
    Code(usize, usize),
    /// Aligned data targeted by a 4-byte RIP-relative operand at `offset` with `tail` trailing bytes.
    Data(usize, usize, usize, usize),
}

/// Masked byte pattern (`??` for wildcard).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pattern {
    pub(crate) address: Address,
    pub(crate) code: &'static str,
}

/// Snapshot the first executable .text, not the last section with that name.
pub(crate) struct Code {
    text: Vec<u8>,
    start: usize,
    data: Vec<Range<usize>>,
}

impl Code {
    /// # Safety
    /// The loader must have mapped the host PE at base.
    pub(crate) unsafe fn of(base: usize) -> Option<Self> {
        // SAFETY: headers validates the section table against SizeOfHeaders.
        unsafe {
            let (nt, sections) = crate::headers(base)?;
            let mut code = None;
            let mut data = Vec::new();
            for index in 0..nt.FileHeader.NumberOfSections {
                let section: IMAGE_SECTION_HEADER = sections.add(index.into()).read_unaligned();
                let start = section.VirtualAddress as usize;
                let size = section.Misc.VirtualSize as usize;
                let end = start.checked_add(size)?;
                if end > nt.OptionalHeader.SizeOfImage as usize {
                    return None;
                }
                let readable = section.Characteristics & 0x4000_0000 != 0;
                if section.Characteristics & 0x2000_0000 == 0 {
                    if readable {
                        data.push(start..end);
                    }
                } else if section.Name == *b".text\0\0\0" && code.is_none() {
                    if !readable {
                        return None;
                    }
                    let mut bytes = vec![0; size.min(section.SizeOfRawData as usize)];
                    if bytes.is_empty()
                        || ReadProcessMemory(
                            GetCurrentProcess(),
                            base.checked_add(start)? as _,
                            bytes.as_mut_ptr().cast(),
                            bytes.len(),
                            core::ptr::null_mut(),
                        ) == 0
                    {
                        return None;
                    }
                    crate::hot::overlay(base.checked_add(start)?, &mut bytes);
                    code = Some((start, bytes));
                }
            }
            let (start, text) = code?;
            Some(Self { text, start, data })
        }
    }

    pub(crate) fn bytes<const N: usize>(&self, at: usize) -> Option<[u8; N]> {
        self.text.get(at.checked_sub(self.start)?..)?.first_chunk().copied()
    }

    fn operand(&self, at: usize, tail: usize) -> Option<usize> {
        let offset = i32::from_le_bytes(self.bytes(at)?);
        let next = at.checked_add(4)?.checked_add(tail)?;
        next.checked_add_signed(offset.try_into().ok()?)
    }

    pub(crate) fn code_operand(&self, at: usize, tail: usize) -> Option<usize> {
        self.operand(at, tail)
            .filter(|&target| self.bytes::<1>(target).is_some())
    }

    fn data_operand(&self, at: usize, tail: usize, width: usize, align: usize) -> Option<usize> {
        let target = self.operand(at, tail)?;
        let end = target.checked_add(width)?;
        (width != 0
            && align != 0
            && target.is_multiple_of(align)
            && self.data.iter().any(|r| target >= r.start && end <= r.end))
        .then_some(target)
    }
}

const KEY: usize = 4;
const HASH_BITS: u32 = 16;

fn hash(key: [u8; KEY]) -> usize {
    (u32::from_le_bytes(key).wrapping_mul(0x9e37_79b1) >> (u32::BITS.wrapping_sub(HASH_BITS))) as usize
}

struct Search {
    name: &'static str,
    address: Address,
    code: Vec<Option<u8>>,
    key_at: usize,
    key: [u8; KEY],
    matches: [Option<usize>; 2],
}

impl Search {
    fn new(name: &'static str, pattern: Pattern) -> Option<Self> {
        let code: Vec<Option<u8>> = pattern
            .code
            .split_ascii_whitespace()
            .map(|byte| match byte {
                "??" => Some(None),
                _ if byte.len() == 2 && byte.bytes().all(|b| b.is_ascii_hexdigit()) => {
                    u8::from_str_radix(byte, 16).ok().map(Some)
                }
                _ => None,
            })
            .collect::<Option<_>>()?;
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

    fn address(&self, code: &Code) -> Option<usize> {
        let [Some(at), None] = self.matches else { return None };
        let at = code.start.checked_add(at)?;
        match self.address {
            Address::At(offset) => (offset < self.code.len()).then_some(at.checked_add(offset)?),
            Address::Code(offset, tail) | Address::Data(offset, tail, ..) => {
                if offset.checked_add(4)?.checked_add(tail)? > self.code.len() {
                    return None;
                }
                let operand = at.checked_add(offset)?;
                if let Address::Data(_, _, width, align) = self.address {
                    code.data_operand(operand, tail, width, align)
                } else {
                    code.code_operand(operand, tail)
                }
            }
        }
    }
}

/// Finds the address for each name. A name can have several patterns, for builds with other code around the same thing.
/// It is left out if none matches exactly once, or if two give different addresses.
///
/// # Errors
/// A pattern is malformed.
pub(crate) fn find(code: &Code, patterns: &[(&'static str, Pattern)]) -> Result<BTreeMap<&'static str, usize>, String> {
    let mut searches: Vec<Search> = patterns
        .iter()
        .map(|&(name, pattern)| {
            Search::new(name, pattern).ok_or_else(|| format!("{name}: invalid pattern or no four-byte key"))
        })
        .collect::<Result<_, _>>()?;
    let mut by_hash = vec![false; 1 << HASH_BITS];
    for search in &searches {
        if let Some(known) = by_hash.get_mut(hash(search.key)) {
            *known = true;
        }
    }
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
    Ok(found
        .into_iter()
        .filter_map(|(name, address)| Some((name, address?)))
        .collect())
}

#[cfg(kani)]
#[kani::proof]
fn signed_operand_stays_in_range() {
    let (start, displacement, tail): (usize, i32, u8) = kani::any();
    let code = Code {
        text: displacement.to_le_bytes().to_vec(),
        start,
        data: vec![],
    };
    let next = start as i128 + 4 + tail as i128;
    let dest = next + displacement as i128;
    let actual = code.operand(start, tail.into());
    assert_eq!(
        actual.is_some(),
        next <= usize::MAX as i128 && (0..=usize::MAX as i128).contains(&dest)
    );
    if let Some(rva) = actual {
        assert_eq!(rva as i128, dest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_only_unique_consistent_matches() {
        let mut text = [0x90_u8; 0x40];
        text[8..18].copy_from_slice(&[0xe8, 0x13, 0, 0, 0, 1, 2, 3, 4, 5]);
        let code = Code {
            text: text.to_vec(),
            start: 0x1000,
            data: Vec::new(),
        };
        let found = find(
            &code,
            &[
                (
                    "at",
                    Pattern {
                        address: Address::At(0),
                        code: "e8 ?? ?? ?? ?? 01 02 03 04 05",
                    },
                ),
                (
                    "target",
                    Pattern {
                        address: Address::Code(1, 0),
                        code: "e8 ?? ?? ?? ?? 01 02 03 04",
                    },
                ),
            ],
        );
        assert_eq!(found.unwrap(), BTreeMap::from([("at", 0x1008), ("target", 0x1020)]));
    }

    #[test]
    fn one_matching_pattern_is_enough_unless_two_disagree() {
        let code = Code {
            text: vec![1, 2, 3, 4, 5, 5, 5, 5, 5],
            start: 0x1000,
            data: vec![],
        };
        let anchor = Pattern {
            address: Address::At(0),
            code: "01 02 03 04",
        };
        let with = |other| find(&code, &[("a", anchor), ("a", other)]);
        // Missing, and ambiguous.
        for code in ["06 07 08 09", "05 05 05 05"] {
            assert_eq!(
                with(Pattern { code, ..anchor }).unwrap(),
                BTreeMap::from([("a", 0x1000)])
            );
        }
        for bad in ["01 02 03 04 gg", "01 ?? 03 04"] {
            assert!(with(Pattern { code: bad, ..anchor }).is_err());
        }
        let at = |offset| Pattern {
            address: Address::At(offset),
            ..anchor
        };
        assert!(with(at(1)).unwrap().is_empty());
        assert!(find(&code, &[("outside", at(4))]).unwrap().is_empty());
    }

    #[test]
    fn data_operand_checks_section_width_and_alignment() {
        let code = Code {
            text: 8_i32.to_le_bytes().to_vec(),
            start: 0x1000,
            data: Vec::from([0x1008..0x1014, 0x1020..0x1030]),
        };
        assert_eq!(code.data_operand(0x1000, 0, 8, 4), Some(0x100c));
        assert_eq!(code.data_operand(0x1000, 0, 8, 8), None);
        assert_eq!(code.data_operand(0x1000, 0, 9, 4), None);
        assert_eq!(code.data_operand(0x1000, 8, 1, 1), None);
    }
}
