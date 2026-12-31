//! Where a save (`.lsv`) says whether its game has the rules of Honour mode.
//!
//! A save is a package with a list of its files at the end. One of them, `meta.lsf`, describes the save: a header and
//! then its names, nodes, attributes and values, each compressed on its own. Only the values matter here.

/// The rules of Honour mode, `5d595a7a-6182-4559-b404-ed7cc7ad8ada`, in the list of rules of a save. The game stores IDs
/// with the last 8 bytes swapped in pairs.
pub const HONOUR_RULES: [u8; 16] = *b"\x7a\x5a\x59\x5d\x82\x61\x59\x45\x04\xb4\x7c\xed\xad\xc7\xda\x8a";
/// The setting for these rules in a custom game: `ef0506df-da9f-40e2-903a-1349523c1ae4`, the type of its value, and `true`.
pub const HONOUR_SETTING: [u8; 21] = *b"\xdf\x06\x05\xef\x9f\xda\xe2\x40\x3a\x90\x49\x13\x3c\x52\xe4\x1a\x04\0\0\0\x01";

/// Start of a package.
pub const PACKAGE: &[u8] = b"LSPK";
const PACKAGE_VERSION: usize = 18;
/// Size of an entry in the list of files, of which the first 256 bytes are the name.
pub const ENTRY: usize = 272;
/// Name of the file that describes the save.
pub const META: &[u8] = b"meta.lsf\0";
/// Start of that file.
pub const DOCUMENT: &[u8] = b"LSOF";
/// Size of its header.
pub const DOCUMENT_HEADER: usize = 0x40;
/// Saves have about 7 files and 0.3 MB of `meta.lsf`. More than this means that something else is there.
const MOST_FILES: usize = 4096;
/// The most bytes to read or to unpack.
pub const MOST_BYTES: usize = 64 << 20;

/// Where a file is in the package.
pub struct Place {
    /// Start of its bytes.
    pub at: u64,
    /// Kind of compression.
    pub kind: u8,
    /// Size in the package.
    pub packed: usize,
    /// Size after unpacking.
    pub size: usize,
}

/// A part of a document.
pub struct Part<'a> {
    /// As in the document.
    pub bytes: &'a [u8],
    /// Size after unpacking. `None`: the part is not compressed.
    pub full: Option<usize>,
}

/// Whether the values of a save contain Honour rules.
#[must_use]
pub fn has_honour_rules(values: &[u8]) -> bool {
    let contains = |part: &[u8]| values.windows(part.len()).any(|window| window == part);
    contains(&HONOUR_RULES) || contains(&HONOUR_SETTING)
}

fn number(bytes: &[u8], at: usize) -> Option<usize> {
    let bytes = bytes.get(at..)?.first_chunk()?;
    usize::try_from(u32::from_le_bytes(*bytes)).ok()
}

/// Where the list of files starts, from the first 16 bytes of a package.
#[must_use]
pub fn list_start(header: &[u8]) -> Option<u64> {
    let known = header.starts_with(PACKAGE) && number(header, 4)? == PACKAGE_VERSION;
    let start = u64::from_le_bytes(*header.get(8..)?.first_chunk()?);
    known.then_some(start)
}

/// Full and packed size of the list of files, from its first 8 bytes.
#[must_use]
pub fn list_sizes(start: &[u8]) -> Option<(usize, usize)> {
    let count = number(start, 0).filter(|&count| count <= MOST_FILES)?;
    Some((count.checked_mul(ENTRY)?, number(start, 4)?))
}

/// Finds `meta.lsf` in the list of files.
#[must_use]
pub fn meta(list: &[u8]) -> Option<Place> {
    let (entries, _) = list.as_chunks::<ENTRY>();
    let entry = entries.iter().find(|entry| entry.starts_with(META))?;
    // The offset has 48 bits, then come the number of the package's part, and flags with the kind of compression.
    let at = u64::from_le_bytes(*entry.get(256..)?.first_chunk()?);
    let [.., part, flags] = at.to_le_bytes();
    let place = Place {
        at: at & 0xffff_ffff_ffff,
        kind: flags & 15,
        packed: number(entry, 264)?,
        size: number(entry, 268)?,
    };
    (part == 0 && place.size <= MOST_BYTES).then_some(place)
}

/// The values of all attributes, one after the other.
#[must_use]
pub fn values(document: &[u8]) -> Option<Part<'_>> {
    if !document.starts_with(DOCUMENT) {
        return None;
    }
    // Pairs of full and packed size: names, keys, nodes, attributes, values. The keys come last in the file.
    // A packed size of 0 means that the part is not compressed.
    let size = |at: usize| Some((number(document, at)?, number(document, at.checked_add(4)?)?));
    let stored = |(full, packed): (usize, usize)| if packed == 0 { full } else { packed };
    let mut at = DOCUMENT_HEADER;
    for part in [16, 32, 40] {
        at = at.checked_add(stored(size(part)?))?;
    }
    let (full, packed) = size(48)?;
    Some(Part {
        bytes: document.get(at..at.checked_add(stored((full, packed)))?)?,
        full: (packed != 0).then_some(full),
    })
}

/// Any header: the values are the bytes after the names, nodes and attributes, or nothing if the document is too short.
#[cfg(kani)]
#[kani::proof]
#[kani::unwind(6)]
fn values_come_after_the_other_parts() {
    let mut document: [u8; DOCUMENT_HEADER + 8] = kani::any();
    document[..4].copy_from_slice(DOCUMENT);
    let word = |at: usize| u32::from_le_bytes([document[at], document[at + 1], document[at + 2], document[at + 3]]);
    let stored = |at: usize| u64::from(if word(at + 4) == 0 { word(at) } else { word(at + 4) });
    let start = DOCUMENT_HEADER as u64 + stored(16) + stored(32) + stored(40);
    let end = start + stored(48);
    let found = values(&document);
    assert_eq!(found.is_some(), end <= document.len() as u64);
    if let Some(part) = found {
        assert_eq!(
            part.bytes.as_ptr() as usize - document.as_ptr() as usize,
            start as usize
        );
        assert_eq!(part.bytes.len() as u64, end - start);
        assert_eq!(part.full, (word(52) != 0).then_some(word(48) as usize));
    }
}
