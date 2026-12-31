//! Framing of an LSPK v18 package: header, payloads aligned to 64 bytes, then an LZ4-packed file list.

/// Bytes before the first payload.
pub const HEADER_LEN: usize = 40;
/// Bytes of one file-list record.
pub const ENTRY_LEN: usize = 272;
const MAGIC: &[u8; 4] = b"LSPK";
const VERSION: u32 = 18;
const ALIGN: usize = 64;
const PAD_BYTE: u8 = 0xad;
const OFFSET_BITS: u64 = 0x0000_ffff_ffff_ffff;

/// One stored file.
#[derive(Clone)]
pub struct Entry {
    /// The file-list record, with the name in the first 256 bytes.
    pub record: [u8; ENTRY_LEN],
    /// The smaller payload that replaces the stored one.
    pub packed: Option<Vec<u8>>,
    /// Where the payload starts in the package.
    pub offset: usize,
    /// Compression method. 3 is Zstd.
    pub method: u8,
    /// Stored size.
    pub disk_len: usize,
    /// Decompressed size.
    pub raw_len: usize,
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..)?.first_chunk().copied()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..)?.first_chunk().copied()?))
}

impl Entry {
    /// Rejects a payload outside the space between the header and the file list.
    fn parse(record: &[u8; ENTRY_LEN], list_at: usize) -> Option<Self> {
        // Six bytes offset, one byte package part, one byte flags.
        let place = u64_at(record, 256)?;
        if (place >> 48) & 0xff != 0 {
            return None;
        }
        let offset = usize::try_from(place & OFFSET_BITS).ok()?;
        let disk_len = u32_at(record, 264)? as usize;
        if offset < HEADER_LEN || offset.checked_add(disk_len)? > list_at {
            return None;
        }
        Some(Self {
            packed: None,
            offset,
            method: u8::try_from((place >> 56) & 0x0f).ok()?,
            disk_len,
            raw_len: u32_at(record, 268)? as usize,
            record: *record,
        })
    }

    /// The record for a payload of `len` bytes at `offset`. Everything else stays the same.
    #[must_use]
    pub fn moved(&self, offset: usize, len: usize) -> Option<[u8; ENTRY_LEN]> {
        let offset = u64::try_from(offset).ok().filter(|&offset| offset <= OFFSET_BITS)?;
        let place = (u64_at(&self.record, 256)? & !OFFSET_BITS) | offset;
        let mut record = self.record;
        *record.get_mut(256..)?.first_chunk_mut()? = place.to_le_bytes();
        *record.get_mut(264..)?.first_chunk_mut()? = u32::try_from(len).ok()?.to_le_bytes();
        Some(record)
    }
}

/// Where the file list starts. It must reach exactly to the end of a package of `total` bytes.
fn list_offset(header: &[u8; HEADER_LEN], total: usize) -> Option<usize> {
    let at = usize::try_from(u64_at(header, 8)?).ok()?;
    let len = u32_at(header, 16)? as usize;
    let [flags, priority] = *header.get(20..)?.first_chunk()?;
    let parts = u16::from_le_bytes(*header.get(38..)?.first_chunk()?);
    let supported = header.starts_with(MAGIC) && u32_at(header, 4)? == VERSION && (flags, priority, parts) == (0, 0, 1);
    (supported && len >= 8 && at.checked_add(len)? == total).then_some(at)
}

/// Reads a package that is one part, not solid and has at most 4096 files.
#[must_use]
pub fn parse(package: &[u8]) -> Option<([u8; HEADER_LEN], Vec<Entry>)> {
    let header = *package.first_chunk()?;
    let list_at = list_offset(&header, package.len())?;
    let list = package.get(list_at..)?;
    let count = u32_at(list, 0)? as usize;
    let packed = list.get(8..)?;
    if u32_at(list, 4)? as usize != packed.len() || count == 0 || count > 4096 {
        return None;
    }
    let records = lz4_block_decompress(packed, count.checked_mul(ENTRY_LEN)?)?;
    let (records, _) = records.as_chunks();
    let entries: Option<Vec<_>> = records.iter().map(|record| Entry::parse(record, list_at)).collect();
    Some((header, entries?))
}

/// Bytes that bring a package of `len` bytes to the next multiple of 64 after the header.
const fn padding(len: usize) -> usize {
    ALIGN.wrapping_sub(len.wrapping_sub(HEADER_LEN) % ALIGN) % ALIGN
}

/// Appends a payload at the next aligned position, which it returns.
pub fn push_payload(package: &mut Vec<u8>, payload: &[u8]) -> usize {
    package.resize(package.len().saturating_add(padding(package.len())), PAD_BYTE);
    let at = package.len();
    package.extend_from_slice(payload);
    at
}

/// Appends the file list and puts its place into the header. `None` leaves an incomplete package.
#[must_use]
pub fn finish(package: &mut Vec<u8>, records: &[[u8; ENTRY_LEN]]) -> Option<()> {
    let packed = lz4_block_literal(records.as_flattened());
    // The game pads after the last payload too.
    let at = push_payload(package, &u32::try_from(records.len()).ok()?.to_le_bytes());
    package.extend_from_slice(&u32::try_from(packed.len()).ok()?.to_le_bytes());
    package.extend_from_slice(&packed);
    let len = u32::try_from(package.len().checked_sub(at)?).ok()?;
    // Only the place and size of the file list change in the header.
    *package.get_mut(8..)?.first_chunk_mut()? = u64::try_from(at).ok()?.to_le_bytes();
    *package.get_mut(16..)?.first_chunk_mut()? = len.to_le_bytes();
    Some(())
}

/// Decodes a raw LZ4 block of known output size.
fn lz4_block_decompress(src: &[u8], expected_len: usize) -> Option<Vec<u8>> {
    let mut dst = Vec::with_capacity(expected_len);
    let mut ip = 0_usize;
    while ip < src.len() {
        let token = *src.get(ip)?;
        ip = ip.saturating_add(1);
        let mut lit_len = (token >> 4) as usize;
        if lit_len == 15 {
            loop {
                let extra = *src.get(ip)?;
                ip = ip.saturating_add(1);
                lit_len = lit_len.saturating_add(extra as usize);
                if extra != 255 {
                    break;
                }
            }
        }
        let lit_end = ip.saturating_add(lit_len);
        if dst.len().checked_add(lit_len)? > expected_len {
            return None;
        }
        dst.extend_from_slice(src.get(ip..lit_end)?);
        ip = lit_end;
        if ip == src.len() {
            break;
        }
        let offset = u16::from_le_bytes([*src.get(ip)?, *src.get(ip.saturating_add(1))?]) as usize;
        ip = ip.saturating_add(2);
        if offset == 0 || offset > dst.len() {
            return None;
        }
        let mut match_len = ((token & 0x0f) as usize).saturating_add(4);
        if (token & 0x0f) == 15 {
            loop {
                let extra = *src.get(ip)?;
                ip = ip.saturating_add(1);
                match_len = match_len.saturating_add(extra as usize);
                if extra != 255 {
                    break;
                }
            }
        }
        if dst.len().checked_add(match_len)? > expected_len {
            return None;
        }
        for _ in 0..match_len {
            let idx = dst.len().saturating_sub(offset);
            let byte = *dst.get(idx)?;
            dst.push(byte);
        }
    }
    (dst.len() == expected_len).then_some(dst)
}

/// Encodes raw bytes as a single spec-compliant literal-only LZ4 block (zero external deps).
fn lz4_block_literal(src: &[u8]) -> Vec<u8> {
    let len = src.len();
    let mut out = Vec::with_capacity(len.saturating_add(len / 255).saturating_add(2));
    if len < 15 {
        out.push(u8::try_from(len << 4).unwrap_or(0));
    } else {
        out.push(0xf0);
        let mut rem = len.saturating_sub(15);
        while rem >= 255 {
            out.push(255);
            rem = rem.saturating_sub(255);
        }
        out.push(u8::try_from(rem).unwrap_or(0));
    }
    out.extend_from_slice(src);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_lz4_block_round_trips_at_every_length_code() {
        for len in (0..600).chain([4096 * ENTRY_LEN]) {
            let input: Vec<u8> = (0..=250).cycle().take(len).collect();
            let packed = lz4_block_literal(&input);
            assert_eq!(lz4_block_decompress(&packed, len), Some(input), "{len}");
        }
    }

    #[test]
    fn decodes_overlapping_lz4_match() {
        // 1 literal 'A', offset 1, match len 4+5=9 -> "AAAAAAAAAA"
        let packed = [0x15, b'A', 0x01, 0x00];
        let decoded = lz4_block_decompress(&packed, 10).expect("decompress");
        assert_eq!(decoded, b"AAAAAAAAAA");
    }

    /// A damaged file must give an error or exactly the expected length, never a panic.
    #[test]
    fn lz4_decoder_accepts_any_input() {
        let (mut seed, mut decoded) = (1_u64, 0);
        let mut random = |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from((seed >> 20) % below).unwrap()
        };
        for _ in 0..200_000 {
            let src: Vec<u8> = (0..random(24))
                .map(|_| [0, 1, 2, 0x0f, 0x10, 0x1f, 0xf0, 0xff][random(8)])
                .collect();
            let expected = random(48);
            if let Some(out) = lz4_block_decompress(&src, expected) {
                assert_eq!(out.len(), expected);
                decoded += 1;
            }
        }
        assert!(decoded > 100, "only {decoded} valid inputs");
    }

    #[test]
    fn rejects_damaged_packages() {
        let mut header = [0; HEADER_LEN];
        header[..8].copy_from_slice(b"LSPK\x12\0\0\0");
        header[38] = 1;
        let mut package = header.to_vec();
        let at = push_payload(&mut package, b"data");
        let mut record = [0; ENTRY_LEN];
        record[256] = u8::try_from(at).unwrap();
        record[264] = 4;
        finish(&mut package, &[record]).unwrap();
        assert_eq!(parse(&package).unwrap().1.len(), 1);
        for (at, value) in [(0, 0), (4, 17), (20, 4), (38, 2), (8, 0), (16, 0)] {
            let mut bad = package.clone();
            bad[at] = value;
            assert!(parse(&bad).is_none(), "byte {at}");
        }
        assert!(parse(&package[..package.len() - 1]).is_none());
        assert!(parse(&[]).is_none());
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    #[kani::proof]
    fn padding_aligns_every_length() {
        let len: usize = kani::any();
        kani::assume(len >= HEADER_LEN && len <= usize::MAX - ALIGN);
        let pad = padding(len);
        assert!(pad < ALIGN);
        assert_eq!((len + pad - HEADER_LEN) % ALIGN, 0);
    }

    #[kani::proof]
    fn accepted_file_list_ends_the_package() {
        let header: [u8; HEADER_LEN] = kani::any();
        let total: usize = kani::any();
        if let Some(at) = list_offset(&header, total) {
            assert!(at <= total - 8);
            assert_eq!(
                total - at,
                u32::from_le_bytes([header[16], header[17], header[18], header[19]]) as usize
            );
        }
    }

    #[kani::proof]
    fn accepted_payload_is_in_bounds_and_moves_without_other_changes() {
        let mut record = [0_u8; ENTRY_LEN];
        let fields: [u8; 16] = kani::any();
        record[256..].copy_from_slice(&fields);
        let list_at: usize = kani::any();
        let Some(entry) = Entry::parse(&record, list_at) else {
            return;
        };
        assert!(entry.offset >= HEADER_LEN && entry.offset <= list_at);
        assert!(entry.disk_len <= list_at - entry.offset);

        let (offset, len): (usize, usize) = kani::any();
        kani::assume(offset >= HEADER_LEN);
        let fits = offset < 1 << 48 && len <= u32::MAX as usize;
        let Some(moved) = entry.moved(offset, len) else {
            assert!(!fits);
            return;
        };
        assert!(fits);
        let again = Entry::parse(&moved, usize::MAX).unwrap();
        assert_eq!((again.offset, again.disk_len), (offset, len));
        assert_eq!((again.method, again.raw_len), (entry.method, entry.raw_len));
        assert_eq!(moved[262..264], record[262..264]);
    }
}
