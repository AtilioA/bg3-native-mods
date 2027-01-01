//! The loaded executable: which build it is, its import table, and its worker threads.

use core::{ffi::CStr, mem, ptr};
use std::time::Instant;

use windows_sys::Win32::System::{
    Diagnostics::Debug::{IMAGE_DIRECTORY_ENTRY_IMPORT, IMAGE_DIRECTORY_ENTRY_TLS, IMAGE_NT_HEADERS64},
    LibraryLoader::{FindResourceW, GetModuleHandleA, GetProcAddress, LoadResource, LockResource, SizeofResource},
    SystemServices::{IMAGE_DOS_HEADER, IMAGE_IMPORT_DESCRIPTOR, IMAGE_TLS_DIRECTORY64},
};

use crate::{Game, game::Build, hot, locate, patch};

/// The oldest game version that this mod was tested on, offline.
const OLDEST: [u16; 4] = [4, 68, 97, 358];

/// The file version of the executable at `base`, from its version resource.
///
/// # Safety
/// `base` must be a mapped executable.
unsafe fn version(base: usize) -> Option<[u16; 4]> {
    const RT_VERSION: usize = 16;
    const SIGNATURE: [u8; 4] = 0xfeef_04bd_u32.to_le_bytes();
    // SAFETY: a mapped executable (caller); the resource stays mapped with it.
    let data = unsafe {
        let module = base as _;
        let resource = FindResourceW(module, 1 as _, RT_VERSION as _);
        if resource.is_null() {
            return None;
        }
        let at = LockResource(LoadResource(module, resource)).cast::<u8>();
        if at.is_null() {
            return None;
        }
        core::slice::from_raw_parts(at, SizeofResource(module, resource) as usize)
    };
    // VS_FIXEDFILEINFO: signature, struct version, then the file version as two (high, low) pairs of u16.
    let start = data.windows(4).position(|bytes| bytes == SIGNATURE)?;
    let word = |offset: usize| {
        let bytes = data.get(start.checked_add(offset)?..start.checked_add(offset)?.checked_add(2)?)?;
        Some(u16::from_le_bytes(bytes.try_into().ok()?))
    };
    Some([word(10)?, word(8)?, word(14)?, word(12)?])
}

/// The oldest tested Patch 8 build misses 9 targets. Patch 7 misses at least 22.
const MOST_MISSING: usize = 19;

/// `mov eax, 6; cmp ebx, eax; cmovg ebx, eax`
const WORKER_LIMIT_CODE: [u8; 10] = [0xb8, 6, 0, 0, 0, 0x3b, 0xd8, 0x0f, 0x4f, 0xd8];

/// An import table entry.
#[derive(Clone, Copy)]
pub(crate) enum Import {
    GetFileAttributesW = 0,
    MapViewOfFile = 1,
    UnmapViewOfFile = 2,
    CloseHandle = 3,
    CreateFileW = 4,
    CreateFileMappingW = 5,
    ReadFile = 6,
    DeleteFileW = 7,
    MoveFileExW = 8,
    CopyFileW = 9,
}

/// The functions of `Import`, in that order.
pub(crate) const IMPORTS: [&CStr; 10] = [
    c"GetFileAttributesW",
    c"MapViewOfFile",
    c"UnmapViewOfFile",
    c"CloseHandle",
    c"CreateFileW",
    c"CreateFileMappingW",
    c"ReadFile",
    c"DeleteFileW",
    c"MoveFileExW",
    c"CopyFileW",
];

/// # Safety
/// `base` must be a mapped executable.
unsafe fn headers(base: usize) -> Option<IMAGE_NT_HEADERS64> {
    // SAFETY: mapped executables start with valid headers.
    unsafe {
        let dos = ptr::read(base as *const IMAGE_DOS_HEADER);
        let at = base.checked_add(usize::try_from(dos.e_lfanew).ok()?)?;
        Some(ptr::read_unaligned(at as *const IMAGE_NT_HEADERS64))
    }
}

/// The build at `base`: a listed one, or one with the addresses that can be found. `None` if hardly any can.
///
/// # Safety
/// `base` must be a mapped executable that stays loaded, and nothing may change its code meanwhile.
pub(crate) unsafe fn identify(base: usize) -> Option<&'static Build> {
    // SAFETY: a mapped executable (caller).
    let headers = unsafe { headers(base)? };
    let (timestamp, image_size) = (headers.FileHeader.TimeDateStamp, headers.OptionalHeader.SizeOfImage);
    if let Some(build) = Build::find(timestamp, image_size) {
        return Some(build);
    }
    // SAFETY: a mapped executable (caller).
    if let Some(found) = unsafe { version(base) }.filter(|found| *found < OLDEST) {
        let dotted = |parts: [u16; 4]| parts.map(|part| part.to_string()).join(".");
        crate::log::line(format_args!(
            "game version {} is older than {}, the oldest that this mod was tested on",
            dotted(found),
            dotted(OLDEST)
        ));
    }
    let started = Instant::now();
    // SAFETY: as for this function.
    let build = unsafe { locate::read(base).map(|code| Build::locate(base, &code, timestamp, image_size))? };
    crate::log::line(format_args!(
        "unlisted game build ({timestamp:#x}, {image_size:#x}), searched in {} ms, not found: {}",
        started.elapsed().as_millis(),
        if build.missing.is_empty() {
            "nothing".into()
        } else {
            build.missing.join(", ")
        }
    ));
    // Another version of the game. A few patterns may still match there, but that says little.
    if build.missing.len() > MOST_MISSING {
        return None;
    }
    Some(Box::leak(Box::new(build)))
}

/// The import table entries of `Import`, 0 for those the executable does not have.
///
/// # Safety
/// `base` must be a mapped executable.
pub(crate) unsafe fn imports(base: usize) -> [usize; IMPORTS.len()] {
    let mut entries = [0; IMPORTS.len()];
    // SAFETY: a mapped executable (caller).
    let table = unsafe { headers(base) }.and_then(|headers| {
        let directory = headers
            .OptionalHeader
            .DataDirectory
            .get(usize::from(IMAGE_DIRECTORY_ENTRY_IMPORT))?;
        (directory.VirtualAddress != 0).then_some(directory.VirtualAddress as usize)
    });
    let Some(table) = table else {
        return entries;
    };
    let at = |rva: usize| base.wrapping_add(rva);
    // SAFETY: the import table: descriptors up to one without a name, each with a list of names up to a 0 and a list of
    // entries of the same length.
    unsafe {
        let mut library = at(table) as *const IMAGE_IMPORT_DESCRIPTOR;
        while (*library).Name != 0 {
            let IMAGE_IMPORT_DESCRIPTOR {
                Anonymous: names,
                Name: name,
                FirstThunk: first,
                ..
            } = library.read();
            library = library.wrapping_add(1);
            let name = CStr::from_ptr(at(name as usize) as *const _);
            if !name.to_bytes().eq_ignore_ascii_case(b"kernel32.dll") || names.OriginalFirstThunk == 0 {
                continue;
            }
            for index in (0_usize..).step_by(mem::size_of::<usize>()) {
                let import = ptr::read(at((names.OriginalFirstThunk as usize).wrapping_add(index)) as *const usize);
                if import == 0 {
                    break;
                }
                // The highest bit: by number, not by name.
                if import.cast_signed() < 0 {
                    continue;
                }
                // The name follows a 2-byte hint.
                let function = CStr::from_ptr(at(import.wrapping_add(2)) as *const _);
                for (entry, wanted) in entries.iter_mut().zip(IMPORTS) {
                    if function == wanted {
                        *entry = (first as usize).wrapping_add(index);
                    }
                }
            }
        }
    }
    entries
}

/// The entry for the function at `function` in the executable's list of thread callbacks.
///
/// # Safety
/// `base` must be a mapped executable.
pub(crate) unsafe fn thread_callback(base: usize, function: usize) -> Option<usize> {
    // SAFETY: a mapped executable (caller). The list holds addresses up to a 0.
    unsafe {
        let headers = headers(base)?;
        let directory = headers
            .OptionalHeader
            .DataDirectory
            .get(usize::from(IMAGE_DIRECTORY_ENTRY_TLS))?;
        if directory.VirtualAddress == 0 || function == 0 {
            return None;
        }
        let threads = base.checked_add(directory.VirtualAddress as usize)? as *const IMAGE_TLS_DIRECTORY64;
        let list = usize::try_from(threads.read_unaligned().AddressOfCallBacks).ok()?;
        if list == 0 {
            return None;
        }
        (list..)
            .step_by(mem::size_of::<usize>())
            .map(|entry| {
                let mut callback = ptr::read(entry as *const [u8; 8]);
                hot::overlay(entry, &mut callback);
                (entry, usize::from_le_bytes(callback))
            })
            .take_while(|&(_, callback)| callback != 0)
            .find(|&(_, callback)| callback == base.wrapping_add(function))
            .and_then(|(entry, _)| entry.checked_sub(base))
    }
}

/// Raises or lowers the limit both worker pools share.
///
/// # Safety
/// `game` must be verified, and its code must not have started.
pub(crate) unsafe fn set_workers(game: &Game) -> Result<(), patch::Error> {
    let mut patched = WORKER_LIMIT_CODE;
    if let (Some(operand), Some(count)) = (patched.get_mut(1), game.config.workers) {
        *operand = count;
    }
    let at = game.base.wrapping_add(game.build.worker_limit);
    // SAFETY: the same instruction with another number.
    unsafe { patch::replace(&[(at, &WORKER_LIMIT_CODE, &patched)]) }
}

/// Lets the first worker sleep as soon as it has nothing to do, like all others. The game lets it look for work without a
/// pause for 500 us, on a core that loading needs.
///
/// # Safety
/// As [`set_workers`].
pub(crate) unsafe fn stop_spinning(game: &Game) -> Result<(), patch::Error> {
    /// `mov edx, 500`
    const SPIN: [u8; 5] = [0xba, 0xf4, 0x01, 0, 0];
    let at = game.base.wrapping_add(game.build.worker_spin);
    // SAFETY: the same instruction with another number.
    unsafe { patch::replace(&[(at, &SPIN, &[0xba, 0, 0, 0, 0])]) }
}

/// Points imports at replacements, all or none. Fails if an entry is not the expected function of kernel32, for example
/// because another mod already replaced it.
///
/// # Safety
/// As [`set_workers`]; each replacement must have the signature of the imported function.
pub(crate) unsafe fn replace(game: &Game, imports: &[(Import, usize)]) -> Result<(), patch::Error> {
    // SAFETY: kernel32 is always loaded.
    let kernel = unsafe { GetModuleHandleA(c"kernel32.dll".as_ptr().cast()) };
    let mut entries = Vec::with_capacity(imports.len());
    for &(import, replacement) in imports {
        let rva = game.build.imports.get(import as usize).copied().unwrap_or(0);
        let name = IMPORTS.get(import as usize).copied().unwrap_or(c"");
        // SAFETY: as above.
        let function = unsafe { GetProcAddress(kernel, name.as_ptr().cast()) };
        let at = game.base.wrapping_add(rva);
        let (Some(function), 1..) = (function, rva) else {
            return Err(patch::Error::UnexpectedCode(at));
        };
        entries.push((at, (function as usize).to_le_bytes(), replacement.to_le_bytes()));
    }
    let places: Vec<(usize, &[u8], &[u8])> = entries
        .iter()
        .map(|(at, old, new)| (*at, old.as_slice(), new.as_slice()))
        .collect();
    // SAFETY: entries of the import table of the supported build (caller).
    unsafe { patch::replace(&places) }
}
