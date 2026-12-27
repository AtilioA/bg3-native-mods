//! The game maps and unmaps a view for every file it reads from a pak, and for some paks also opens and closes the pak
//! itself each time. This keeps one view of the whole pak, and the files it opened, instead.

use core::{ffi::c_void, mem, ptr, slice};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        LazyLock, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE, TRUE},
        Security::SECURITY_ATTRIBUTES,
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_BEGIN, FILE_FLAG_RANDOM_ACCESS, FILE_FLAG_SEQUENTIAL_SCAN,
            FILE_SHARE_READ, GetFileSizeEx, OPEN_EXISTING, SetFilePointerEx,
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
    /// By handle. Files are never removed.
    files: HashMap<usize, File>,
    /// Paths of `files`.
    paths: HashSet<Box<[u16]>>,
    /// Handles nobody is using.
    idle: HashMap<Key, Vec<usize>>,
    /// The mappings of `files`, and the sizes of the files. A mapping itself only knows whole pages.
    kept: HashMap<usize, usize>,
    /// Start and size of our view of each of `kept`, or `None` if Windows did not give us one.
    mapped: HashMap<usize, Option<(usize, usize)>>,
    /// Size of all views ever kept, by start. They stay mapped, because the game may still read from them.
    views: BTreeMap<usize, usize>,
}

impl State {
    /// Whether the address lies in a view.
    fn in_view(&self, at: usize) -> bool {
        let before = self.views.range(..=at).next_back();
        before.is_some_and(|(&start, &size)| at.wrapping_sub(start) < size)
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
            && image::replace(base, build, Import::CreateFileW, create as *const () as usize)
    }
}

/// Whether the game opened this handle for a pak.
pub(crate) fn is_pak(handle: usize) -> bool {
    let state = STATE.read().unwrap_or_else(PoisonError::into_inner);
    state.files.contains_key(&handle)
}

/// Whether this pak stays open until the game ends. Nobody can delete, replace or rename it then.
pub(crate) fn keeps_open(path: &[u16]) -> bool {
    let state = STATE.read().unwrap_or_else(PoisonError::into_inner);
    state.paths.contains(path)
}

pub(crate) fn path(handle: usize) -> Option<String> {
    let state = STATE.read().unwrap_or_else(PoisonError::into_inner);
    String::from_utf16(&state.files.get(&handle)?.key.0).ok()
}

/// The path without its null, if it is a pak.
///
/// # Safety
/// `path` must be null or a null-terminated string that outlives the result.
unsafe fn pak_path<'a>(path: *const u16) -> Option<&'a [u16]> {
    if path.is_null() {
        return None;
    }
    // SAFETY: null-terminated (caller).
    let path = unsafe {
        let length = (0..0x8000_usize).find(|&index| *path.add(index) == 0)?;
        slice::from_raw_parts(path, length)
    };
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
        return mapping as HANDLE;
    }
    let mapping = make();
    let mut size = 0;
    // SAFETY: a file that the game has open.
    let known = unsafe { GetFileSizeEx(file, &raw mut size) } != 0;
    if let (false, true, Ok(size)) = (mapping.is_null(), known, size.try_into()) {
        kept.mapping = Some(mapping as usize);
        state.kept.insert(mapping as usize, size);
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
    let state = STATE.read().unwrap_or_else(PoisonError::into_inner);
    let find = |state: &State| state.mapped.get(&key).copied();
    let (kept, known) = (state.kept.get(&key).copied(), find(&state));
    drop(state);
    if let (FILE_MAP_READ, Some(size)) = (access, kept) {
        let view = known.unwrap_or_else(|| {
            let mut state = STATE.write().unwrap_or_else(PoisonError::into_inner);
            find(&state).unwrap_or_else(|| {
                // SAFETY: the game asks to map this handle for reading.
                let view = unsafe { map_pak(handle, size) };
                state.mapped.insert(key, view);
                state.views.extend(view);
                view
            })
        });
        let offset = (u64::from(high) << 32 | u64::from(low)).try_into().ok();
        if let Some(address) = view.zip(offset).and_then(|(view, offset)| part(view, offset, length)) {
            let served = SERVED.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            if served.is_power_of_two() && served >= 1024 {
                crate::log(format_args!("keep_paks: {served} views served"));
            }
            return address as *mut c_void;
        }
    }
    // SAFETY: the original call.
    unsafe { MapViewOfFile(handle, access, high, low, length) }.Value
}

unsafe extern "system" fn unmap(address: *const c_void) -> BOOL {
    let state = STATE.read().unwrap_or_else(PoisonError::into_inner);
    let kept = state.in_view(address as usize);
    drop(state);
    if kept {
        return TRUE;
    }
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
    if state.kept.contains_key(&key) {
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
            views: BTreeMap::from([(100, 10), (110, 5), (200, 1)]),
            ..State::default()
        };
        let inside: Vec<usize> = (0..300).filter(|&at| state.in_view(at)).collect();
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
                assert_eq!(state.views.len(), 1);
            }
        }
    }
}
