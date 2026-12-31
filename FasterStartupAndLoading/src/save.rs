//! Reads from a save whether its game has the rules of Honour mode. `mod_core::lsv` knows the format.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

use mod_core::lsv::{self, MOST_BYTES};

/// Whether the save has Honour rules. An error means that nobody knows.
pub(crate) fn has_honour_rules(save: &Path) -> io::Result<bool> {
    let meta = read_meta(&mut File::open(save)?)?;
    let values = values(&meta).ok_or_else(|| unknown("meta.lsf"))?;
    Ok(lsv::has_honour_rules(&values))
}

fn unknown(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("unknown format of {what}"))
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
    let list = lsv::list_start(&read_at(file, 0, 16)?).ok_or_else(|| unknown("the save"))?;
    let (size, packed) = lsv::list_sizes(&read_at(file, list, 8)?).ok_or_else(|| unknown("the list of files"))?;
    let packed = read_at(file, list.saturating_add(8), packed)?;
    let entries = lz4_flex::block::decompress(&packed, size).map_err(io::Error::other)?;
    let place = lsv::meta(&entries).ok_or_else(|| unknown("the list of files"))?;
    let bytes = read_at(file, place.at, place.packed)?;
    match place.kind {
        0 => Ok(bytes),
        2 => lz4_flex::block::decompress(&bytes, place.size).map_err(io::Error::other),
        3 => {
            let mut all = Vec::with_capacity(place.size);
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
    let lsv::Part { bytes, full } = lsv::values(document)?;
    let Some(full) = full else {
        return Some(bytes.to_vec());
    };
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
    use mod_core::lsv::{DOCUMENT, DOCUMENT_HEADER, ENTRY, HONOUR_RULES, HONOUR_SETTING, META, PACKAGE};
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
        lsv::has_honour_rules(&found)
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
