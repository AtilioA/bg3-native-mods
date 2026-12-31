//! With mods that contain Osiris goals, the game compiles the complete story again on every load, saves the result to
//! a file, deletes the story engine and loads the file into a new one. The same source always gives the same file, except
//! for the date in its header, which the game never reads. So this keeps the file.

use core::{ffi::c_void, ptr, slice};
use std::{
    env,
    ffi::OsString,
    fs, io,
    os::windows::ffi::OsStringExt,
    path::{Component, Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Instant, SystemTime},
};

use windows_sys::Win32::System::{
    Diagnostics::Debug::IMAGE_NT_HEADERS64, LibraryLoader::GetModuleHandleW, SystemServices::IMAGE_DOS_HEADER,
};

use crate::{
    Game,
    patch::{self, Redirect},
};

/// `bool (Story*, const std::wstring& source, const std::wstring& log)`: compiles, and writes `source` + `.osi`. The
/// game does not load the story if this returns false.
type Compile = unsafe extern "system" fn(*const c_void, *const c_void, *const c_void) -> u8;

/// Offset of the `COsiris` pointer in the first argument. Without one, the game does nothing.
const OSIRIS: usize = 0x10;
/// Compiled stories to keep, about 32 MB each: one for every set of mods in use.
const KEEP: usize = 3;
/// Changes when the format of the cache changes.
const VERSION: &[u8] = b"FasterStartupAndLoading story 1";

/// After `[`: marks for parts that Script Extender can rewrite while the story compiles, depending on its settings. The
/// source does not show whether it will, so a story with them is never kept.
const REWRITTEN: [&[u8]; 2] = [b"EXTENDER_ONLY]", b"BEGIN_NO_EXTENDER]"];

static COMPILE_AT: AtomicUsize = AtomicUsize::new(0);
static BUILD_ID: OnceLock<[u32; 2]> = OnceLock::new();

/// # Safety
/// `game` must be verified.
pub(crate) unsafe fn install(game: &Game) -> Result<(), patch::Error> {
    let Game { base, build, .. } = *game;
    let (call, compile_fn) = build.story;
    COMPILE_AT.store(base.wrapping_add(compile_fn), Ordering::Relaxed);
    // build: part of the key of the cache, because each build compiles for itself.
    let _ = BUILD_ID.set([build.timestamp, build.image_size]);
    // SAFETY: same signature (caller for the rest).
    unsafe {
        patch::redirect(&[Redirect {
            at: base.wrapping_add(call),
            expected: base.wrapping_add(compile_fn),
            replacement: compile as *const () as usize,
        }])
    }
}

/// Reads the game's `std::wstring`: 8 units inline or a pointer, then length and capacity as `u32`.
///
/// # Safety
/// `string` must point at one.
unsafe fn read_path(string: *const c_void) -> PathBuf {
    // SAFETY: as described above.
    let units = unsafe {
        let length = ptr::read(string.byte_add(0x10).cast::<u32>());
        let capacity = ptr::read(string.byte_add(0x14).cast::<u32>());
        let start = if capacity > 7 {
            ptr::read(string.cast::<*const u16>())
        } else {
            string.cast()
        };
        slice::from_raw_parts(start, length as usize)
    };
    OsString::from_wide(units).into()
}

/// Link time and size of the loaded Osiris.dll.
fn osiris_build() -> Option<[u32; 2]> {
    let name: Vec<u16> = "Osiris.dll\0".encode_utf16().collect();
    // SAFETY: a loaded module starts with its headers, and the game never unloads this one.
    unsafe {
        let base = GetModuleHandleW(name.as_ptr()).cast_const();
        if base.is_null() {
            return None;
        }
        let dos = ptr::read(base.cast::<IMAGE_DOS_HEADER>());
        let headers = base.byte_add(usize::try_from(dos.e_lfanew).ok()?);
        let headers = ptr::read_unaligned(headers.cast::<IMAGE_NT_HEADERS64>());
        // build: of the compiler, not of the game. What another compiler made is not reused.
        Some([headers.FileHeader.TimeDateStamp, headers.OptionalHeader.SizeOfImage])
    }
}

/// Identifies the game, the compiler and its input.
fn key(source: &Path, compiler: [u32; 2]) -> io::Result<blake3::Hash> {
    let source = fs::read(source)?;
    if source
        .split(|&byte| byte == b'[')
        .any(|part| REWRITTEN.iter().any(|mark| part.starts_with(mark)))
    {
        return Err(io::Error::other("Script Extender may rewrite it"));
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(VERSION);
    let build = BUILD_ID.get().copied().unwrap_or([0, 0]);
    for part in build.into_iter().chain(compiler) {
        hasher.update(&part.to_le_bytes());
    }
    hasher.update_rayon(&source);
    Ok(hasher.finalize())
}

fn output(source: &Path) -> PathBuf {
    let mut path = source.as_os_str().to_owned();
    path.push(".osi");
    path.into()
}

/// Hashes a story together with the key, so a story of other mods never has the right hash.
fn seal(key: &blake3::Hash, story: &[u8]) -> blake3::Hash {
    blake3::Hasher::new_keyed(key.as_bytes()).update_rayon(story).finalize()
}

/// Puts a kept story where the game expects it, unless it is there from the last load. False if there is none, or it is damaged.
fn restore(folder: &Path, key: &blake3::Hash, target: &Path) -> io::Result<bool> {
    let path = folder.join(format!("{key}.osi"));
    let kept = match fs::read(&path) {
        Ok(kept) => kept,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    // The last 32 bytes are the hash of the rest.
    let Some((story, hash)) = kept.split_last_chunk::<32>() else {
        return Ok(false);
    };
    if seal(key, story) != *hash {
        return Ok(false);
    }
    // Marks it as recently used.
    let _ = fs::File::options()
        .write(true)
        .open(&path)
        .and_then(|file| file.set_modified(SystemTime::now()));
    if !fs::read(target).is_ok_and(|there| there == story) {
        fs::write(target, story)?;
    }
    Ok(true)
}

fn keep(folder: &Path, key: &blake3::Hash, compiled: &Path) -> io::Result<()> {
    let mut story = fs::read(compiled)?;
    if !story.starts_with(b"\0Osiris save file") {
        return Err(io::Error::other("not a compiled story"));
    }
    let hash = seal(key, &story);
    story.extend_from_slice(hash.as_bytes());
    let partial = folder.join("partial");
    fs::write(&partial, story)?;
    fs::rename(partial, folder.join(format!("{key}.osi")))?;
    let mut kept: Vec<_> = fs::read_dir(folder)?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let ours = Path::new(&entry.file_name()).extension()? == "osi";
            ours.then_some((entry.metadata().ok()?.modified().ok()?, entry.path()))
        })
        .collect();
    kept.sort_unstable_by(|a, b| b.cmp(a));
    for (_, path) in kept.into_iter().skip(KEEP) {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

/// Lets one game at a time into the cache, until the result is dropped. All games compile to the same file.
fn lock(folder: &Path) -> io::Result<fs::File> {
    fs::create_dir_all(folder)?;
    let file = fs::File::create(folder.join("lock"))?;
    file.lock()?;
    Ok(file)
}

/// Runs `original` only if there is no kept story for this source. Returns whether there is a compiled story.
fn cached(folder: &Path, source: &Path, compiler: [u32; 2], original: impl FnOnce() -> u8) -> u8 {
    let started = Instant::now();
    let _lock = match lock(folder) {
        Ok(lock) => lock,
        Err(error) => {
            crate::log::line(format_args!("story: cannot lock the kept ones: {error}"));
            return original();
        }
    };
    let target = output(source);
    let before = match key(source, compiler) {
        Ok(key) => key,
        Err(error) => {
            crate::log::line(format_args!("story: compiled, not kept: {error}"));
            return original();
        }
    };
    match restore(folder, &before, &target) {
        Ok(true) => {
            crate::log::line(format_args!("story: reused in {} ms", started.elapsed().as_millis()));
            return 1;
        }
        Ok(false) => {}
        Err(error) => crate::log::line(format_args!("story: cannot use the kept one: {error}")),
    }
    let old = modified(&target);
    let result = original();
    // Keep it only if the compiler wrote a new file, and nothing edited the source while it ran.
    if result == 0 || modified(&target) == old || key(source, compiler).ok() != Some(before) {
        crate::log::line(format_args!("story: compiled, not kept"));
        return result;
    }
    let kept = keep(folder, &before, &target);
    crate::log::line(format_args!(
        "story: compiled in {} ms, kept: {kept:?}",
        started.elapsed().as_millis()
    ));
    result
}

/// Whether the path goes through the `Temp` folder of the user's game data.
fn in_game_temp(path: &Path) -> bool {
    let parts: Vec<_> = path.components().map(Component::as_os_str).collect();
    parts.windows(2).any(|pair| *pair == ["Baldur's Gate 3", "Temp"])
}

unsafe extern "system" fn compile(story: *const c_void, source: *const c_void, log: *const c_void) -> u8 {
    let function = COMPILE_AT.load(Ordering::Relaxed);
    // SAFETY: the unmodified function of the supported build, with the game's arguments.
    let original = || unsafe { function!(function => Compile)(story, source, log) };
    // SAFETY: the first argument is a story, the second a string.
    let (osiris, source) = unsafe { (ptr::read(story.byte_add(OSIRIS).cast::<usize>()), read_path(source)) };
    // The same function also builds stories for mod authors. There the result stays in use, so leave it alone.
    let for_loading = in_game_temp(&source);
    match (osiris, for_loading, osiris_build(), env::var_os("LOCALAPPDATA")) {
        (1.., true, Some(compiler), Some(root)) => cached(
            &Path::new(&root).join("FasterStartupAndLoading"),
            &source,
            compiler,
            original,
        ),
        _ => original(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, process, thread, time::Duration};

    #[test]
    fn compiles_once_per_source() {
        let root = env::temp_dir().join(format!("faster-startup-and-loading-story-{}", process::id()));
        let (folder, source) = (root.join("cache"), root.join("story.div"));
        fs::create_dir_all(&root).unwrap();
        let runs = Cell::new(0);
        let story = |text: &str| [b"\0Osiris save file ", text.as_bytes()].concat();
        let load = |text: &str, compiler: u32, writes: bool, edits: bool| {
            fs::write(&source, text).unwrap();
            let before = runs.get();
            let result = cached(&folder, &source, [compiler, 0], || {
                runs.set(runs.get() + 1);
                thread::sleep(Duration::from_millis(20));
                if edits {
                    fs::write(&source, format!("{text} edited")).unwrap();
                }
                if writes {
                    fs::write(output(&source), story(text)).unwrap();
                }
                writes.into()
            });
            assert_eq!(result, u8::from(writes), "the game needs the result");
            if writes {
                assert_eq!(fs::read(output(&source)).unwrap(), story(text));
            }
            runs.get() > before
        };
        assert!(load("a", 1, true, false));
        assert!(!load("a", 1, true, false), "reused");
        assert!(load("b", 1, true, false), "other source");
        assert!(!load("a", 1, true, false), "and back");
        assert!(load("a", 2, true, false), "other compiler");
        assert!(load("fails", 1, false, false));
        assert!(load("fails", 1, false, false), "a failed compile is not kept");
        assert!(load("edited", 1, true, true));
        assert!(load("edited", 1, true, true), "an edited source is not kept");
        for text in ["/* [EXTENDER_ONLY] a */", "// [BEGIN_NO_EXTENDER]"] {
            assert!(load(text, 1, true, false));
            assert!(load(text, 1, true, false), "a source for Script Extender is not kept");
        }
        for text in ["c", "d", "e"] {
            assert!(load(text, 1, true, false));
        }
        assert_eq!(fs::read_dir(&folder).unwrap().count(), KEEP + 1, "and the lock");
        let [d, e] = ["d", "e"].map(|text| {
            fs::write(&source, text).unwrap();
            folder.join(format!("{}.osi", key(&source, [1, 0]).unwrap()))
        });
        fs::copy(d, e).unwrap();
        assert!(load("e", 1, true, false), "a story of other mods is not used");
        assert!(!load("e", 1, true, false));
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.ends_with("lock") {
                continue;
            }
            let mut bytes = fs::read(&path).unwrap();
            bytes[3] ^= 1;
            fs::write(path, bytes).unwrap();
        }
        assert!(load("e", 1, true, false), "a damaged file is not used");
        assert!(!load("e", 1, true, false));
        fs::remove_dir_all(root).unwrap();
    }

    /// No `Osiris.dll` is loaded here, so nothing could tell which compiler made a kept story.
    #[test]
    fn an_unknown_compiler_always_compiles() {
        unsafe extern "system" fn game(story: *const c_void, source: *const c_void, log: *const c_void) -> u8 {
            // SAFETY: the test's own string.
            assert!(in_game_temp(&unsafe { read_path(source) }));
            u8::from(!story.is_null() && log == ptr::without_provenance(9))
        }
        COMPILE_AT.store(game as *const () as usize, Ordering::Relaxed);
        let path: Vec<u16> = r"C:\Baldur's Gate 3\Temp\story.div".encode_utf16().collect();
        let source = (path.as_ptr(), 0_usize, [u32::try_from(path.len()).unwrap(), 63]);
        let story = [0_usize, 0, 1];
        // SAFETY: laid out like the game's objects.
        let result = unsafe {
            compile(
                (&raw const story).cast(),
                (&raw const source).cast(),
                ptr::without_provenance(9),
            )
        };
        assert_eq!(result, 1);
    }

    #[test]
    fn reads_game_strings() {
        let long: Vec<u16> = r"C:\Temp\Story\s.div".encode_utf16().collect();
        let string = (long.as_ptr(), 0_usize, [u32::try_from(long.len()).unwrap(), 23]);
        assert_eq!(core::mem::offset_of!((*const u16, usize, [u32; 2]), 2), 0x10);
        // SAFETY: built as the game lays them out.
        let path = unsafe { read_path((&raw const string).cast()) };
        assert_eq!(path, Path::new(r"C:\Temp\Story\s.div"));
        let string = [u32::from_le_bytes(*b"a\0b\0"), 0, 0, 0, 2, 7];
        // SAFETY: as above.
        let path = unsafe { read_path(string.as_ptr().cast()) };
        assert_eq!(path, Path::new("ab"));
    }
}
