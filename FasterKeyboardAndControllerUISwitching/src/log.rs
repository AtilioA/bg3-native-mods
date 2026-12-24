//! `FasterKeyboardAndControllerUISwitching.log` next to the DLL.

use std::{
    fmt,
    fs::File,
    io::Write,
    path::Path,
    sync::{Mutex, OnceLock, PoisonError},
};

static FILE: OnceLock<Mutex<File>> = OnceLock::new();

/// Starts a fresh log. Without one (read-only folder) the mod still works, silently.
pub(crate) fn open(path: &Path) {
    if let Ok(file) = File::create(path) {
        let _ = FILE.set(Mutex::new(file));
    }
}

/// Writes one line.
pub(crate) fn line(text: fmt::Arguments<'_>) {
    if let Some(file) = FILE.get() {
        let mut file = file.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = writeln!(file, "[FasterKeyboardAndControllerUISwitching] {text}");
    }
}
