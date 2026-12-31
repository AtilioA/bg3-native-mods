//! The game asks Windows whether a loose version exists before it opens any file from a pak. For most of them not even
//! the folder exists, so one answer is enough for all files in it. If the folder exists, one listing is.
//!
//! Most mods have no loose files at all. Then `Public/<Mod>` does not exist, which answers for all folders inside.
//!
//! The game also asks again and again for what does exist: for the pak, each time it opens a file from it.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs,
    os::windows::ffi::OsStringExt,
    slice,
    sync::{
        LazyLock, PoisonError, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GetLastError, SetLastError},
    Storage::FileSystem::{GetFileAttributesW, INVALID_FILE_ATTRIBUTES},
};

use mod_core::paths::{inside_data, mods_above, normal, plain};

use crate::{
    Game,
    clock::now,
    image::{self, Import},
    paks, patch,
};

/// A file or folder created while the game runs is noticed after this many milliseconds.
const VALID: u64 = 1000;
/// Folder and name together, without the separator and the null.
const LONGEST: usize = 259;
/// Larger folders are not listed.
const LARGEST: usize = 5000;

enum Folder {
    Missing,
    /// A file was not in it. The next time, a listing pays off.
    Seen,
    /// Names in it, in lower case.
    Listed(HashSet<String>),
    TooLarge,
}

/// Folders by path, and when each was looked at.
type Folders = HashMap<Box<[u16]>, (u64, Folder)>;

static FOLDERS: LazyLock<RwLock<Folders>> = LazyLock::new(RwLock::default);
/// Folders of whole mods, when each was looked at, and whether it was missing.
type Mods = HashMap<Box<[u16]>, (u64, bool)>;

static MODS: LazyLock<RwLock<Mods>> = LazyLock::new(RwLock::default);
static USE_MODS: AtomicBool = AtomicBool::new(false);

/// Attributes of what exists, by path, and when they were asked for. `None`: they count until the game ends.
type Existing = HashMap<Box<[u16]>, (Option<u64>, u32)>;

static EXISTING: LazyLock<RwLock<Existing>> = LazyLock::new(RwLock::default);
static USE_EXISTING: AtomicBool = AtomicBool::new(false);

/// # Safety
/// As [`image::replace`].
pub(crate) unsafe fn install(game: &Game) -> Result<(), patch::Error> {
    USE_MODS.store(game.config.missing_mods, Ordering::Relaxed);
    USE_EXISTING.store(game.config.existing_files, Ordering::Relaxed);
    // SAFETY: same signature (caller for the rest).
    unsafe { image::replace(game, &[(Import::GetFileAttributesW, attributes as *const () as usize)]) }
}

/// A null-terminated path, its folder part and its name.
///
/// # Safety
/// `path` must be null or a null-terminated string that outlives the result.
unsafe fn split<'a>(path: *const u16) -> Option<[&'a [u16]; 3]> {
    if path.is_null() {
        return None;
    }
    // SAFETY: null-terminated (caller).
    let path = unsafe {
        let length = (0..0x8000_usize).find(|&index| *path.add(index) == 0)?;
        slice::from_raw_parts(path, length)
    };
    let end = path
        .iter()
        .rposition(|&c| c == u16::from(b'\\') || c == u16::from(b'/'))?;
    Some([path, path.get(..end)?, path.get(end.checked_add(1)?..)?])
}

/// Whether the folder of the whole mod is missing.
fn mod_missing(folder: &[u16], time: u64) -> bool {
    mods_above(folder).any(|above| {
        let known = MODS.read().unwrap_or_else(PoisonError::into_inner).get(above).copied();
        if let Some((since, missing)) = known
            && time.wrapping_sub(since) < VALID
        {
            return missing;
        }
        let path: Vec<u16> = above.iter().copied().chain([0]).collect();
        // SAFETY: a null-terminated path, and its error code.
        let missing = unsafe {
            GetFileAttributesW(path.as_ptr()) == INVALID_FILE_ATTRIBUTES
                && matches!(GetLastError(), ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
        };
        let mut mods = MODS.write().unwrap_or_else(PoisonError::into_inner);
        mods.insert(above.into(), (time, missing));
        missing
    })
}

fn list(folder: &[u16]) -> Option<Folder> {
    let mut names = HashSet::new();
    for entry in fs::read_dir(OsString::from_wide(folder)).ok()? {
        if names.len() >= LARGEST {
            return Some(Folder::TooLarge);
        }
        names.insert(entry.ok()?.file_name().to_string_lossy().to_ascii_lowercase());
    }
    Some(Folder::Listed(names))
}

unsafe extern "system" fn attributes(path: *const u16) -> u32 {
    // SAFETY: the game passes a null-terminated path, as Windows requires.
    let Some([whole, folder, name]) = (unsafe { split(path) }) else {
        // SAFETY: the original call.
        return unsafe { GetFileAttributesW(path) };
    };
    let time = now();
    let existing = USE_EXISTING.load(Ordering::Relaxed);
    if existing && let Some(found) = still_exists(whole, time) {
        return found;
    }
    // SAFETY: as above.
    let found = unsafe { ask(path, folder, name, time) };
    if existing && found != INVALID_FILE_ATTRIBUTES {
        let mut existing = EXISTING.write().unwrap_or_else(PoisonError::into_inner);
        // With the lock, so `forget` comes after this if the pak is let go now.
        let until_exit = paks::keeps_open(whole);
        if until_exit || inside_data(folder).is_some() {
            existing.insert(whole.into(), ((!until_exit).then_some(time), found));
        }
    }
    found
}

/// The game may have deleted, moved or replaced this file. It asks right away whether that worked.
pub(crate) fn forget(path: &[u16]) {
    let same = |other: &[u16]| normal(other).eq(normal(path));
    let mut existing = EXISTING.write().unwrap_or_else(PoisonError::into_inner);
    existing.retain(|other, _| !same(other));
}

/// The attributes of something that existed a moment ago, or that nobody can delete.
fn still_exists(path: &[u16], time: u64) -> Option<u32> {
    let existing = EXISTING.read().unwrap_or_else(PoisonError::into_inner);
    let &(since, attributes) = existing.get(path)?;
    since
        .is_none_or(|since| time.wrapping_sub(since) < VALID)
        .then_some(attributes)
}

/// Answers from what is known about the folder, or asks Windows.
///
/// # Safety
/// `path` must be null-terminated, and consist of `folder` and `name`.
unsafe fn ask(path: *const u16, folder: &[u16], name: &[u16], time: u64) -> u32 {
    let mut seen = false;
    let mut answer = None;
    if let Some((since, known)) = FOLDERS.read().unwrap_or_else(PoisonError::into_inner).get(folder)
        && time.wrapping_sub(*since) < VALID
    {
        match known {
            Folder::Missing if plain(name).is_some() => answer = Some(ERROR_PATH_NOT_FOUND),
            Folder::Seen => seen = true,
            Folder::Listed(names) if plain(name).is_some_and(|name| !names.contains(&name)) => {
                answer = Some(ERROR_FILE_NOT_FOUND);
            }
            Folder::Missing | Folder::Listed(_) | Folder::TooLarge => {}
        }
        if answer.is_none() && !seen {
            // SAFETY: the original call.
            return unsafe { GetFileAttributesW(path) };
        }
    } else if USE_MODS.load(Ordering::Relaxed)
        && folder.len().saturating_add(name.len()) < LONGEST
        && plain(name).is_some()
        && mod_missing(folder, time)
    {
        answer = Some(ERROR_PATH_NOT_FOUND);
    }
    if let Some(error) = answer {
        // SAFETY: what Windows reports for this file.
        unsafe { SetLastError(error) };
        return INVALID_FILE_ATTRIBUTES;
    }
    // SAFETY: the original call, and its error code, which must survive our bookkeeping.
    unsafe {
        let result = GetFileAttributesW(path);
        let error = GetLastError();
        if result == INVALID_FILE_ATTRIBUTES {
            let state = match error {
                ERROR_FILE_NOT_FOUND if seen => list(folder),
                _ if inside_data(folder).is_none() => None,
                // Windows says the same of a path that is too long.
                ERROR_PATH_NOT_FOUND if folder.len().saturating_add(name.len()) < LONGEST => Some(Folder::Missing),
                ERROR_FILE_NOT_FOUND => Some(Folder::Seen),
                _ => None,
            };
            if let Some(state) = state {
                let mut folders = FOLDERS.write().unwrap_or_else(PoisonError::into_inner);
                folders.insert(folder.into(), (time, state));
            }
        }
        SetLastError(error);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, os::windows::ffi::OsStrExt, path::Path, process, thread, time::Duration};

    const MISSING: (u32, u32) = (INVALID_FILE_ATTRIBUTES, ERROR_PATH_NOT_FOUND);
    const ABSENT: (u32, u32) = (INVALID_FILE_ATTRIBUTES, ERROR_FILE_NOT_FOUND);

    fn attributes_of(path: &Path) -> (u32, u32) {
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: a null-terminated path.
        unsafe {
            SetLastError(0);
            (attributes(path.as_ptr()), GetLastError())
        }
    }

    fn wait() {
        thread::sleep(Duration::from_millis(VALID.wrapping_add(50)));
    }

    #[test]
    fn remembers_folders_only_briefly() {
        let root = env::temp_dir().join(format!("load-speedup-{}", process::id()));
        fs::create_dir_all(&root).unwrap();
        let folder = root.join("Data").join("Public").join("new");
        assert_eq!(attributes_of(&folder.join("a.txt")), MISSING);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("A b.TXT"), "").unwrap();
        assert_eq!(attributes_of(&folder.join("a.txt")), MISSING, "remembered");
        wait();
        assert_eq!(attributes_of(&folder.join("a.txt")), ABSENT);
        assert_eq!(attributes_of(&folder.join("a.txt")), ABSENT, "listed now");
        fs::write(folder.join("a.txt"), "").unwrap();
        assert_eq!(attributes_of(&folder.join("a.txt")), ABSENT, "remembered");
        for exists in ["a b.txt", "A B.txt", "a B.TXT.", "a b.txt "] {
            assert_ne!(
                attributes_of(&folder.join(exists)).0,
                INVALID_FILE_ATTRIBUTES,
                "{exists}"
            );
        }
        assert_eq!(attributes_of(&folder.join("b.txt")), ABSENT);
        wait();
        assert_ne!(attributes_of(&folder.join("a.txt")).0, INVALID_FILE_ATTRIBUTES);
        // Elsewhere the game may make folders and files, so nothing is remembered.
        let made = root.join("made");
        assert_eq!(attributes_of(&made.join("a.txt")), MISSING);
        fs::create_dir_all(&made).unwrap();
        fs::write(made.join("a.txt"), "").unwrap();
        assert_ne!(attributes_of(&made.join("a.txt")).0, INVALID_FILE_ATTRIBUTES);
        for _ in 0..3 {
            assert_eq!(attributes_of(&root.join("a.txt")), ABSENT);
        }
        fs::write(root.join("a.txt"), "").unwrap();
        assert_ne!(attributes_of(&root.join("a.txt")).0, INVALID_FILE_ATTRIBUTES);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn remembers_mods_without_loose_files() {
        USE_MODS.store(true, Ordering::Relaxed);
        let root = env::temp_dir().join(format!("load-speedup-mods-{}", process::id()));
        let public = root.join("Data").join("Public");
        fs::create_dir_all(public.join("Loose")).unwrap();
        let mod_folder = public.join("Packed");
        assert_eq!(attributes_of(&mod_folder.join("a").join("a.txt")), MISSING);
        let other = mod_folder.join("b");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("a.txt"), "").unwrap();
        assert_eq!(
            attributes_of(&other.join("a.txt")),
            MISSING,
            "remembered for the whole mod"
        );
        wait();
        assert_ne!(attributes_of(&other.join("a.txt")).0, INVALID_FILE_ATTRIBUTES);
        let loose = public.join("Loose");
        assert_eq!(attributes_of(&loose.join("a").join("a.txt")), MISSING);
        fs::create_dir_all(loose.join("b")).unwrap();
        fs::write(loose.join("b").join("a.txt"), "").unwrap();
        assert_ne!(attributes_of(&loose.join("b").join("a.txt")).0, INVALID_FILE_ATTRIBUTES);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn remembers_what_exists() {
        let path = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        let mut existing = EXISTING.write().unwrap();
        existing.insert(path("files test 1").into(), (Some(5000), 0x20));
        existing.insert(path("files test 2").into(), (None, 0x21));
        drop(existing);
        assert_eq!(still_exists(&path("files test 1"), 5000 + VALID - 1), Some(0x20));
        assert_eq!(still_exists(&path("files test 1"), 5000 + VALID), None);
        assert_eq!(still_exists(&path("files test 2"), u64::MAX), Some(0x21));
        assert_eq!(still_exists(&path("files test 3"), 0), None);
    }
}
