//! `FasterKeyboardAndControllerUISwitching.log` next to the DLL.

#![forbid(unsafe_code)]

use std::{
    fmt,
    fs::{File, OpenOptions},
    io::Write,
    path::Path,
    sync::{Mutex, OnceLock, PoisonError},
};

static FILE: OnceLock<Mutex<File>> = OnceLock::new();

/// Opens the log, empty unless `keep`. Without one (read-only folder) the mod still works, silently.
pub(crate) fn open(path: &Path, keep: bool) {
    if !keep {
        let _ = File::create(path);
    }
    // Append, because a reloaded debug build shares the file with the copy it replaces.
    if let Ok(file) = OpenOptions::new().create(true).append(true).open(path)
        && FILE.set(Mutex::new(file)).is_ok()
    {
        // The release build aborts on a panic. Record the reason first, but never wait for the lock.
        std::panic::set_hook(Box::new(|info| {
            if let Some(file) = FILE.get()
                && let Ok(mut file) = file.try_lock()
            {
                let _ = writeln!(file, "[FasterKeyboardAndControllerUISwitching] {info}");
            }
        }));
    }
}

/// Writes one line.
pub(crate) fn line(text: fmt::Arguments<'_>) {
    if let Some(file) = FILE.get() {
        let mut file = file.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = writeln!(file, "[FasterKeyboardAndControllerUISwitching] {text}");
    }
}
