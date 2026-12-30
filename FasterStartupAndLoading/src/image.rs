//! Changes to the loaded executable: import table entries and the worker limit.

use core::{ffi::CStr, mem, ptr};
use std::time::Instant;

use windows_sys::Win32::System::{
    Diagnostics::Debug::{
        FlushInstructionCache, IMAGE_DIRECTORY_ENTRY_IMPORT, IMAGE_DIRECTORY_ENTRY_TLS, IMAGE_NT_HEADERS64,
    },
    LibraryLoader::{FindResourceW, GetModuleHandleA, GetProcAddress, LoadResource, LockResource, SizeofResource},
    Memory::{PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualProtect},
    SystemServices::{IMAGE_DOS_HEADER, IMAGE_IMPORT_DESCRIPTOR, IMAGE_TLS_DIRECTORY64},
    Threading::GetCurrentProcess,
};

use crate::{game::Build, locate::Code};

/// The oldest supported game version.
const OLDEST: [u16; 4] = [4, 78, 54, 485];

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

/// With more names missing than this, nothing is changed.
const MOST_MISSING: usize = 25;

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
const IMPORTS: [&CStr; 10] = [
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
        crate::log(format_args!(
            "game version {} is older than {}, the oldest supported",
            dotted(found),
            dotted(OLDEST)
        ));
    }
    let started = Instant::now();
    // SAFETY: as for this function.
    let build = unsafe { Code::of(base).map(|code| Build::locate(base, &code, timestamp, image_size))? };
    crate::log(format_args!(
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
            .map(|entry| (entry, ptr::read(entry as *const usize)))
            .take_while(|&(_, callback)| callback != 0)
            .find(|&(_, callback)| callback == base.wrapping_add(function))
            .and_then(|(entry, _)| entry.checked_sub(base))
    }
}

/// Raises or lowers the limit both worker pools share.
///
/// # Safety
/// `base` must be the executable matching `build`, and its code must not have started.
pub(crate) unsafe fn set_workers(base: usize, build: &Build, count: u8) -> bool {
    let Some(at) = base.checked_add(build.worker_limit) else {
        return false;
    };
    let code = at as *mut [u8; WORKER_LIMIT_CODE.len()];
    let mut patched = WORKER_LIMIT_CODE;
    if let Some(operand) = patched.get_mut(1) {
        *operand = count;
    }
    // SAFETY: inside the mapped code of the supported build (caller).
    unsafe { ptr::read_unaligned(code) == WORKER_LIMIT_CODE && write(code, patched, PAGE_EXECUTE_READWRITE) }
}

/// Points an import at `replacement`. Fails if the entry is not the expected function of kernel32, for example because
/// another mod already replaced it.
///
/// # Safety
/// As [`set_workers`]; `replacement` must have the signature of the imported function.
pub(crate) unsafe fn replace(base: usize, build: &Build, import: Import, replacement: usize) -> bool {
    let (Some(name), Some(&rva @ 1..)) = (IMPORTS.get(import as usize), build.imports.get(import as usize)) else {
        return false;
    };
    let Some(entry) = base.checked_add(rva) else {
        return false;
    };
    let entry = entry as *mut usize;
    // SAFETY: kernel32 is always loaded; the entry lies in the import table of the supported build (caller).
    unsafe {
        let kernel = GetModuleHandleA(c"kernel32.dll".as_ptr().cast());
        let expected = GetProcAddress(kernel, name.as_ptr().cast()).map_or(0, |function| function as usize);
        replace_pointer(entry as usize, expected, replacement)
    }
}

/// Replaces a pointer in the executable if it is `expected`.
///
/// # Safety
/// `at` must be a pointer inside the mapped executable.
pub(crate) unsafe fn replace_pointer(at: usize, expected: usize, replacement: usize) -> bool {
    let at = at as *mut usize;
    // SAFETY: mapped memory (caller).
    unsafe { ptr::read(at) == expected && write(at, replacement, PAGE_READWRITE) }
}

/// # Safety
/// `at` must be mapped memory of the executable that no thread is using.
unsafe fn write<T>(at: *mut T, value: T, access: u32) -> bool {
    let size = mem::size_of::<T>();
    let mut protection = 0;
    // SAFETY: mapped memory (caller); the original protection is restored.
    unsafe {
        if VirtualProtect(at.cast(), size, access, &raw mut protection) == 0 {
            return false;
        }
        ptr::write_unaligned(at, value);
        VirtualProtect(at.cast(), size, protection, &raw mut protection);
        FlushInstructionCache(GetCurrentProcess(), at.cast(), size);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, os::windows::ffi::OsStrExt};
    use windows_sys::Win32::System::LibraryLoader::{DONT_RESOLVE_DLL_REFERENCES, LoadLibraryExW};

    /// Needs `BG3_COPY`: a copy of `bg3_dx11.exe` or `bg3.exe`. It is mapped, never run.
    #[test]
    #[ignore = "needs a copy of the game executable"]
    fn patches_the_real_executable() {
        let path = env::var_os("BG3_COPY").unwrap();
        let path: Vec<u16> = path.encode_wide().chain([0]).collect();
        // SAFETY: maps the file without running anything in it; only its own memory is changed.
        unsafe {
            let base = LoadLibraryExW(path.as_ptr(), ptr::null_mut(), DONT_RESOLVE_DLL_REFERENCES) as usize;
            let build = identify(base).unwrap();
            // The patterns must find the same addresses that are listed.
            let code = Code::of(base).unwrap();
            let mut located = Build::locate(base, &code, build.timestamp, build.image_size);
            located.name = build.name;
            located.stats.split = build.stats.split;
            located.stats.memcmp = build.stats.memcmp;
            located.stats.split_imports = build.stats.split_imports;
            assert_eq!(located, *build);
            // Install with those.
            let build: &'static Build = Box::leak(Box::new(located));
            crate::story::install(base, build).unwrap();
            crate::story::install(base, build).unwrap_err();
            let server = crate::ticks::Loops {
                server: true,
                client: false,
            };
            let client = crate::ticks::Loops {
                server: false,
                client: true,
            };
            let both = crate::ticks::Loops {
                server: true,
                client: true,
            };
            assert_eq!(crate::ticks::install(base, build, server), server);
            assert_eq!(crate::ticks::install(base, build, both), client);
            assert_eq!(crate::ticks::install(base, build, both), crate::ticks::Loops::default());
            for install in [
                (|base, build| crate::lookup::install(base, build))
                    as unsafe fn(usize, &'static Build) -> Result<(), crate::patch::Error>,
                |base, build| crate::folders::install(base, build, true),
                |base, build| crate::folders::install_loops(base, build),
                |base, build| crate::index::install(base, build),
                |base, build| crate::strings::install(base, build),
                |base, build| crate::strings::install_release(base, build),
                |base, build| crate::streaming::install(base, build, true, true),
                |base, build| crate::streaming::install_travel(base, build, true),
                |base, build| crate::fade::install(base, build),
                |base, build| crate::worker_spin::install(base, build),
                |base, build| crate::nvidia::install(base, build),
                |base, build| crate::scripts::install(base, build),
                |base, build| crate::scripts::install_later(base, build),
                |base, build| crate::honour::install(base, build),
                |base, build| crate::stats::install(base, build),
                |base, build| crate::stats::install_search(base, build),
                |base, build| crate::stats::install_table(base, build),
                |base, build| crate::nodes::install(base, build),
                |base, build| crate::tables::install(base, build),
                |base, build| crate::tables::install_passives(base, build),
                |base, build| crate::tiles::install(base, build),
                |base, build| crate::removal::install(base, build),
                |base, build| crate::granny::install(base, build, 2 << 30),
                |base, build| crate::granny_decode::install(base, build),
                |base, build| crate::visuals::install(base, build, 512),
                |base, build| crate::letters::install(base, build),
                |base, build| crate::module::install(base, build, true),
            ] {
                install(base, build).unwrap();
                install(base, build).unwrap_err();
            }
            assert!(crate::threads::install(base, build));
            assert!(!crate::threads::install(base, build));
            assert!(set_workers(base, build, 12));
            assert_eq!(ptr::read((base + build.worker_limit + 1) as *const u8), 12);
            assert!(!set_workers(base, build, 12), "only the original code is accepted");
            let kernel = GetModuleHandleA(c"kernel32.dll".as_ptr().cast());
            for (import, name) in [
                (Import::GetFileAttributesW, c"GetFileAttributesW"),
                (Import::MapViewOfFile, c"MapViewOfFile"),
                (Import::UnmapViewOfFile, c"UnmapViewOfFile"),
                (Import::CloseHandle, c"CloseHandle"),
                (Import::CreateFileW, c"CreateFileW"),
                (Import::CreateFileMappingW, c"CreateFileMappingW"),
                (Import::ReadFile, c"ReadFile"),
                (Import::DeleteFileW, c"DeleteFileW"),
                (Import::MoveFileExW, c"MoveFileExW"),
                (Import::CopyFileW, c"CopyFileW"),
            ] {
                let entry = (base + build.imports[import as usize]) as *mut usize;
                // Not resolved, so the entry still points at the name in the file.
                let named = ptr::read(entry) + base + 2;
                assert_eq!(core::ffi::CStr::from_ptr(named as *const i8), name);
                assert!(!replace(base, build, import, 1), "an unknown entry stays as it is");
                let real = GetProcAddress(kernel, name.as_ptr().cast()).unwrap() as usize;
                assert!(write(entry, real, PAGE_READWRITE));
                assert!(replace(base, build, import, 1));
                assert_eq!(ptr::read(entry), 1);
            }
        }
    }
}
