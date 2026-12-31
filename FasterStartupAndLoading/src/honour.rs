//! Honour saves need two more modules than the main menu, `Honour` and `HonourX`, so the game loads all mods again for
//! them. If the newest save is one, this adds `HonourX` at the start, and the game adds `Honour`, which it depends on.
//! The game still compares its modules with those of each save or new game, and loads them again if they differ, so a
//! wrong guess costs time and nothing else.
//!
//! Honour mode has its own folders, but a custom game with the same rules does not, so this reads the save itself.

use core::{ffi::c_void, mem, slice};
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::{
    Game,
    patch::{self, Redirect},
    save,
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
type Find = unsafe extern "system" fn(usize, *const View) -> *const Found;
type Describe = unsafe extern "system" fn(*const Found, *mut Entry) -> *mut Entry;
type Append = unsafe extern "system" fn(*mut c_void, *const Entry) -> u32;

/// The game's functions, the pointer to the client, which has a list of installed mods, and the folder with all saves.
struct Functions {
    load: Load,
    find: Find,
    describe: Describe,
    append: Append,
    client: usize,
    profiles: Option<PathBuf>,
}

static FUNCTIONS: OnceLock<Functions> = OnceLock::new();
/// Offset of the client's pointer to the list of installed mods. The pattern `honour mods` contains it.
const CLIENT_MODS: usize = 0x140;

/// # Safety
/// `game` must be verified.
pub(crate) unsafe fn install(game: &Game) -> Result<(), patch::Error> {
    let Game { base, build, .. } = *game;
    let honour = build.honour;
    let at = |offset: usize| base.wrapping_add(offset);
    // SAFETY: these functions of the supported build have these signatures.
    let functions = unsafe {
        Functions {
            load: function!(at(honour.load.1) => Load),
            find: function!(at(honour.find) => Find),
            describe: function!(at(honour.describe) => Describe),
            append: function!(at(honour.append) => Append),
            client: at(build.client),
            profiles: env::var_os("LOCALAPPDATA")
                .map(|local| PathBuf::from(local).join("Larian Studios/Baldur's Gate 3/PlayerProfiles")),
        }
    };
    let _ = FUNCTIONS.set(functions);
    // SAFETY: same signatures (caller for the rest).
    unsafe {
        patch::redirect(&[Redirect {
            at: at(honour.load.0),
            expected: at(honour.load.1),
            replacement: load as *const () as usize,
        }])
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
unsafe fn module(game: &Functions, mods: usize) -> Option<*const Found> {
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
    let Some(game) = FUNCTIONS.get() else {
        // Set before this was installed.
        return request;
    };
    // SAFETY: the game's arguments, and its functions as it calls them.
    unsafe {
        if game.profiles.as_deref().is_some_and(expected)
            && let Some(mods) = follow(game.client).and_then(|client| follow(client.wrapping_add(CLIENT_MODS)))
            && let Some(found) = module(game, mods)
            && !list.is_null()
            && !has(list, (*found).id)
        {
            let mut entry = mem::MaybeUninit::<Entry>::uninit();
            (game.describe)(found, entry.as_mut_ptr());
            // The list gets a copy. This one is never freed: some 50 bytes, once.
            (game.append)((&raw mut (*list).first).cast(), entry.as_ptr());
            crate::log::line(format_args!("honour_module: loads with the other modules"));
        }
        (game.load)(request, list, reload)
    }
}

/// Whether the newest save, and so probably the next one to load, needs the module.
fn expected(profiles: &Path) -> bool {
    newest(profiles).is_some_and(|save| {
        save::has_honour_rules(&save).unwrap_or_else(|error| {
            crate::log::line(format_args!("honour_module: cannot read the newest save: {error}"));
            save.parent()
                .is_some_and(|folder| folder.to_string_lossy().ends_with("__HonourMode"))
        })
    })
}

/// The newest save of all profiles. Some saves are replaced in place, which does not always change the time of their
/// folder, so this looks at the files.
fn newest(profiles: &Path) -> Option<PathBuf> {
    let saves = entries(profiles).flat_map(|profile| {
        let saves = profile.path().join("Savegames");
        entries(&saves.join("Story")).chain(entries(&saves)).collect::<Vec<_>>()
    });
    let files = saves.flat_map(|save| entries(&save.path()).collect::<Vec<_>>());
    files
        .filter(|file| {
            Path::new(&file.file_name())
                .extension()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("lsv"))
        })
        .filter_map(|file| Some((file.metadata().ok()?.modified().ok()?, file.path())))
        .max()
        .map(|(_, path)| path)
}

/// What is in a folder, nothing if it is none.
fn entries(folder: &Path) -> impl Iterator<Item = fs::DirEntry> + use<> {
    fs::read_dir(folder).into_iter().flatten().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ptr;
    use std::time::{Duration, SystemTime};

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
    fn adds_the_module_once_and_only_for_an_honour_save() {
        /// Entries that were added, and lists that were loaded.
        static DONE: std::sync::Mutex<Vec<&str>> = std::sync::Mutex::new(Vec::new());
        static CLIENT: OnceLock<usize> = OnceLock::new();
        const ID: u32 = 7;
        unsafe extern "system" fn find(_: usize, name: *const View) -> *const Found {
            // SAFETY: the name that the hook asks for.
            let name = unsafe { slice::from_raw_parts((*name).start, (*name).length as usize) };
            assert_eq!(name, NAME.as_bytes());
            let mut place = [0; 16];
            place[..NAME.len()].copy_from_slice(NAME.as_bytes());
            let (length, capacity) = (NAME.len().try_into().unwrap(), 15);
            Box::leak(Box::new(Found {
                functions: 0,
                id: ID,
                guid: [0; 2],
                name: Text {
                    place,
                    length,
                    capacity,
                },
            }))
        }
        unsafe extern "system" fn describe(found: *const Found, entry: *mut Entry) -> *mut Entry {
            // SAFETY: a module, and room for an entry.
            unsafe {
                entry.write(Entry {
                    id: (*found).id,
                    rest: [0; 0x70],
                });
            }
            entry
        }
        unsafe extern "system" fn append(_: *mut c_void, entry: *const Entry) -> u32 {
            // SAFETY: an entry of `describe`.
            assert_eq!(unsafe { (*entry).id }, ID);
            DONE.lock().unwrap().push("added");
            0
        }
        unsafe extern "system" fn load_all(request: *mut c_void, _: *mut List, reload: u8) -> *mut c_void {
            assert_eq!(reload, 1);
            DONE.lock().unwrap().push("loaded");
            request
        }
        let profiles = env::temp_dir().join(format!("fsl-honour-load-{}", std::process::id()));
        let saves = profiles.join("Public/Savegames/Story/save");
        fs::create_dir_all(&saves).unwrap();
        let client = Box::leak(Box::new([0_usize; CLIENT_MODS / 8 + 1]));
        client[CLIENT_MODS / 8] = 1;
        let _ = FUNCTIONS.set(Functions {
            load: load_all,
            find,
            describe,
            append,
            client: ptr::from_ref(CLIENT.get_or_init(|| client.as_ptr() as usize)) as usize,
            profiles: Some(profiles.clone()),
        });
        let ask = |save: &[u8], entries: &[Entry]| {
            fs::write(saves.join("save.lsv"), save).unwrap();
            let length = entries.len().try_into().unwrap();
            let mut list = List {
                functions: 0,
                first: entries.as_ptr(),
                capacity: length,
                length,
            };
            let request = ptr::without_provenance_mut(5);
            // SAFETY: a valid list, and the test's own functions.
            assert_eq!(unsafe { load(request, &raw mut list, 1) }, request);
            mem::take(&mut *DONE.lock().unwrap())
        };
        let entry = |id| Entry { id, rest: [0; 0x70] };
        let honour = save::tests::honour_mode();
        assert_eq!(ask(&save::tests::custom(false), &[entry(1)]), ["loaded"]);
        assert_eq!(ask(&honour, &[entry(1)]), ["added", "loaded"]);
        assert_eq!(ask(&honour, &[entry(1), entry(ID)]), ["loaded"], "already in the list");
        assert_eq!(ask(b"not a save", &[]), ["loaded"]);
        fs::remove_dir_all(&profiles).unwrap();
    }

    #[test]
    fn finds_the_newest_save() {
        let profiles = env::temp_dir().join(format!("fsl-honour-{}", std::process::id()));
        let _ = fs::remove_dir_all(&profiles);
        assert_eq!(newest(&profiles), None);
        let saves = profiles.join("Public/Savegames/Story");
        let add = |name: &str, seconds, bytes: &[u8]| {
            let folder = saves.join(name);
            fs::create_dir_all(&folder).unwrap();
            let path = folder.join("save.lsv");
            fs::write(&path, bytes).unwrap();
            fs::write(folder.join("save.WebP"), []).unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() + Duration::from_secs(seconds))
                .unwrap();
            path
        };
        let normal = add("Tav-1__QuickSave_1", 60, &save::tests::custom(false));
        assert_eq!(newest(&profiles), Some(normal.clone()));
        assert!(!save::has_honour_rules(&normal).unwrap());
        let honour = add("1-2__HonourMode", 120, &save::tests::honour_mode());
        assert_eq!(newest(&profiles), Some(honour.clone()));
        assert!(save::has_honour_rules(&honour).unwrap());
        let custom = add("Tav-1__QuickSave_1", 180, &save::tests::custom(true));
        assert_eq!(newest(&profiles), Some(custom.clone()));
        assert!(save::has_honour_rules(&custom).unwrap());
        fs::remove_dir_all(&profiles).unwrap();
    }
}
