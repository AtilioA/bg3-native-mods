//! Small log placed beside the DLL.

#![forbid(unsafe_code)]

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};

static FILE: OnceLock<Mutex<File>> = OnceLock::new();

/// Opens the log file beside the DLL, empty unless `keep`. Errors are ignored so logging never breaks startup.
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
                let _ = writeln!(file, "{info}");
            }
        }));
    }
}

/// Writes one line to the log file.
pub(crate) fn line(args: fmt::Arguments<'_>) {
    if let Some(mutex) = FILE.get() {
        let mut guard = mutex.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = writeln!(guard, "{args}");
    }
}
