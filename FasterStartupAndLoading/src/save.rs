//! Reads from a save whether its game has the rules of Honour mode.
//!
//! A save (`.lsv`) is a package with a list of its files at the end. One of them, `meta.lsf`, describes the save: a header
//! and then its names, nodes, attributes and values, each compressed on its own. Only the values matter here.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

/// The rules of Honour mode, `5d595a7a-6182-4559-b404-ed7cc7ad8ada`, in the list of rules of a save. The game stores IDs
/// with the last 8 bytes swapped in pairs.
const HONOUR_RULES: [u8; 16] = *b"\x7a\x5a\x59\x5d\x82\x61\x59\x45\x04\xb4\x7c\xed\xad\xc7\xda\x8a";
/// The setting for these rules in a custom game: `ef0506df-da9f-40e2-903a-1349523c1ae4`, the type of its value, and `true`.
const HONOUR_SETTING: [u8; 21] = *b"\xdf\x06\x05\xef\x9f\xda\xe2\x40\x3a\x90\x49\x13\x3c\x52\xe4\x1a\x04\0\0\0\x01";

const PACKAGE: &[u8] = b"LSPK";
const PACKAGE_VERSION: u32 = 18;
/// Size of an entry in the list of files, of which the first 256 bytes are the name.
const ENTRY: usize = 272;
const META: &[u8] = b"meta.lsf\0";
const DOCUMENT: &[u8] = b"LSOF";
const DOCUMENT_HEADER: usize = 0x40;
/// Saves have about 7 files and 0.3 MB of `meta.lsf`. More than this means that something else is there.
const MOST_FILES: usize = 4096;
const MOST_BYTES: usize = 64 << 20;

/// Whether the save has Honour rules. An error means that nobody knows.
pub(crate) fn has_honour_rules(save: &Path) -> io::Result<bool> {
    let meta = read_meta(&mut File::open(save)?)?;
    let values = values(&meta).ok_or_else(|| unknown("meta.lsf"))?;
    Ok(contains(&values, &HONOUR_RULES) || contains(&values, &HONOUR_SETTING))
}

fn unknown(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("unknown format of {what}"))
}

fn contains(all: &[u8], part: &[u8]) -> bool {
    all.windows(part.len()).any(|window| window == part)
}

fn number(bytes: &[u8], at: usize) -> Option<usize> {
    let bytes = bytes.get(at..)?.first_chunk()?;
    usize::try_from(u32::from_le_bytes(*bytes)).ok()
}

fn read_at(file: &mut (impl Read + Seek), at: u64, size: usize) -> io::Result<Vec<u8>> {
    if size > MOST_BYTES {
        return Err(unknown("the save"));
    }
    let mut bytes = vec![0; size];
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn read_meta(file: &mut (impl Read + Seek)) -> io::Result<Vec<u8>> {
    let header = read_at(file, 0, 16)?;
    let list = header.get(8..).and_then(|rest| rest.first_chunk());
    let (Some(list), true, true) = (
        list.map(|list| u64::from_le_bytes(*list)),
        header.starts_with(PACKAGE),
        number(&header, 4) == usize::try_from(PACKAGE_VERSION).ok(),
    ) else {
        return Err(unknown("the save"));
    };
    let sizes = read_at(file, list, 8)?;
    let (Some(count @ ..=MOST_FILES), Some(packed)) = (number(&sizes, 0), number(&sizes, 4)) else {
        return Err(unknown("the list of files"));
    };
    let packed = read_at(file, list.saturating_add(8), packed)?;
    let entries = lz4_flex::block::decompress(&packed, count.saturating_mul(ENTRY)).map_err(io::Error::other)?;
    let entry = entries
        .as_chunks::<ENTRY>()
        .0
        .iter()
        .find(|entry| entry.starts_with(META));
    let place = entry.and_then(|entry| {
        // The offset has 48 bits, then come the number of the package's part, and flags with the kind of compression.
        let at = u64::from_le_bytes(*entry.get(256..)?.first_chunk()?);
        let [.., part, flags] = at.to_le_bytes();
        (part == 0).then_some((
            at & 0xffff_ffff_ffff,
            flags & 15,
            number(entry, 264)?,
            number(entry, 268)?,
        ))
    });
    let Some((at, kind, packed, size @ ..=MOST_BYTES)) = place else {
        return Err(unknown("the list of files"));
    };
    let bytes = read_at(file, at, packed)?;
    match kind {
        0 => Ok(bytes),
        2 => lz4_flex::block::decompress(&bytes, size).map_err(io::Error::other),
        3 => {
            let mut all = Vec::with_capacity(size);
            ruzstd::decoding::StreamingDecoder::new(bytes.as_slice())
                .map_err(io::Error::other)?
                .take(MOST_BYTES as u64)
                .read_to_end(&mut all)?;
            Ok(all)
        }
        _ => Err(unknown("the compression")),
    }
}

/// The values of all attributes, one after the other.
fn values(document: &[u8]) -> Option<Vec<u8>> {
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
    let bytes = document.get(at..at.checked_add(stored((full, packed)))?)?;
    if packed == 0 {
        return Some(bytes.to_vec());
    }
    if full > MOST_BYTES {
        return None;
    }
    // The game writes a frame here, other tools also a plain block.
    if bytes.starts_with(&[0x04, 0x22, 0x4d, 0x18]) {
        let mut all = Vec::with_capacity(full);
        let frame = lz4_flex::frame::FrameDecoder::new(bytes);
        frame.take(MOST_BYTES as u64).read_to_end(&mut all).ok()?;
        return Some(all);
    }
    lz4_flex::block::decompress(bytes, full).ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Cursor;

    /// A save with these values.
    pub(crate) fn save(values: &[u8]) -> Vec<u8> {
        let size = |bytes: &[u8]| u32::try_from(bytes.len()).unwrap().to_le_bytes();
        let mut meta = [DOCUMENT, &[7, 0, 0, 0], &[0; 8]].concat();
        let packed = lz4_flex::block::compress(values);
        for (full, packed) in [(3, 0), (0, 0), (4, 2), (5, 0), (values.len(), packed.len())] {
            meta.extend(u32::try_from(full).unwrap().to_le_bytes());
            meta.extend(u32::try_from(packed).unwrap().to_le_bytes());
        }
        meta.resize(DOCUMENT_HEADER + 3 + 2 + 5, 0);
        meta.extend(packed);

        let packed = lz4_flex::block::compress(&meta);
        let mut other = vec![0; ENTRY];
        other[..5].copy_from_slice(b"a.lsf");
        let mut entry = vec![0; ENTRY];
        entry[..META.len()].copy_from_slice(META);
        entry[256] = 16;
        entry[263] = 0x22;
        entry[264..268].copy_from_slice(&size(&packed));
        entry[268..].copy_from_slice(&size(&meta));
        let list = lz4_flex::block::compress(&[other, entry].concat());
        let mut save = [PACKAGE, &[18, 0, 0, 0]].concat();
        save.extend([0; 8]);
        save.extend(packed);
        let end = save.len() as u64;
        save[8..16].copy_from_slice(&end.to_le_bytes());
        save.extend(2_u32.to_le_bytes());
        save.extend(size(&list));
        save.extend(list);
        save
    }

    pub(crate) fn custom(honour: bool) -> Vec<u8> {
        let mut setting = HONOUR_SETTING;
        setting[20] = honour.into();
        save(&[&[1; 40], setting.as_slice(), &[9; 40]].concat())
    }

    pub(crate) fn honour_mode() -> Vec<u8> {
        save(&[&[1; 40], HONOUR_RULES.as_slice(), &[9; 40]].concat())
    }

    fn rules(save: Vec<u8>) -> bool {
        let found = values(&read_meta(&mut Cursor::new(save)).unwrap()).unwrap();
        contains(&found, &HONOUR_RULES) || contains(&found, &HONOUR_SETTING)
    }

    #[test]
    fn reads_the_rules() {
        assert!(rules(honour_mode()));
        assert!(rules(custom(true)));
        assert!(!rules(custom(false)));
        assert!(!rules(save(&[0; 100])));
    }

    #[test]
    fn broken_saves_are_errors() {
        let whole = honour_mode();
        for length in 0..whole.len() {
            assert!(read_meta(&mut Cursor::new(&whole[..length])).is_err());
        }
        for at in 0..whole.len() {
            let mut broken = whole.clone();
            broken[at] ^= 0xff;
            // Any answer is fine, a panic is not.
            if let Ok(meta) = read_meta(&mut Cursor::new(broken)) {
                let _ = values(&meta);
            }
        }
    }

    /// Set `BG3_SAVES` to a folder of profiles. Prints what it finds, to compare with another reader.
    #[test]
    #[ignore = "needs saves of the game"]
    fn reads_real_saves() {
        let mut folders = vec![std::path::PathBuf::from(std::env::var_os("BG3_SAVES").unwrap())];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|extension| extension == "lsv") {
                    println!("{:?}\t{}", has_honour_rules(&path).ok(), path.display());
                }
            }
        }
    }
}
