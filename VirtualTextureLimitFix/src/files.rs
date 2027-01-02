//! Adds files that exist only in memory to the file system of the game's virtual textures.
//!
//! The game reads `.gts` and `.gtp` files through a small object with functions to open, read, async-read and close.

use core::{ffi::c_void, ptr};
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::{Game, function, patch};

/// Handle of an open file. For a file in memory, the address of its [`Virtual`].
type Handle = *const c_void;
type Open = unsafe extern "system" fn(system: usize, path: *const u16, handle: *mut Handle) -> bool;
type Read = unsafe extern "system" fn(system: usize, request: *const Request) -> bool;
type AsyncRead = unsafe extern "system" fn(system: usize, request: *mut AsyncRequest) -> bool;
type Close = unsafe extern "system" fn(system: usize, handle: Handle);

#[repr(C)]
struct Request {
    handle: Handle,
    offset: u64,
    size: u32,
    target: *mut u8,
}
const _: () = assert!(size_of::<Request>() == 0x20);

#[repr(C)]
struct AsyncRequest {
    handle: Handle,
    offset: u64,
    size: u32,
    target: *mut u8,
    status: u32,
    operation: *mut u8,
    priority: u32,
}
const _: () = assert!(size_of::<AsyncRequest>() == 0x38);

struct Virtual {
    /// Name without folder.
    name: String,
    contents: Vec<u8>,
}

pub(crate) struct System {
    object: usize,
    open: Open,
    read: Read,
    read_async: AsyncRead,
    close: Close,
}

static SYSTEM: OnceLock<System> = OnceLock::new();
/// The game can read these files until it exits, so they are never freed.
static FILES: Mutex<Vec<&'static Virtual>> = Mutex::new(Vec::new());

fn find(wanted: impl Fn(&Virtual) -> bool) -> Option<&'static Virtual> {
    let files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
    files.iter().copied().find(|file| wanted(file))
}

/// Adds a file that the game can open in any folder.
pub(crate) fn add(name: String, contents: Vec<u8>) {
    let file = Box::leak(Box::new(Virtual { name, contents }));
    FILES.lock().unwrap_or_else(PoisonError::into_inner).push(file);
}

/// # Safety
/// `path` must be null or end with a zero.
unsafe fn name(path: *const u16) -> String {
    let mut units = Vec::new();
    let mut next = path;
    while !next.is_null() {
        // SAFETY: no zero came before this unit.
        let unit = unsafe { next.read_unaligned() };
        if unit == 0 {
            break;
        }
        units.push(unit);
        next = next.wrapping_add(1);
    }
    let path = String::from_utf16_lossy(&units);
    path.rsplit(['/', '\\']).next().unwrap_or_default().to_owned()
}

unsafe extern "system" fn open(system: usize, path: *const u16, handle: *mut Handle) -> bool {
    // SAFETY: the game's own path.
    let name = unsafe { name(path) };
    if let Some(file) = find(|file| file.name.eq_ignore_ascii_case(&name)) {
        // SAFETY: the game expects its handle there.
        unsafe { handle.write_unaligned(ptr::from_ref(file).cast()) };
        return true;
    }
    // SAFETY: the original call.
    SYSTEM
        .get()
        .is_some_and(|game| unsafe { (game.open)(system, path, handle) })
}

unsafe extern "system" fn read(system: usize, request: *const Request) -> bool {
    // SAFETY: the game's own request.
    let wanted = unsafe { request.read_unaligned() };
    let Some(file) = find(|file| ptr::from_ref(file).cast() == wanted.handle) else {
        // SAFETY: the original call.
        return SYSTEM.get().is_some_and(|game| unsafe { (game.read)(system, request) });
    };
    let start = usize::try_from(wanted.offset).ok();
    let rest = start.and_then(|start| file.contents.get(start..));
    let Some(part) = rest.and_then(|rest| rest.get(..wanted.size as usize)) else {
        return false;
    };
    if !part.is_empty() {
        if wanted.target.is_null() {
            return false;
        }
        // SAFETY: the game has room for `size` bytes at `target`.
        unsafe { ptr::copy_nonoverlapping(part.as_ptr(), wanted.target, part.len()) };
    }
    true
}

unsafe extern "system" fn read_async(system: usize, request: *mut AsyncRequest) -> bool {
    // SAFETY: the game's own request.
    let wanted = unsafe { request.read_unaligned() };
    let Some(file) = find(|file| ptr::from_ref(file).cast() == wanted.handle) else {
        // SAFETY: the original call, with unchanged arguments.
        return SYSTEM
            .get()
            .is_some_and(|game| unsafe { (game.read_async)(system, request) });
    };
    let start = usize::try_from(wanted.offset).ok();
    let part = start
        .and_then(|start| file.contents.get(start..))
        .and_then(|rest| rest.get(..wanted.size as usize));
    let copied = match part {
        Some([]) => true,
        Some(part) if !wanted.target.is_null() => {
            // SAFETY: the game has room for `size` bytes at `target`.
            unsafe { ptr::copy_nonoverlapping(part.as_ptr(), wanted.target, part.len()) };
            true
        }
        _ => false,
    };
    if !wanted.operation.is_null() {
        // SAFETY: the game provides a 0x40-byte operation at `operation`.
        unsafe { ptr::write_bytes(wanted.operation, 0, 0x40) };
    }
    let status = if copied { 0_u32 } else { 3_u32 };
    // SAFETY: `request` is the game's writable request; write_unaligned avoids alignment requirements.
    unsafe { (&raw mut (*request).status).write_unaligned(status) };
    true
}

unsafe extern "system" fn close(system: usize, handle: Handle) {
    if find(|file| ptr::from_ref(file).cast() == handle).is_none()
        && let Some(game) = SYSTEM.get()
    {
        // SAFETY: the original call.
        unsafe { (game.close)(system, handle) };
    }
}

/// Opens a file of the game, also inside a `.pak`, and passes `use_file` a function that reads `(offset, size)`.
pub(crate) fn with<T>(
    path: &str,
    use_file: impl FnOnce(&mut dyn FnMut(u64, usize) -> Option<Vec<u8>>) -> T,
) -> Option<T> {
    let game = SYSTEM.get()?;
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let mut handle = ptr::null();
    // SAFETY: the game's function with its own object.
    if !unsafe { (game.open)(game.object, wide.as_ptr(), &raw mut handle) } {
        return None;
    }
    let result = use_file(&mut |offset, size| {
        let mut bytes = vec![0_u8; size];
        let request = Request {
            handle,
            offset,
            size: u32::try_from(size).ok()?,
            target: bytes.as_mut_ptr(),
        };
        // SAFETY: the handle is open, and `bytes` has room for `size` bytes. The call returns after the read.
        (size == 0 || unsafe { (game.read)(game.object, &raw const request) }).then_some(bytes)
    });
    // SAFETY: closes the handle once.
    unsafe { (game.close)(game.object, handle) };
    Some(result)
}

/// An open game file that reads byte ranges until it is dropped.
pub(crate) struct FileHandle {
    handle: Handle,
}

impl FileHandle {
    /// Opens a file of the game, including a file inside a `.pak`.
    pub(crate) fn open(path: &str) -> Option<Self> {
        let game = SYSTEM.get()?;
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut handle = ptr::null();
        // SAFETY: the game's function with its own object.
        if !unsafe { (game.open)(game.object, wide.as_ptr(), &raw mut handle) } {
            return None;
        }
        Some(Self { handle })
    }

    /// Reads `target.len()` bytes at `offset` directly into `target`.
    pub(crate) fn read_into(&mut self, offset: u64, target: &mut [u8]) -> bool {
        let Some(game) = SYSTEM.get() else {
            return false;
        };
        let Ok(size) = u32::try_from(target.len()) else {
            return false;
        };
        let request = Request {
            handle: self.handle,
            offset,
            size,
            target: target.as_mut_ptr(),
        };
        // SAFETY: the handle is open, and `target` has room for `size` bytes. The call returns after the read.
        target.is_empty() || unsafe { (game.read)(game.object, &raw const request) }
    }
}

impl Drop for FileHandle {
    fn drop(&mut self) {
        if let Some(game) = SYSTEM.get() {
            // SAFETY: closes the handle once.
            unsafe { (game.close)(game.object, self.handle) };
        }
    }
}

pub(crate) fn install(game: &Game) -> Result<(), String> {
    let object = game.at("files")?;
    let addresses = [
        game.at("file_read")?,
        game.at("file_read_async")?,
        game.at("file_open")?,
        game.at("file_close")?,
    ];
    // SAFETY: the signatures name these functions. The table that `patches` verifies has the same ones.
    SYSTEM.get_or_init(|| unsafe {
        let [read, read_async, open, close] = addresses;
        System {
            object,
            open: function!(open => Open),
            read: function!(read => Read),
            read_async: function!(read_async => AsyncRead),
            close: function!(close => Close),
        }
    });
    // SAFETY: the signature of `files` names an object of the game. It starts with the address of its table.
    let table = unsafe { (object as *const usize).read_unaligned() };
    let (read, read_async, open, close): (Read, AsyncRead, Open, Close) = (read, read_async, open, close);
    let hooks = [read as usize, read_async as usize, open as usize, close as usize].map(usize::to_ne_bytes);
    let originals = addresses.map(usize::to_ne_bytes);
    let mut edits = Vec::new();
    for ((slot, expected), replacement) in [0, 0x08, 0x18, 0x20].into_iter().zip(&originals).zip(&hooks) {
        edits.push(patch::BytePatch {
            at: table.wrapping_add(slot),
            expected,
            replacement,
        });
    }
    // SAFETY: the game has not created its texture library yet, so no thread uses the table.
    unsafe { patch::apply_bytes(&edits) }.map_err(|error| error.to_string())
}

#[cfg(test)]
#[expect(clippy::arithmetic_side_effects, reason = "a wrong count must fail the test")]
pub(crate) mod fake {
    use super::*;

    /// The game's files: name and contents. The handle is the position, counted from 1.
    static DISK: Mutex<Vec<(&'static str, Vec<u8>)>> = Mutex::new(Vec::new());
    /// How many of them are open.
    static OPEN: Mutex<i32> = Mutex::new(0);
    static ASYNC_CALLS: Mutex<usize> = Mutex::new(0);
    static ASYNC_REQUEST: Mutex<usize> = Mutex::new(0);

    unsafe extern "system" fn game_open(_: usize, path: *const u16, handle: *mut Handle) -> bool {
        // SAFETY: the test's path.
        let name = unsafe { name(path) };
        let position = DISK.lock().unwrap().iter().position(|(file, _)| *file == name);
        if let Some(position) = position {
            *OPEN.lock().unwrap() += 1;
            // SAFETY: the caller's handle.
            unsafe { handle.write(ptr::without_provenance(position + 1)) };
        }
        position.is_some()
    }

    unsafe extern "system" fn game_read(_: usize, request: *const Request) -> bool {
        // SAFETY: the caller's request.
        let request = unsafe { request.read() };
        let disk = DISK.lock().unwrap();
        let start = usize::try_from(request.offset).unwrap();
        let Some(part) = disk[request.handle.addr() - 1]
            .1
            .get(start..start + request.size as usize)
        else {
            return false;
        };
        // SAFETY: the caller has room for `size` bytes.
        unsafe { ptr::copy_nonoverlapping(part.as_ptr(), request.target, part.len()) };
        true
    }

    unsafe extern "system" fn game_read_async(_: usize, request: *mut AsyncRequest) -> bool {
        *ASYNC_CALLS.lock().unwrap() += 1;
        *ASYNC_REQUEST.lock().unwrap() = request.addr();
        true
    }

    unsafe extern "system" fn game_close(_: usize, _: Handle) {
        *OPEN.lock().unwrap() -= 1;
    }

    pub(crate) fn install(disk: Vec<(&'static str, Vec<u8>)>) {
        *DISK.lock().unwrap() = disk;
        let _ = SYSTEM.set(System {
            object: 0,
            open: game_open,
            read: game_read,
            read_async: game_read_async,
            close: game_close,
        });
    }

    pub(crate) fn open_files() -> i32 {
        *OPEN.lock().unwrap()
    }

    /// Reads as the game's texture library does, through the hooks.
    pub(crate) fn library_reads(path: &str, offset: u64, size: usize) -> Option<Vec<u8>> {
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut handle = ptr::null();
        let mut bytes = vec![0; size];
        // SAFETY: valid pointers, and the hooks only pass the system on.
        unsafe {
            if !open(0, wide.as_ptr(), &raw mut handle) {
                return None;
            }
            let request = Request {
                handle,
                offset,
                size: u32::try_from(size).unwrap(),
                target: bytes.as_mut_ptr(),
            };
            let done = read(0, &raw const request);
            close(0, handle);
            done.then_some(bytes)
        }
    }

    /// Runs the async read hook on `path`, returning bytes, status and whether the operation was zeroed.
    pub(crate) fn library_async_read(path: &str, offset: u64, size: usize) -> Option<(Vec<u8>, u32, bool)> {
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut handle = ptr::null();
        let mut bytes = vec![0; size];
        let mut operation = [1_u8; 0x40];
        // SAFETY: valid pointers, and the hooks only pass the system on.
        unsafe {
            if !open(0, wide.as_ptr(), &raw mut handle) {
                return None;
            }
            let mut request = AsyncRequest {
                handle,
                offset,
                size: u32::try_from(size).unwrap(),
                target: bytes.as_mut_ptr(),
                status: 1,
                operation: operation.as_mut_ptr(),
                priority: 0,
            };
            let done = read_async(0, &raw mut request);
            close(0, handle);
            done.then_some((bytes, request.status, operation.iter().all(|&byte| byte == 0)))
        }
    }

    /// Calls the async hook for a file on the fake disk and reports the original call and pointer.
    pub(crate) fn library_async_original(path: &str) -> Option<(usize, bool)> {
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut handle = ptr::null();
        // SAFETY: valid pointers, and the hooks only pass the system on.
        unsafe {
            if !open(0, wide.as_ptr(), &raw mut handle) {
                return None;
            }
            let mut request = AsyncRequest {
                handle,
                offset: 0,
                size: 4,
                target: ptr::null_mut(),
                status: 1,
                operation: ptr::null_mut(),
                priority: 0,
            };
            let pointer = &raw mut request;
            let before = *ASYNC_CALLS.lock().unwrap();
            let done = read_async(0, pointer);
            let after = *ASYNC_CALLS.lock().unwrap();
            let same = *ASYNC_REQUEST.lock().unwrap() == pointer.addr();
            close(0, handle);
            Some((after - before, done && same))
        }
    }
}
