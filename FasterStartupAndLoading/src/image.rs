//! Changes to the loaded executable: import table entries and the worker limit.

use core::{ffi::c_void, mem, ptr};

use windows_sys::Win32::System::{
    Diagnostics::Debug::{FlushInstructionCache, IMAGE_NT_HEADERS64},
    LibraryLoader::{GetModuleHandleA, GetProcAddress},
    Memory::{PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualProtect},
    SystemServices::IMAGE_DOS_HEADER,
    Threading::GetCurrentProcess,
};

use crate::game::Build;

/// `mov eax, 6; cmp ebx, eax; cmovg ebx, eax`
const WORKER_LIMIT_CODE: [u8; 10] = [0xb8, 6, 0, 0, 0, 0x3b, 0xd8, 0x0f, 0x4f, 0xd8];

/// An import table entry of a supported build.
#[derive(Clone, Copy)]
pub(crate) enum Import {
    GetFileAttributesW = 0,
    MapViewOfFile = 1,
    UnmapViewOfFile = 2,
    CloseHandle = 3,
    CreateFileW = 4,
    CreateFileMappingW = 5,
    ReadFile = 6,
}

/// Checks whether `base` is a supported executable, returning its `(timestamp, image_size)` otherwise.
///
/// # Safety
/// `base` must be a mapped executable.
pub(crate) unsafe fn identify(base: usize) -> Result<&'static Build, (u32, u32)> {
    // SAFETY: mapped executables start with valid headers.
    let headers = unsafe {
        let base = base as *const c_void;
        let dos = ptr::read(base.cast::<IMAGE_DOS_HEADER>());
        let Ok(offset) = usize::try_from(dos.e_lfanew) else {
            return Err((0, 0));
        };
        ptr::read_unaligned(base.byte_add(offset).cast::<IMAGE_NT_HEADERS64>())
    };
    let (timestamp, image_size) = (headers.FileHeader.TimeDateStamp, headers.OptionalHeader.SizeOfImage);
    Build::find(timestamp, image_size).ok_or((timestamp, image_size))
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
    let name = match import {
        Import::GetFileAttributesW => c"GetFileAttributesW",
        Import::MapViewOfFile => c"MapViewOfFile",
        Import::UnmapViewOfFile => c"UnmapViewOfFile",
        Import::CloseHandle => c"CloseHandle",
        Import::CreateFileW => c"CreateFileW",
        Import::CreateFileMappingW => c"CreateFileMappingW",
        Import::ReadFile => c"ReadFile",
    };
    let Some(&rva) = build.imports.get(import as usize) else {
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
            crate::story::install(base, build).unwrap();
            crate::story::install(base, build).unwrap_err();
            let loops = crate::ticks::Loops {
                server: true,
                client: true,
            };
            crate::ticks::install(base, build, loops).unwrap();
            crate::ticks::install(base, build, loops).unwrap_err();
            for install in [
                (|base, build| crate::lookup::install(base, build))
                    as unsafe fn(usize, &'static Build) -> Result<(), crate::patch::Error>,
                |base, build| crate::strings::install(base, build),
                |base, build| crate::streaming::install(base, build, true, true),
                |base, build| crate::nvidia::install(base, build),
                |base, build| crate::scripts::install(base, build),
                |base, build| crate::stats::install(base, build),
                |base, build| crate::stats::install_search(base, build),
                |base, build| crate::stats::install_table(base, build),
                |base, build| crate::nodes::install(base, build),
                |base, build| crate::letters::install(base, build),
                |base, build| crate::module::install(base, build),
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
