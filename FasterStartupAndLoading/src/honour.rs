//! Honour saves need two more modules than the main menu, `Honour` and `HonourX`, so the game loads all mods again for
//! them. If the newest save is one, this adds `HonourX` at the start, and the game adds `Honour`, which it depends on.
//! The game still compares its modules with those of each save or new game, and loads them again if they differ, so a
//! wrong guess costs time and nothing else.
//!
//! Honour saves have their own folders. A custom game with Honour rules does not, so this also notes whether the last
//! loaded save needed the module.

use core::{ffi::c_void, mem, slice};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::SystemTime,
};

use crate::{
    game::Build,
    patch::{self, Redirect},
};

const NAME: &str = "HonourX";

/// Name of a module, for the game's search.
#[repr(C)]
struct View {
    start: *const u8,
    length: u32,
}

/// The game's text: up to 15 bytes in place, more behind a pointer.
#[repr(C)]
struct Text {
    place: [u8; 16],
    length: u32,
    capacity: u32,
}

/// Start of a module: a table of functions, its ID, and its name.
#[repr(C)]
struct Found {
    functions: usize,
    id: u32,
    guid: [u64; 2],
    name: Text,
}

/// Entry in a list of modules to load.
#[repr(C, align(8))]
struct Entry {
    id: u32,
    rest: [u8; 0x70],
}

#[repr(C)]
struct List {
    functions: usize,
    first: *const Entry,
    capacity: u32,
    length: u32,
}

type Load = unsafe extern "system" fn(*mut c_void, *mut List, u8) -> *mut c_void;
type AddRules = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut List);
type Find = unsafe extern "system" fn(usize, *const View) -> *const Found;
type Describe = unsafe extern "system" fn(*const Found, *mut Entry) -> *mut Entry;
type Append = unsafe extern "system" fn(*mut c_void, *const Entry) -> u32;

/// The game's functions, and the pointers to client and server, which each have a list of installed mods.
struct Game {
    load: Load,
    add_rules: AddRules,
    find: Find,
    describe: Describe,
    append: Append,
    client: usize,
    server: usize,
}

static GAME: OnceLock<Game> = OnceLock::new();
/// Offsets of the list of installed mods: the client has a pointer to it, the server the list itself.
const CLIENT_MODS: usize = 0x140;
const SERVER_MODS: usize = 0xd0;

/// # Safety
/// `base` must be the executable matching `build`, and its code must not have started.
pub(crate) unsafe fn install(base: usize, build: &Build) -> Result<(), patch::Error> {
    let honour = build.honour;
    let at = |offset: usize| base.wrapping_add(offset);
    // SAFETY: these functions of the supported build have these signatures.
    let game = unsafe {
        Game {
            load: mem::transmute::<usize, Load>(at(honour.load.1)),
            add_rules: mem::transmute::<usize, AddRules>(at(honour.add_rules.1)),
            find: mem::transmute::<usize, Find>(at(honour.find)),
            describe: mem::transmute::<usize, Describe>(at(honour.describe)),
            append: mem::transmute::<usize, Append>(at(honour.append)),
            client: at(build.client),
            server: at(honour.server),
        }
    };
    let _ = GAME.set(game);
    // SAFETY: same signatures (caller for the rest).
    unsafe {
        patch::redirect(&[
            Redirect {
                at: at(honour.load.0),
                expected: at(honour.load.1),
                replacement: load as *const () as usize,
            },
            Redirect {
                at: at(honour.add_rules.0),
                expected: at(honour.add_rules.1),
                replacement: add_rules as *const () as usize,
            },
        ])
    }
}

/// What the pointer at `at` points at, if anything.
///
/// # Safety
/// `at` must be a pointer of the game.
unsafe fn follow(at: usize) -> Option<usize> {
    // SAFETY: a valid pointer (caller).
    let to = unsafe { AtomicUsize::from_ptr(at as *mut usize).load(Ordering::Acquire) };
    (to != 0).then_some(to)
}

/// The installed module, if there is one.
///
/// # Safety
/// `mods` must be a list of installed mods that is ready.
unsafe fn module(game: &Game, mods: usize) -> Option<*const Found> {
    // SAFETY: the game finds modules by name in the same way, and returns an empty one if there is none.
    unsafe {
        let name = View {
            start: NAME.as_ptr(),
            length: u32::try_from(NAME.len()).ok()?,
        };
        let found = (game.find)(mods, &raw const name);
        // The name is short enough to be in place.
        let named = !found.is_null()
            && (*found).name.length == name.length
            && (*found).name.capacity < 16
            && (*found).name.place.starts_with(NAME.as_bytes());
        named.then_some(found)
    }
}

/// # Safety
/// `list` must be the game's.
unsafe fn has(list: *const List, id: u32) -> bool {
    // SAFETY: a valid list (caller); an empty one may have no memory.
    unsafe {
        let List { first, length, .. } = list.read();
        !first.is_null()
            && slice::from_raw_parts(first, length as usize)
                .iter()
                .any(|entry| entry.id == id)
    }
}

/// Asks the game to load the modules at its start.
unsafe extern "system" fn load(request: *mut c_void, list: *mut List, reload: u8) -> *mut c_void {
    let Some(game) = GAME.get() else {
        // Set before this was installed.
        return request;
    };
    // SAFETY: the game's arguments, and its functions as it calls them.
    unsafe {
        if expected()
            && let Some(mods) = follow(game.client).and_then(|client| follow(client.wrapping_add(CLIENT_MODS)))
            && let Some(found) = module(game, mods)
            && !list.is_null()
            && !has(list, (*found).id)
        {
            let mut entry = mem::MaybeUninit::<Entry>::uninit();
            (game.describe)(found, entry.as_mut_ptr());
            // The list gets a copy. This one is never freed: some 50 bytes, once.
            (game.append)((&raw mut (*list).first).cast(), entry.as_ptr());
            crate::log(format_args!("honour_module: loads with the other modules"));
        }
        (game.load)(request, list, reload)
    }
}

/// Adds the modules that the rules of a save need to those of its mods.
unsafe extern "system" fn add_rules(session: *mut c_void, rules: *mut c_void, list: *mut List) {
    let Some(game) = GAME.get() else { return };
    // SAFETY: the original call, then reading what it finished.
    let needed = unsafe {
        (game.add_rules)(session, rules, list);
        follow(game.server)
            .and_then(|server| module(game, server.wrapping_add(SERVER_MODS)))
            .is_some_and(|found| has(list, (*found).id))
    };
    if let Err(error) = keep(needed) {
        crate::log(format_args!("honour_module: {error}"));
    }
}

/// Whether the next save to load probably needs the module.
fn expected() -> bool {
    let newest = env::var_os("LOCALAPPDATA").and_then(|local| {
        newest_is_honour(&PathBuf::from(local).join("Larian Studios/Baldur's Gate 3/PlayerProfiles"))
    });
    newest == Some(true) || note().is_some_and(|note| note.exists())
}

/// Whether the newest save of all profiles is in a folder for Honour saves.
fn newest_is_honour(profiles: &Path) -> Option<bool> {
    let saves = folders(profiles).flat_map(|(profile, _)| {
        let saves = profile.join("Savegames");
        folders(&saves.join("Story")).chain(folders(&saves)).collect::<Vec<_>>()
    });
    saves
        .filter(|(save, _)| save.file_name().is_some_and(|name| name != "Story"))
        .map(|(save, changed)| {
            let honour = save.to_string_lossy().ends_with("__HonourMode");
            // Such a save is replaced in place, which does not always change the time of its folder.
            let changed = if honour {
                newest_file(&save).unwrap_or(changed)
            } else {
                changed
            };
            (changed, honour)
        })
        .max()
        .map(|(_, honour)| honour)
}

fn folders(at: &Path) -> impl Iterator<Item = (PathBuf, SystemTime)> {
    fs::read_dir(at).into_iter().flatten().flatten().filter_map(|entry| {
        let data = entry.metadata().ok()?;
        data.is_dir().then_some((entry.path(), data.modified().ok()?))
    })
}

fn newest_file(folder: &Path) -> Option<SystemTime> {
    let files = fs::read_dir(folder).ok()?.flatten();
    files.filter_map(|entry| entry.metadata().ok()?.modified().ok()).max()
}

/// The file that exists if the last loaded save needed the module.
fn note() -> Option<PathBuf> {
    Some(
        PathBuf::from(env::var_os("LOCALAPPDATA")?)
            .join("FasterStartupAndLoading")
            .join("honour"),
    )
}

fn keep(needed: bool) -> io::Result<()> {
    let Some(note) = note() else { return Ok(()) };
    if needed == note.exists() {
        return Ok(());
    }
    if needed {
        if let Some(folder) = note.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(note, [])
    } else {
        fs::remove_file(note)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_game_layout() {
        assert_eq!(size_of::<Entry>(), 0x78);
        assert_eq!(mem::offset_of!(List, first), 8);
        assert_eq!(mem::offset_of!(List, length), 0x14);
        assert_eq!(mem::offset_of!(Found, id), 8);
        assert_eq!(mem::offset_of!(Found, name), 0x20);
    }

    #[test]
    fn finds_ids() {
        let entry = |id| Entry { id, rest: [0; 0x70] };
        let entries = [entry(3), entry(7)];
        let list = |first, length| List {
            functions: 0,
            first,
            capacity: length,
            length,
        };
        let (both, one) = (list(entries.as_ptr(), 2), list(entries.as_ptr(), 1));
        let none = list(core::ptr::null(), 0);
        // SAFETY: valid lists.
        unsafe {
            assert!(has(&raw const both, 7));
            assert!(!has(&raw const one, 7));
            assert!(!has(&raw const none, 7));
        }
    }

    #[test]
    fn looks_at_the_newest_save() {
        let profiles = env::temp_dir().join(format!("fsl-honour-{}", std::process::id()));
        let _ = fs::remove_dir_all(&profiles);
        assert_eq!(newest_is_honour(&profiles), None);
        let saves = profiles.join("Public/Savegames/Story");
        let add = |name: &str, seconds| {
            let folder = saves.join(name);
            fs::create_dir_all(&folder).unwrap();
            let file = fs::File::create(folder.join("save.lsv")).unwrap();
            file.set_modified(SystemTime::now() + std::time::Duration::from_secs(seconds))
                .unwrap();
        };
        add("Tav-1__QuickSave_1", 0);
        assert_eq!(newest_is_honour(&profiles), Some(false));
        add("1-2__HonourMode", 60);
        assert_eq!(newest_is_honour(&profiles), Some(true));
        fs::remove_dir_all(&profiles).unwrap();
    }
}
