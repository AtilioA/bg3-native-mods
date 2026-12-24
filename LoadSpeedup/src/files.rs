//! The game asks Windows whether a loose version exists before it opens any file from a pak. For most of them not even
//! the folder exists, so one answer is enough for all files in it.

use std::{
    collections::HashMap,
    slice,
    sync::{
        LazyLock, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{ERROR_PATH_NOT_FOUND, GetLastError, SetLastError},
    Storage::FileSystem::{GetFileAttributesW, INVALID_FILE_ATTRIBUTES},
};

use crate::image::{self, Import};

/// A folder created while the game runs is noticed after this time.
const VALID: Duration = Duration::from_secs(1);

static MISSING: LazyLock<RwLock<HashMap<Box<[u16]>, Instant>>> = LazyLock::new(RwLock::default);
static ASKED: AtomicU64 = AtomicU64::new(0);
static ANSWERED: AtomicU64 = AtomicU64::new(0);

/// # Safety
/// As [`image::replace`].
pub(crate) unsafe fn install(base: usize) -> bool {
    // SAFETY: same signature (caller for the rest).
    unsafe { image::replace(base, Import::GetFileAttributesW, attributes as *const () as usize) }
}

/// The folder part of a null-terminated path.
///
/// # Safety
/// `path` must be null or a null-terminated string that outlives the result.
unsafe fn folder<'a>(path: *const u16) -> Option<&'a [u16]> {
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
    path.get(..end)
}

unsafe extern "system" fn attributes(path: *const u16) -> u32 {
    let asked = ASKED.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    if asked.is_power_of_two() && asked >= 1024 {
        let answered = ANSWERED.load(Ordering::Relaxed);
        crate::log(format_args!(
            "missing_folders: {asked} asked, {answered} answered from memory"
        ));
    }
    // SAFETY: the game passes a null-terminated path, as Windows requires.
    let Some(folder) = (unsafe { folder(path) }) else {
        // SAFETY: the original call.
        return unsafe { GetFileAttributesW(path) };
    };
    let known = MISSING
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(folder)
        .copied();
    if known.is_some_and(|since| since.elapsed() < VALID) {
        ANSWERED.fetch_add(1, Ordering::Relaxed);
        // SAFETY: what Windows reports for a file in a missing folder.
        unsafe { SetLastError(ERROR_PATH_NOT_FOUND) };
        return INVALID_FILE_ATTRIBUTES;
    }
    // SAFETY: the original call, and its error code, which must survive our bookkeeping.
    unsafe {
        let result = GetFileAttributesW(path);
        let error = GetLastError();
        if result == INVALID_FILE_ATTRIBUTES && error == ERROR_PATH_NOT_FOUND {
            let mut missing = MISSING.write().unwrap_or_else(PoisonError::into_inner);
            missing.insert(folder.into(), Instant::now());
        }
        SetLastError(error);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs, os::windows::ffi::OsStrExt, path::Path, process, thread};

    fn ask(path: &Path) -> (u32, u32) {
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: a null-terminated path.
        unsafe {
            SetLastError(0);
            (attributes(path.as_ptr()), GetLastError())
        }
    }

    #[test]
    fn remembers_missing_folders_only_briefly() {
        let root = env::temp_dir().join(format!("load-speedup-{}", process::id()));
        fs::create_dir_all(&root).unwrap();
        let file = root.join("new").join("a.txt");
        let missing = (INVALID_FILE_ATTRIBUTES, ERROR_PATH_NOT_FOUND);
        assert_eq!(ask(&file), missing);
        let before = ANSWERED.load(Ordering::Relaxed);
        assert_eq!(ask(&file.with_file_name("b.txt")), missing);
        assert_eq!(ANSWERED.load(Ordering::Relaxed), before + 1);
        fs::create_dir(root.join("new")).unwrap();
        fs::write(&file, "").unwrap();
        thread::sleep(VALID);
        assert_ne!(ask(&file).0, INVALID_FILE_ATTRIBUTES);
        // The folder exists now, so a missing file in it is not remembered.
        assert_eq!(ask(&root.join("new").join("b.txt")), (INVALID_FILE_ATTRIBUTES, 2));
        fs::write(root.join("new").join("b.txt"), "").unwrap();
        assert_ne!(ask(&root.join("new").join("b.txt")).0, INVALID_FILE_ATTRIBUTES);
        fs::remove_dir_all(root).unwrap();
    }
}
