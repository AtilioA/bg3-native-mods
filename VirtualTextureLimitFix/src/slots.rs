//! Gives the virtual texture files of all mods a few slots together.
//!
//! The game can have 64 of these files open: its shaders store the slot in 6 bits. It opens one for every mod while the
//! mods load. This module postpones those calls until the first texture loads. Then it merges the files in memory, opens
//! the merged files, and gives their names to the textures that ask for a file of a mod.
//!
//! Files must not open later than that: the game would wait for its texture streaming, which waits for the game.

use core::slice;
use std::{
    collections::HashMap,
    mem,
    sync::{Mutex, OnceLock, PoisonError},
    time::Instant,
};

use mod_core::gts;

use crate::{Game, files, function, log, patch};

/// What the game returns if it cannot open the file.
const NO_SLOT: i8 = -1;
/// The arguments of the postponed call, the same for every mod.
const LAYERS: u32 = 3;
const CHUNKED: u8 = 0;

/// The game's string: up to 15 bytes in place, otherwise a pointer.
#[repr(C)]
pub(crate) struct GameString {
    text: [u8; 16],
    length: u32,
    capacity: u32,
}
const _: () = assert!(size_of::<GameString>() == 0x18);

type Open = unsafe extern "system" fn(manager: usize, layers: u32, path: &GameString, chunked: u8) -> i8;
type Close = unsafe extern "system" fn(manager: usize, unused: usize, path: &GameString);

struct Functions {
    open: Open,
    close: Close,
}

#[derive(Default)]
struct Files {
    /// Files of mods that loaded after the last merge.
    waiting: Vec<String>,
    /// The path of the merged file for the [`key`] of a mod's file. Merged files stay open until the game exits.
    merged: HashMap<String, String>,
    count: usize,
}

static FUNCTIONS: OnceLock<Functions> = OnceLock::new();
/// Held while the game opens the files, so that other textures wait for them, as they do for the game's own lock.
static FILES: Mutex<Option<Files>> = Mutex::new(None);

impl GameString {
    /// Borrows `text`. The game copies what it keeps.
    fn of(text: &[u8]) -> Option<Self> {
        let length = u32::try_from(text.len()).ok()?;
        let mut value = Self {
            text: [0; 16],
            length,
            capacity: length.max(15),
        };
        if text.len() > 15 {
            *value.text.first_chunk_mut()? = (text.as_ptr() as usize).to_le_bytes();
        } else {
            value.text.get_mut(..text.len())?.copy_from_slice(text);
        }
        Some(value)
    }

    fn bytes(&self) -> &[u8] {
        let start = if self.capacity > 15 {
            usize::from_le_bytes(self.text.first_chunk().copied().unwrap_or_default()) as *const u8
        } else {
            self.text.as_ptr()
        };
        // SAFETY: the game's string owns `length` bytes at `start` during the call.
        unsafe { slice::from_raw_parts(start, self.length as usize) }
    }
}

/// The same text for every spelling of a path.
fn key(path: &str) -> String {
    path.replace('\\', "/").to_ascii_lowercase()
}

fn text(path: &GameString) -> String {
    String::from_utf8_lossy(path.bytes()).into_owned()
}

/// Splits the path of a mod's file into the folder that contains `Generated`, and the folders from there to the file.
fn split(path: &str) -> Option<(&str, &str)> {
    let start = key(path).rfind("/generated/")?.checked_add(1)?;
    let end = path.rfind(['/', '\\'])?.checked_add(1)?;
    Some((path.get(..start)?, path.get(start..end)?))
}

fn read(path: &str) -> Result<gts::Source, &'static str> {
    let (_, folder) = split(path).ok_or("it is in another folder")?;
    files::with(path, |read| gts::Source::read(folder, read)).ok_or("cannot open it")?
}

fn open(game: &Functions, manager: usize, path: &str) -> bool {
    let slot = GameString::of(path.as_bytes()).map_or(NO_SLOT, |path| {
        // SAFETY: the postponed call of the game, with its own arguments.
        unsafe { (game.open)(manager, LAYERS, &path, CHUNKED) }
    });
    if slot == NO_SLOT {
        log::line(format_args!(
            "failed to open VT file: damaged or unreadable, or the game already uses all 64 VT slots: {path}"
        ));
    }
    slot != NO_SLOT
}

/// Merges and opens the files of one group. Returns false if they must be opened one by one.
fn open_merged(game: &Functions, manager: usize, files: &mut Files, group: &[(&String, &gts::Source)]) -> bool {
    // A single file gains nothing.
    let [(first, _), _, ..] = group else {
        return false;
    };
    let sources: Vec<_> = group.iter().map(|(_, source)| *source).collect();
    let merged = gts::merge(&sources);
    let (Some((root, _)), Ok(contents)) = (split(first), merged) else {
        log::line(format_args!("could not merge {} files", group.len()));
        return false;
    };
    files.count = files.count.wrapping_add(1);
    let name = format!("VirtualTextureLimitFix_{}.gts", files.count);
    let path = format!("{root}{name}");
    files::add(name, contents);
    if !open(game, manager, &path) {
        return false;
    }
    for (source, _) in group {
        files.merged.insert(key(source), path.clone());
    }
    true
}

fn open_waiting(game: &Functions, manager: usize, files: &mut Files) {
    let start = Instant::now();
    let (mut paths, mut sources, mut slots) = (Vec::new(), Vec::new(), 0_usize);
    let waiting = mem::take(&mut files.waiting);
    let total = waiting.len();
    for path in waiting {
        match read(&path) {
            Ok(source) => {
                paths.push(path);
                sources.push(source);
            }
            Err(error) => {
                log::line(format_args!("not merged, {error}: {path}"));
                slots = slots.wrapping_add(usize::from(open(game, manager, &path)));
            }
        }
    }
    for group in gts::groups(&sources) {
        let group: Vec<_> = group
            .iter()
            .filter_map(|&i| Some((paths.get(i)?, sources.get(i)?)))
            .collect();
        if open_merged(game, manager, files, &group) {
            slots = slots.wrapping_add(1);
        } else {
            for (path, _) in group {
                slots = slots.wrapping_add(usize::from(open(game, manager, path)));
            }
        }
    }
    let time = start.elapsed().as_millis();
    log::line(format_args!("{total} mod files use {slots} slots ({time} ms)"));
}

/// Replaces the open call that runs for each mod while it loads. The game ignores the result.
unsafe extern "system" fn preload(_: usize, _: u32, path: &GameString, _: u8) -> i8 {
    let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
    let files = files.get_or_insert_default();
    let path = text(path);
    if !files.merged.contains_key(&key(&path)) {
        files.waiting.push(path);
    }
    NO_SLOT
}

/// Replaces the open call of a texture. The first one after mods loaded opens their files.
unsafe extern "system" fn texture(manager: usize, layers: u32, path: &GameString, chunked: u8) -> i8 {
    let Some(game) = FUNCTIONS.get() else {
        return NO_SLOT;
    };
    let merged = {
        let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
        let files = files.get_or_insert_default();
        if !files.waiting.is_empty() {
            open_waiting(game, manager, files);
        }
        files.merged.get(&key(&text(path))).cloned()
    };
    let merged = merged.as_ref().and_then(|path| GameString::of(path.as_bytes()));
    // SAFETY: the original call, with the file that has the texture now.
    unsafe { (game.open)(manager, layers, merged.as_ref().unwrap_or(path), chunked) }
}

/// Replaces the close call of a texture.
unsafe extern "system" fn texture_close(manager: usize, unused: usize, path: &GameString) {
    let merged = {
        let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
        files.get_or_insert_default().merged.get(&key(&text(path))).cloned()
    };
    let merged = merged.as_ref().and_then(|path| GameString::of(path.as_bytes()));
    if let Some(game) = FUNCTIONS.get() {
        // SAFETY: the original call, with the file that `texture` opened.
        unsafe { (game.close)(manager, unused, merged.as_ref().unwrap_or(path)) };
    }
}

/// Replaces the close call that runs for each mod when it is unloaded. The game crashes if the file is not open.
unsafe extern "system" fn unload(manager: usize, unused: usize, path: &GameString) {
    let name = text(path);
    let closed = {
        let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
        let files = files.get_or_insert_default();
        let before = files.waiting.len();
        files.waiting.retain(|waiting| *waiting != name);
        files.waiting.len() == before && !files.merged.contains_key(&key(&name))
    };
    if closed && let Some(game) = FUNCTIONS.get() {
        // SAFETY: the original call.
        unsafe { (game.close)(manager, unused, path) };
    }
}

pub(crate) fn install(game: &Game) -> Result<(), String> {
    let (open, close) = (game.at("open")?, game.at("close")?);
    let (preload, texture, texture_close, unload): (Open, Open, Close, Close) =
        (preload, texture, texture_close, unload);
    let mut calls = Vec::new();
    for (site, expected, replacement) in [
        ("preload_open", open, preload as usize),
        ("texture_open", open, texture as usize),
        ("texture_close", close, texture_close as usize),
        ("unload_close", close, unload as usize),
    ] {
        calls.push(patch::Redirect {
            at: game.at(site)?,
            expected,
            replacement,
        });
    }
    // SAFETY: both addresses are the functions that the verified calls use.
    FUNCTIONS.get_or_init(|| unsafe {
        Functions {
            open: function!(open => Open),
            close: function!(close => Close),
        }
    });
    files::install(game)?;
    // SAFETY: the hooks have the signatures of the functions they replace, and the game has not loaded a mod yet.
    unsafe { patch::redirect(&calls) }.map_err(|error| error.to_string())
}

#[cfg(test)]
#[expect(clippy::arithmetic_side_effects, reason = "a wrong count must fail the test")]
mod tests {
    use super::*;
    use crate::files::fake;

    /// Paths and references of the open files, as in the game.
    static OPEN: Mutex<Vec<(String, u32)>> = Mutex::new(Vec::new());

    /// The stand-in for the game's 64 slots. As in the game, a closed file keeps its slot.
    const SLOTS: usize = 4;

    /// Opens only what the texture library can read.
    unsafe extern "system" fn game_open(_: usize, _: u32, path: &GameString, _: u8) -> i8 {
        let path = text(path);
        if fake::library_reads(&path, 0, 4).is_none() {
            return NO_SLOT;
        }
        let mut open = OPEN.lock().unwrap();
        let slot = open.iter().position(|(name, _)| *name == path).unwrap_or_else(|| {
            open.push((path, 0));
            open.len() - 1
        });
        if slot == SLOTS {
            open.pop();
            return NO_SLOT;
        }
        open[slot].1 += 1;
        i8::try_from(slot).unwrap()
    }

    unsafe extern "system" fn game_close(_: usize, _: usize, path: &GameString) {
        let mut open = OPEN.lock().unwrap();
        let file = open.iter_mut().find(|(name, _)| *name == text(path));
        file.expect("the game crashes on a file that is not open").1 -= 1;
    }

    /// A real file format with one tile and the texture `name`, one letter long.
    fn small(name: u8) -> Vec<u8> {
        let mut file = include_bytes!("../core/tests/small.gts").to_vec();
        let at = file.windows(4).position(|part| part == b"NAME").unwrap();
        file[at + 8] = name;
        file
    }

    /// The game keeps up to 15 bytes in the string itself, and longer text elsewhere.
    #[test]
    fn strings_have_the_layout_of_the_game() {
        for length in [0, 15, 16, 200] {
            let text = vec![b'x'; length];
            let string = GameString::of(&text).unwrap();
            assert_eq!(string.bytes(), text);
            assert_eq!(string.capacity > 15, length > 15);
        }
    }

    /// One test, because the hooks share the list of files.
    #[test]
    fn files_of_mods_share_a_slot() {
        const A: &str = "C:/Game/Data/Generated/Public/ModA/VirtualTextures/A.gts";
        const B: &str = "C:/Game/Data/Generated/Public/ModB/VirtualTextures/B.gts";
        const LATER: &str = "C:/Game/Data/Generated/Public/ModC/VirtualTextures/C.gts";
        const ODD: &str = "C:/Game/Data/Generated/Public/ModD/VirtualTextures/Odd.gts";
        const FULL: [&str; 2] = [
            "C:/Game/Data/Generated/Public/ModE/VirtualTextures/E.gts",
            "C:/Game/Data/Generated/Public/ModF/VirtualTextures/F.gts",
        ];
        const GAME: &str = "Game.gts";
        const MERGED: &str = "C:/Game/Data/VirtualTextureLimitFix_1.gts";
        fake::install(vec![
            ("A.gts", small(b'a')),
            ("B.gts", small(b'b')),
            ("C.gts", small(b'c')),
            ("E.gts", small(b'e')),
            ("F.gts", small(b'f')),
            ("Odd.gts", b"GRPG, but not a file to merge".to_vec()),
            ("Game.gts", b"GRPG".to_vec()),
        ]);
        let _ = FUNCTIONS.set(Functions {
            open: game_open,
            close: game_close,
        });
        let call = |hook: Open, path: &str| {
            // SAFETY: the stand-ins ignore the manager.
            unsafe { hook(0, 3, &GameString::of(path.as_bytes()).unwrap(), 0) }
        };
        let close = |hook: Close, path: &str| {
            // SAFETY: as above.
            unsafe { hook(0, 0, &GameString::of(path.as_bytes()).unwrap()) };
        };
        let expect = |files: &[(&str, u32)]| {
            let files: Vec<_> = files.iter().map(|(name, n)| ((*name).to_owned(), *n)).collect();
            assert_eq!(*OPEN.lock().unwrap(), files);
            assert_eq!(fake::open_files(), 0);
        };

        for path in [A, ODD, B] {
            assert_eq!(call(preload, path), NO_SLOT);
        }
        expect(&[]);
        // The first texture opens all files. The odd one keeps its own slot.
        assert_eq!(call(texture, GAME), 2);
        expect(&[(ODD, 1), (MERGED, 1), (GAME, 1)]);
        // The game may spell the path in another way.
        assert_eq!(call(texture, &A.to_uppercase().replace('/', "\\")), 1);
        call(texture, B);
        call(texture, ODD);
        expect(&[(ODD, 2), (MERGED, 3), (GAME, 1)]);
        for path in [A, B, ODD, GAME] {
            close(texture_close, path);
        }
        expect(&[(ODD, 1), (MERGED, 1), (GAME, 0)]);

        let merged = fake::library_reads(MERGED, 0, 0xc0).unwrap();
        assert!(merged.starts_with(b"GRPG"));
        assert!(fake::library_reads(MERGED, 1 << 40, 4).is_none());

        // The merged file stays open when its mods unload and load again.
        for path in [A, B, ODD] {
            close(unload, path);
        }
        for path in [A, LATER, B] {
            call(preload, path);
        }
        close(unload, LATER);
        call(preload, LATER);
        call(texture, A);
        // A file alone gains nothing from a merge.
        let open = [(ODD, 0), (MERGED, 2), (GAME, 0), (LATER, 1)];
        expect(&open);

        // All slots are in use now. Only the textures of the new mods are missing.
        for path in FULL {
            call(preload, path);
        }
        for path in FULL {
            assert_eq!(call(texture, path), NO_SLOT);
        }
        expect(&open);
        assert_eq!(call(texture, A), 1);
    }
}
