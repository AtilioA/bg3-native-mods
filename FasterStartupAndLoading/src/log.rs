//! `FasterStartupAndLoading.log`, next to the DLL.

#![forbid(unsafe_code)]

use std::{
    fmt,
    fs::{File, OpenOptions},
    io::Write,
    path::Path,
    sync::{Mutex, OnceLock, PoisonError},
};

static FILE: OnceLock<Mutex<File>> = OnceLock::new();

/// Opens the log, empty unless `keep`. Without one, the mod works all the same.
pub(crate) fn open(path: &Path, keep: bool) {
    if !keep {
        let _ = File::create(path);
    }
    // Append, because a reloaded debug build shares the file with the copy it replaces.
    if let Ok(file) = OpenOptions::new().create(true).append(true).open(path)
        && FILE.set(Mutex::new(file)).is_ok()
    {
        // The DLL aborts on a panic. This records the reason first, but never waits for the lock.
        std::panic::set_hook(Box::new(|info| {
            if let Some(file) = FILE.get()
                && let Ok(mut file) = file.try_lock()
            {
                let _ = writeln!(file, "[FasterStartupAndLoading] {info}");
            }
        }));
    }
}

/// Writes one line.
pub(crate) fn line(text: fmt::Arguments<'_>) {
    #[cfg(test)]
    eprintln!("{text}");
    if let Some(file) = FILE.get() {
        let mut file = file.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = writeln!(file, "[FasterStartupAndLoading] {text}");
    }
}
