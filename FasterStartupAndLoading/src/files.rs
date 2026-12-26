//! The game asks Windows whether a loose version exists before it opens any file from a pak. For most of them not even
//! the folder exists, so one answer is enough for all files in it. If the folder exists, one listing is.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs,
    os::windows::ffi::OsStringExt,
    slice,
    sync::{LazyLock, PoisonError, RwLock},
};

use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GetLastError, SetLastError},
    Storage::FileSystem::{GetFileAttributesW, INVALID_FILE_ATTRIBUTES},
};

use crate::{
    clock::now,
    game::Build,
    image::{self, Import},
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

/// # Safety
/// As [`image::replace`].
pub(crate) unsafe fn install(base: usize, build: &Build) -> bool {
    // SAFETY: same signature (caller for the rest).
    unsafe {
        image::replace(
            base,
            build,
            Import::GetFileAttributesW,
            attributes as *const () as usize,
        )
    }
}

/// The folder part and the name of a null-terminated path.
///
/// # Safety
/// `path` must be null or a null-terminated string that outlives the result.
unsafe fn split<'a>(path: *const u16) -> Option<(&'a [u16], &'a [u16])> {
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
    Some((path.get(..end)?, path.get(end.checked_add(1)?..)?))
}

/// A name in lower case, if Windows can only mean exactly this name: plain ASCII, no short `~1` form, no pattern, and
/// no dot or space at the end, which Windows ignores.
fn plain(name: &[u16]) -> Option<String> {
    let name = String::from_utf16(name).ok()?;
    let simple = |c: char| c.is_ascii_alphanumeric() || "._- ()[]+,&'!#$%@{}".contains(c);
    (name.chars().all(simple) && !name.is_empty() && !name.ends_with(['.', ' '])).then(|| name.to_ascii_lowercase())
}

/// Whether this is one of the game's data folders, which it only reads. In others it could write a file and look for it
/// right away.
fn only_read(folder: &[u16]) -> bool {
    let folder = String::from_utf16_lossy(folder).to_ascii_lowercase().replace('/', "\\");
    folder.rsplit_once("\\data\\").is_some_and(|(_, inside)| {
        let mut parts = inside.split('\\');
        let first = parts.next();
        first.is_some_and(|first| ["public", "mods", "generated", "localization"].contains(&first))
            && !parts.any(|part| part == "..")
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
    let Some((folder, name)) = (unsafe { split(path) }) else {
        // SAFETY: the original call.
        return unsafe { GetFileAttributesW(path) };
    };
    let time = now();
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
                _ if !only_read(folder) => None,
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

    fn ask(path: &Path) -> (u32, u32) {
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
        assert_eq!(ask(&folder.join("a.txt")), MISSING);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("A b.TXT"), "").unwrap();
        assert_eq!(ask(&folder.join("a.txt")), MISSING, "remembered");
        wait();
        assert_eq!(ask(&folder.join("a.txt")), ABSENT);
        assert_eq!(ask(&folder.join("a.txt")), ABSENT, "listed now");
        fs::write(folder.join("a.txt"), "").unwrap();
        assert_eq!(ask(&folder.join("a.txt")), ABSENT, "remembered");
        for exists in ["a b.txt", "A B.txt", "a B.TXT.", "a b.txt "] {
            assert_ne!(ask(&folder.join(exists)).0, INVALID_FILE_ATTRIBUTES, "{exists}");
        }
        assert_eq!(ask(&folder.join("b.txt")), ABSENT);
        wait();
        assert_ne!(ask(&folder.join("a.txt")).0, INVALID_FILE_ATTRIBUTES);
        // Elsewhere the game may make folders and files, so nothing is remembered.
        let made = root.join("made");
        assert_eq!(ask(&made.join("a.txt")), MISSING);
        fs::create_dir_all(&made).unwrap();
        fs::write(made.join("a.txt"), "").unwrap();
        assert_ne!(ask(&made.join("a.txt")).0, INVALID_FILE_ATTRIBUTES);
        for _ in 0..3 {
            assert_eq!(ask(&root.join("a.txt")), ABSENT);
        }
        fs::write(root.join("a.txt"), "").unwrap();
        assert_ne!(ask(&root.join("a.txt")).0, INVALID_FILE_ATTRIBUTES);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn asks_windows_about_unusual_names() {
        let wide = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(plain(&wide("Ab_1.LSF")).as_deref(), Some("ab_1.lsf"));
        for name in ["", "a.", "a ", "progra~1", "a*", "\u{e9}", "a:b"] {
            assert_eq!(plain(&wide(name)), None, "{name}");
        }
    }
}
