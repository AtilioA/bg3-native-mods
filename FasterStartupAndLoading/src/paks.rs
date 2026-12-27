//! The game maps and unmaps a view for every file it reads from a pak, and for some paks also opens and closes the pak
//! itself each time. This keeps one view of the whole pak, and the files it opened, instead.
//!
//! Windows lets nobody delete or replace a pak that is open. The game does that when the player updates or removes a mod
//! in its own mod manager, after it has closed the pak. So then this lets go of the pak as well.

use core::{ffi::c_void, mem, ptr, slice};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        LazyLock, PoisonError, RwLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, GENERIC_READ, GetLastError, HANDLE, INVALID_HANDLE_VALUE, SetLastError, TRUE},
        Security::SECURITY_ATTRIBUTES,
        Storage::FileSystem::{
            CopyFileW, CreateFileW, DeleteFileW, FILE_ATTRIBUTE_NORMAL, FILE_BEGIN, FILE_FLAG_RANDOM_ACCESS,
            FILE_FLAG_SEQUENTIAL_SCAN, FILE_GENERIC_READ, FILE_SHARE_READ, GetFileSizeEx, MoveFileExW, OPEN_EXISTING,
            SetFilePointerEx,
        },
        System::Memory::{
            CreateFileMappingW, FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
            PAGE_READONLY, UnmapViewOfFile, VirtualQuery,
        },
    },
    core::BOOL,
};

use crate::{
    game::Build,
    image::{self, Import},
};

/// What the game opens a pak with: path, share mode and flags.
type Key = (Box<[u16]>, u32, u32);

/// A pak the game opened for reading. Our handle stays open, and one user at a time gets it.
struct File {
    /// Its place in `State::idle`.
    key: Key,
    /// Its file mapping, if the game made one. It stays open as well.
    mapping: Option<usize>,
    used: bool,
}

/// The game calls into this for every file and every handle it closes, so nothing here may take longer with more paks.
#[derive(Default)]
struct State {
    /// By handle.
    files: HashMap<usize, File>,
    /// Paths of `files`.
    paths: HashSet<Box<[u16]>>,
    /// Handles nobody is using.
    idle: HashMap<Key, Vec<usize>>,
    /// The mappings of `files`.
    kept: HashMap<usize, Mapping>,
    /// Start and size of our view of each of `kept`, or `None` if Windows did not give us one.
    mapped: HashMap<usize, Option<(usize, usize)>>,
    /// All of these views, by start.
    views: BTreeMap<usize, View>,
}

struct Mapping {
    /// Of the file. The mapping itself only knows whole pages.
    size: usize,
    /// How often the game has it open.
    users: AtomicUsize,
}

struct View {
    size: usize,
    /// How many parts of it the game has.
    users: AtomicUsize,
}

impl State {
    /// The view the address lies in.
    fn view(&self, at: usize) -> Option<&View> {
        let (&start, view) = self.views.range(..=at).next_back()?;
        (at.wrapping_sub(start) < view.size).then_some(view)
    }

    /// A part of the view of this mapping, or `None` if it does not lie inside or there is no view.
    fn serve(&self, mapping: usize, offset: Option<usize>, length: usize) -> Option<usize> {
        let view = self.mapped.get(&mapping).copied().flatten()?;
        let address = part(view, offset?, length)?;
        self.view(address)?.users.fetch_add(1, Ordering::Relaxed);
        Some(address)
    }

    /// Takes out what is kept of a pak, unless the game still uses it: views, and handles of mappings and files.
    fn take(&mut self, path: &[u16]) -> Option<(Vec<usize>, Vec<usize>)> {
        let same = |other: &[u16]| normal(other).eq(normal(path));
        let ours = self.files.iter().filter(|(_, file)| same(&file.key.0));
        let (mut files, mut mappings, mut views) = (Vec::new(), Vec::new(), Vec::new());
        for (&handle, file) in ours {
            if file.used {
                return None;
            }
            files.push(handle);
            let Some(mapping) = file.mapping else {
                continue;
            };
            let view = self.mapped.get(&mapping).copied().flatten().map(|(start, _)| start);
            let used = |users: &AtomicUsize| users.load(Ordering::Relaxed) != 0;
            if self.kept.get(&mapping).is_some_and(|mapping| used(&mapping.users))
                || view
                    .and_then(|start| self.views.get(&start))
                    .is_some_and(|view| used(&view.users))
            {
                return None;
            }
            mappings.push(mapping);
            views.extend(view);
        }
        self.files.retain(|handle, _| !files.contains(handle));
        self.paths.retain(|other| !same(other));
        self.idle.retain(|key, _| !same(&key.0));
        self.kept.retain(|mapping, _| !mappings.contains(mapping));
        self.mapped.retain(|mapping, _| !mappings.contains(mapping));
        self.views.retain(|start, _| !views.contains(start));
        mappings.extend(files);
        Some((views, mappings))
    }
}

static STATE: LazyLock<RwLock<State>> = LazyLock::new(RwLock::default);
static SERVED: AtomicU64 = AtomicU64::new(0);

/// # Safety
/// As [`image::replace`].
pub(crate) unsafe fn install(base: usize, build: &Build) -> bool {
    // Unmap and close first: they change nothing until a view is kept.
    // SAFETY: same signatures (caller for the rest).
    unsafe {
        image::replace(base, build, Import::UnmapViewOfFile, unmap as *const () as usize)
            && image::replace(base, build, Import::CloseHandle, close as *const () as usize)
            && image::replace(base, build, Import::MapViewOfFile, map as *const () as usize)
            && image::replace(
                base,
                build,
                Import::CreateFileMappingW,
                create_mapping as *const () as usize,
            )
            && image::replace(base, build, Import::DeleteFileW, delete as *const () as usize)
            && image::replace(base, build, Import::MoveFileExW, rename as *const () as usize)
            && image::replace(base, build, Import::CopyFileW, copy as *const () as usize)
            && image::replace(base, build, Import::CreateFileW, create as *const () as usize)
    }
}

/// Whether the game opened this handle for a pak.
pub(crate) fn is_pak(handle: usize) -> bool {
    let state = STATE.read().unwrap_or_else(PoisonError::into_inner);
    state.files.contains_key(&handle)
}

/// Whether this pak stays open. Then only the game itself can delete, replace or rename it, see `forget`.
pub(crate) fn keeps_open(path: &[u16]) -> bool {
    let state = STATE.read().unwrap_or_else(PoisonError::into_inner);
    state.paths.contains(path)
}

pub(crate) fn path(handle: usize) -> Option<String> {
    let state = STATE.read().unwrap_or_else(PoisonError::into_inner);
    String::from_utf16(&state.files.get(&handle)?.key.0).ok()
}

/// The path in one form: lower case, only backslashes, without `\\?\`.
pub(crate) fn normal(path: &[u16]) -> impl Iterator<Item = u16> {
    const LONG: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    path.strip_prefix(&LONG)
        .unwrap_or(path)
        .iter()
        .map(|&c| match u8::try_from(c) {
            Ok(b'/') => b'\\'.into(),
            Ok(c) => c.to_ascii_lowercase().into(),
            Err(_) => c,
        })
}

/// Closes a pak that the game itself has closed, because the game is about to change the file.
///
/// # Safety
/// `path` must be null or a null-terminated string.
unsafe fn let_go(path: *const u16) {
    // SAFETY: null-terminated (caller).
    let Some(name) = (unsafe { pak_path(path) }) else {
        return;
    };
    let mut state = STATE.write().unwrap_or_else(PoisonError::into_inner);
    let taken = state.take(name);
    // Still locked: Windows may give the same handles and addresses to the next user right after this.
    if let Some((views, handles)) = &taken {
        for &view in views {
            let view = MEMORY_MAPPED_VIEW_ADDRESS {
                Value: view as *mut c_void,
            };
            // SAFETY: our own view, and the game uses no part of it.
            unsafe { UnmapViewOfFile(view) };
        }
        for &handle in handles {
            // SAFETY: our own handle, which the game has closed.
            unsafe { CloseHandle(handle as HANDLE) };
        }
    }
    drop(state);
    match taken {
        None => crate::log(format_args!("keep_paks: the game changes a pak that it still uses")),
        Some((_, handles)) if !handles.is_empty() => {
            crate::log(format_args!("keep_paks: let go of a pak that the game changes"));
        }
        Some(_) => {}
    }
}

/// Runs a call that changes these files.
///
/// # Safety
/// Each must be null or a null-terminated string.
unsafe fn change<const N: usize>(paths: [*const u16; N], call: impl FnOnce() -> BOOL) -> BOOL {
    for path in paths {
        // SAFETY: null-terminated (caller).
        unsafe { let_go(path) };
    }
    let result = call();
    // SAFETY: only the error code of the call, which must survive our bookkeeping.
    let error = unsafe { GetLastError() };
    for path in paths {
        // SAFETY: null-terminated (caller).
        if let Some(name) = unsafe { text(path) } {
            crate::files::forget(name);
        }
    }
    // SAFETY: as above.
    unsafe { SetLastError(error) };
    result
}

unsafe extern "system" fn delete(path: *const u16) -> BOOL {
    // SAFETY: the original call.
    unsafe { change([path], || DeleteFileW(path)) }
}

unsafe extern "system" fn rename(from: *const u16, to: *const u16, flags: u32) -> BOOL {
    // SAFETY: the original call.
    unsafe { change([from, to], || MoveFileExW(from, to, flags)) }
}

unsafe extern "system" fn copy(from: *const u16, to: *const u16, keep: BOOL) -> BOOL {
    // SAFETY: the original call. It only reads the first file.
    unsafe { change([to], || CopyFileW(from, to, keep)) }
}

/// The path without its null.
///
/// # Safety
/// `path` must be null or a null-terminated string that outlives the result.
unsafe fn text<'a>(path: *const u16) -> Option<&'a [u16]> {
    if path.is_null() {
        return None;
    }
    // SAFETY: null-terminated (caller).
    unsafe {
        let length = (0..0x8000_usize).find(|&index| *path.add(index) == 0)?;
        Some(slice::from_raw_parts(path, length))
    }
}

/// The path without its null, if it is a pak.
///
/// # Safety
/// `path` must be null or a null-terminated string that outlives the result.
unsafe fn pak_path<'a>(path: *const u16) -> Option<&'a [u16]> {
    // SAFETY: null-terminated (caller).
    let path = unsafe { text(path)? };
    let end = path.get(path.len().checked_sub(4)?..)?;
    let pak = end
        .iter()
        .zip(b".pak")
        .all(|(&c, &wanted)| u8::try_from(c).is_ok_and(|c| c.eq_ignore_ascii_case(&wanted)));
    pak.then_some(path)
}

/// Whether the path means the same file whatever the current folder is.
fn absolute(path: &[u16]) -> bool {
    let is = |at: usize, c: u8| path.get(at) == Some(&c.into());
    (is(0, b'\\') && is(1, b'\\')) || (is(1, b':') && (is(2, b'\\') || is(2, b'/')))
}

unsafe extern "system" fn create(
    path: *const u16,
    access: u32,
    share: u32,
    security: *const SECURITY_ATTRIBUTES,
    disposition: u32,
    flags: u32,
    template: HANDLE,
) -> HANDLE {
    // SAFETY: the original call.
    let open = || unsafe { CreateFileW(path, access, share, security, disposition, flags, template) };
    // With any other share mode, someone could change or replace the pak, or it must not stay open.
    let plain = access == GENERIC_READ
        && share == FILE_SHARE_READ
        && security.is_null()
        && disposition == OPEN_EXISTING
        && flags & !(FILE_ATTRIBUTE_NORMAL | FILE_FLAG_SEQUENTIAL_SCAN | FILE_FLAG_RANDOM_ACCESS) == 0
        && template.is_null();
    // SAFETY: the game passes a null-terminated path, as Windows requires.
    let Some(name) = (unsafe { pak_path(path) }).filter(|name| plain && absolute(name)) else {
        // To write to it, or to delete it once it is closed.
        if access & !(GENERIC_READ | FILE_GENERIC_READ) != 0 || disposition != OPEN_EXISTING {
            // SAFETY: as above.
            unsafe { let_go(path) };
        }
        return open();
    };
    let key = (name.into(), share, flags);
    let mut state = STATE.write().unwrap_or_else(PoisonError::into_inner);
    if let Some(handle) = state.idle.get_mut(&key).and_then(Vec::pop) {
        // SAFETY: our own open file, which nobody else is using.
        if unsafe { SetFilePointerEx(handle as HANDLE, 0, ptr::null_mut(), FILE_BEGIN) } != 0 {
            if let Some(file) = state.files.get_mut(&handle) {
                file.used = true;
            }
            return handle as HANDLE;
        }
        // Stays open, but is never used again.
    }
    drop(state);
    let handle = open();
    if handle != INVALID_HANDLE_VALUE {
        let file = File {
            key,
            mapping: None,
            used: true,
        };
        let mut state = STATE.write().unwrap_or_else(PoisonError::into_inner);
        state.paths.insert(name.into());
        state.files.insert(handle as usize, file);
    }
    handle
}

unsafe extern "system" fn create_mapping(
    file: HANDLE,
    security: *const SECURITY_ATTRIBUTES,
    protection: u32,
    high: u32,
    low: u32,
    name: *const u16,
) -> HANDLE {
    // SAFETY: the original call.
    let make = || unsafe { CreateFileMappingW(file, security, protection, high, low, name) };
    if !security.is_null() || protection != PAGE_READONLY || high != 0 || low != 0 || !name.is_null() {
        return make();
    }
    let mut state = STATE.write().unwrap_or_else(PoisonError::into_inner);
    let Some(kept) = state.files.get_mut(&(file as usize)) else {
        drop(state);
        return make();
    };
    if let Some(mapping) = kept.mapping {
        if let Some(mapping) = state.kept.get(&mapping) {
            mapping.users.fetch_add(1, Ordering::Relaxed);
        }
        return mapping as HANDLE;
    }
    let mapping = make();
    let mut size = 0;
    // SAFETY: a file that the game has open.
    let known = unsafe { GetFileSizeEx(file, &raw mut size) } != 0;
    if let (false, true, Ok(size)) = (mapping.is_null(), known, size.try_into()) {
        kept.mapping = Some(mapping as usize);
        let users = AtomicUsize::new(1);
        state.kept.insert(mapping as usize, Mapping { size, users });
    }
    mapping
}

/// A view of the whole file, which has that size.
///
/// # Safety
/// `handle` must be a readable file mapping.
unsafe fn map_pak(handle: HANDLE, size: usize) -> Option<(usize, usize)> {
    // SAFETY: a file mapping (caller); the buffers have the sizes given.
    unsafe {
        let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 0);
        if view.Value.is_null() {
            return None;
        }
        let mut region = MEMORY_BASIC_INFORMATION::default();
        let known = VirtualQuery(view.Value, &raw mut region, mem::size_of_val(&region));
        if known != 0 {
            return Some((view.Value as usize, region.RegionSize.min(size)));
        }
        UnmapViewOfFile(view);
        None
    }
}

/// The address of a part of a view, if it lies inside.
fn part((start, size): (usize, usize), offset: usize, length: usize) -> Option<usize> {
    let end = offset.checked_add(length)?;
    (length != 0 && end <= size).then(|| start.checked_add(offset))?
}

unsafe extern "system" fn map(handle: HANDLE, access: u32, high: u32, low: u32, length: usize) -> *mut c_void {
    let key = handle as usize;
    let offset = (u64::from(high) << 32 | u64::from(low)).try_into().ok();
    let state = STATE.read().unwrap_or_else(PoisonError::into_inner);
    let kept = access == FILE_MAP_READ && state.kept.contains_key(&key);
    let known = state.mapped.contains_key(&key);
    let mut served = if kept { state.serve(key, offset, length) } else { None };
    drop(state);
    if kept && !known {
        let mut state = STATE.write().unwrap_or_else(PoisonError::into_inner);
        let size = state.kept.get(&key).map(|mapping| mapping.size);
        if let (false, Some(size)) = (state.mapped.contains_key(&key), size) {
            // SAFETY: the game asks to map this handle for reading.
            let view = unsafe { map_pak(handle, size) };
            state.mapped.insert(key, view);
            if let Some((start, size)) = view {
                let users = AtomicUsize::new(0);
                state.views.insert(start, View { size, users });
            }
        }
        served = state.serve(key, offset, length);
    }
    if let Some(address) = served {
        let served = SERVED.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        if served.is_power_of_two() && served >= 1024 {
            crate::log(format_args!("keep_paks: {served} views served"));
        }
        return address as *mut c_void;
    }
    // SAFETY: the original call.
    unsafe { MapViewOfFile(handle, access, high, low, length) }.Value
}

/// One user less.
fn fewer(users: &AtomicUsize) {
    if users.load(Ordering::Relaxed) != 0 {
        users.fetch_sub(1, Ordering::Relaxed);
    }
}

unsafe extern "system" fn unmap(address: *const c_void) -> BOOL {
    let state = STATE.read().unwrap_or_else(PoisonError::into_inner);
    if let Some(view) = state.view(address as usize) {
        fewer(&view.users);
        return TRUE;
    }
    drop(state);
    // SAFETY: the original call.
    unsafe {
        UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
            Value: address.cast_mut(),
        })
    }
}

unsafe extern "system" fn close(handle: HANDLE) -> BOOL {
    let key = handle as usize;
    let state = STATE.read().unwrap_or_else(PoisonError::into_inner);
    if let Some(mapping) = state.kept.get(&key) {
        fewer(&mapping.users);
        return TRUE;
    }
    let ours = state.files.contains_key(&key);
    drop(state);
    if ours {
        let mut state = STATE.write().unwrap_or_else(PoisonError::into_inner);
        let state = &mut *state;
        // Closed twice, it must not be given to two users.
        if let Some(file) = state.files.get_mut(&key).filter(|file| file.used) {
            file.used = false;
            match state.idle.get_mut(&file.key) {
                Some(idle) => idle.push(key),
                None => drop(state.idle.insert(file.key.clone(), vec![key])),
            }
        }
        return TRUE;
    }
    // SAFETY: the original call.
    unsafe { CloseHandle(handle) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs, os::windows::ffi::OsStrExt, path::Path, process, thread};
    use windows_sys::Win32::Storage::FileSystem::ReadFile;

    fn open(path: &Path) -> HANDLE {
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let share = FILE_SHARE_READ;
        // SAFETY: a null-terminated path.
        unsafe {
            create(
                path.as_ptr(),
                GENERIC_READ,
                share,
                ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        }
    }

    fn first_bytes(file: HANDLE) -> [u8; 4] {
        let (mut bytes, mut read) = ([0; 4], 0);
        // SAFETY: an open file and a buffer of the size given.
        let done = unsafe { ReadFile(file, bytes.as_mut_ptr(), 4, &raw mut read, ptr::null_mut()) };
        assert_ne!(done, 0);
        assert_eq!(read, 4);
        bytes
    }

    #[test]
    fn reopens_a_pak_without_windows() {
        let root = env::temp_dir().join(format!("load-speedup-files-{}", process::id()));
        fs::create_dir_all(&root).unwrap();
        let (pak, other) = (root.join("x.pak"), root.join("x.txt"));
        fs::write(&pak, "abcdefgh").unwrap();
        fs::write(&other, "12345678").unwrap();
        let (a, b) = (open(&pak), open(&pak));
        assert_ne!(a, b, "two users never share a position");
        assert_eq!((first_bytes(a), first_bytes(b)), (*b"abcd", *b"abcd"));
        assert_eq!(first_bytes(a), *b"efgh");
        let plain = |file| {
            // SAFETY: an open file.
            unsafe { create_mapping(file, ptr::null(), PAGE_READONLY, 0, 0, ptr::null()) }
        };
        let mapping = plain(a);
        assert!(!mapping.is_null());
        // SAFETY: open handles, each closed as often as the game would.
        unsafe {
            assert_eq!((close(mapping), close(a), close(a)), (TRUE, TRUE, TRUE));
            let (one, two) = (open(&pak), open(&pak));
            assert_ne!(one, two, "closed twice, given to one user");
            assert_eq!((close(two), close(one)), (TRUE, TRUE));
            let again = open(&pak);
            assert_eq!(again, a, "reused");
            assert_eq!(first_bytes(again), *b"abcd", "from the start");
            assert_eq!(plain(again), mapping);
            assert_eq!((close(again), close(b)), (TRUE, TRUE));
        }
        let text = open(&other);
        assert_eq!(first_bytes(text), *b"1234");
        // SAFETY: an open handle.
        assert_eq!(unsafe { close(text) }, TRUE);
        fs::remove_file(&other).unwrap();
        assert_eq!(open(&root.join("none.pak")), INVALID_HANDLE_VALUE);
        let kept = |state: &State| {
            state
                .files
                .values()
                .filter(|file| file.key.0.ends_with(&[u16::from(b'k')]))
                .count()
        };
        assert!(kept(&STATE.read().unwrap()) >= 2);
    }

    #[test]
    fn keeps_only_absolute_paths() {
        let absolute = |path: &str| absolute(&path.encode_utf16().collect::<Vec<_>>());
        assert!([r"C:\x.pak", "C:/x.pak", r"\\?\C:\x.pak"].into_iter().all(absolute));
        assert!(
            !["x.pak", r"C:x.pak", r"\x.pak", r"Data\x.pak"]
                .into_iter()
                .any(absolute)
        );
    }

    #[test]
    fn finds_the_view_of_an_address() {
        let state = State {
            views: [(100, 10), (110, 5), (200, 1)]
                .map(|(start, size)| {
                    (
                        start,
                        View {
                            size,
                            users: AtomicUsize::new(0),
                        },
                    )
                })
                .into(),
            ..State::default()
        };
        let inside: Vec<usize> = (0..300).filter(|&at| state.view(at).is_some()).collect();
        assert_eq!(inside, (100..115).chain([200]).collect::<Vec<_>>());
    }

    #[test]
    fn keeps_paks_and_nothing_else() {
        let data: Vec<u8> = (0..300_000_u32).map(|i| (i / 7).to_le_bytes()[0]).collect();
        let root = env::temp_dir().join(format!("load-speedup-paks-{}", process::id()));
        fs::create_dir_all(&root).unwrap();
        for (name, kept) in [("a.PAK", true), ("b.lsv", false)] {
            let path = root.join(name);
            fs::write(&path, &data).unwrap();
            let file = open(&path);
            // SAFETY: a mapping of our own file; every slice lies inside it.
            unsafe {
                let handle = create_mapping(file, ptr::null(), PAGE_READONLY, 0, 0, ptr::null());
                assert!(!handle.is_null());
                let mapping = handle as usize;
                let read = |offset: usize, length: usize| {
                    let view = map(
                        mapping as HANDLE,
                        FILE_MAP_READ,
                        0,
                        u32::try_from(offset).unwrap(),
                        length,
                    );
                    assert!(!view.is_null());
                    assert_eq!(
                        slice::from_raw_parts(view.cast::<u8>(), length),
                        &data[offset..offset + length]
                    );
                    view as usize
                };
                thread::scope(|scope| {
                    for _ in 0..8 {
                        scope.spawn(move || {
                            for i in 0..200 {
                                let view = read(i % 5 * 0x1_0000, 100 + i);
                                assert_eq!(unmap(view as *const c_void), TRUE);
                            }
                        });
                    }
                });
                let first = read(0, 10);
                if kept {
                    assert_eq!(read(0x1_0000, 10), first + 0x1_0000);
                }
                for length in [data.len() - 0x1_0000 + 1, 1 << 30] {
                    let view = map(handle, FILE_MAP_READ, 0, 0x1_0000, length);
                    assert!(view.is_null(), "past the end fails as before");
                }
                assert_eq!((close(handle), close(file)), (TRUE, TRUE));
                let state = STATE.read().unwrap();
                assert_eq!(state.mapped.contains_key(&mapping), kept);
                assert_eq!(state.view(first).is_some(), kept);
            }
        }
    }

    /// As the game's mod manager: the pak is closed, but this still has it open.
    #[test]
    fn lets_go_of_a_pak_the_game_changes() {
        let root = env::temp_dir().join(format!("load-speedup-change-{}", process::id()));
        fs::create_dir_all(&root).unwrap();
        let wide = |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().chain([0]).collect() };
        let (pak, new, other) = (root.join("Mod.pak"), root.join("new.tmp"), root.join("other.pak"));
        let use_it = |path: &Path| {
            let file = open(path);
            // SAFETY: a mapping of our own file.
            unsafe {
                let mapping = create_mapping(file, ptr::null(), PAGE_READONLY, 0, 0, ptr::null());
                (file, mapping, map(mapping, FILE_MAP_READ, 0, 0, 4))
            }
        };
        let content = |view: *mut c_void| {
            // SAFETY: a view of 4 bytes.
            unsafe { *view.cast::<[u8; 4]>() }
        };
        fs::write(&pak, "old!").unwrap();
        fs::write(&other, "same").unwrap();
        let (kept_file, kept_mapping, kept_view) = use_it(&other);
        // The game may write the same path in another way.
        let same = wide(Path::new(&pak.to_str().unwrap().to_uppercase().replace('\\', "/")));
        // SAFETY: null-terminated paths, and open handles that are closed once.
        unsafe {
            let (file, mapping, view) = use_it(&pak);
            assert_eq!(content(view), *b"old!");
            for user in [Some(view), None] {
                assert_eq!(delete(same.as_ptr()), 0, "still used");
                assert_ne!(GetLastError(), 0, "the error of Windows");
                let done = user.map_or_else(|| close(mapping), |view| unmap(view));
                assert_eq!(done, TRUE);
            }
            assert_eq!(delete(same.as_ptr()), 0, "the file is still open");
            assert_eq!(close(file), TRUE);
            fs::remove_file(&pak).expect_err("kept open");
            assert_eq!(delete(same.as_ptr()), TRUE);
            assert!(!pak.exists());

            fs::write(&pak, "two!").unwrap();
            for (change, expected) in [(0, *b"new0"), (1, *b"new1"), (2, *b"new2")] {
                let (file, mapping, view) = use_it(&pak);
                assert_eq!((unmap(view), close(mapping), close(file)), (TRUE, TRUE, TRUE));
                fs::write(&new, expected).unwrap();
                match change {
                    0 => assert_eq!(rename(wide(&new).as_ptr(), wide(&pak).as_ptr(), 1), TRUE),
                    1 => assert_eq!(copy(wide(&new).as_ptr(), wide(&pak).as_ptr(), 0), TRUE),
                    _ => {
                        let path = wide(&pak);
                        let file = create(path.as_ptr(), 0x4000_0000, 0, ptr::null(), 2, 0, ptr::null_mut());
                        assert_ne!(file, INVALID_HANDLE_VALUE, "open to write");
                        assert_eq!(close(file), TRUE);
                        fs::write(&pak, expected).unwrap();
                    }
                }
                let (file, mapping, view) = use_it(&pak);
                assert_eq!(content(view), expected, "the new file");
                assert_eq!((unmap(view), close(mapping), close(file)), (TRUE, TRUE, TRUE));
            }
            assert_eq!(content(kept_view), *b"same", "other paks stay");
            assert_eq!(
                (unmap(kept_view), close(kept_mapping), close(kept_file)),
                (TRUE, TRUE, TRUE)
            );
        }
        fs::remove_file(&other).expect_err("still kept open");
    }
}
