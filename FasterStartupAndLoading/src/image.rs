//! Changes to the loaded executable: import table entries and the worker limit.

use core::{ffi::c_void, mem, ptr};

use windows_sys::Win32::System::{
    Diagnostics::Debug::{FlushInstructionCache, IMAGE_NT_HEADERS64},
    LibraryLoader::{GetModuleHandleA, GetProcAddress},
    Memory::{PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualProtect},
    SystemServices::IMAGE_DOS_HEADER,
    Threading::GetCurrentProcess,
};

/// `bg3_dx11.exe` 4.78.54.485: link time and image size.
pub(crate) const BUILD: (u32, u32) = (0x6afd_b17e, 0x065b_6000);
/// `mov eax, 6; cmp ebx, eax; cmovg ebx, eax`
const WORKER_LIMIT: usize = 0x410_7265;
const WORKER_LIMIT_CODE: [u8; 10] = [0xb8, 6, 0, 0, 0, 0x3b, 0xd8, 0x0f, 0x4f, 0xd8];

/// An import table entry of the supported build.
#[derive(Clone, Copy)]
pub(crate) enum Import {
    GetFileAttributesW = 0x524_b4d0,
    MapViewOfFile = 0x524_b3d8,
    UnmapViewOfFile = 0x524_b3d0,
    CloseHandle = 0x524_b590,
    CreateFileW = 0x524_b4f8,
    CreateFileMappingW = 0x524_b3e0,
    ReadFile = 0x524_b270,
}

/// Checks whether `base` is the supported executable, returning its `(timestamp, image_size)` otherwise.
///
/// # Safety
/// `base` must be a mapped executable.
pub(crate) unsafe fn identify(base: usize) -> Result<(), (u32, u32)> {
    // SAFETY: mapped executables start with valid headers.
    let headers = unsafe {
        let base = base as *const c_void;
        let dos = ptr::read(base.cast::<IMAGE_DOS_HEADER>());
        let Ok(offset) = usize::try_from(dos.e_lfanew) else {
            return Err((0, 0));
        };
        ptr::read_unaligned(base.byte_add(offset).cast::<IMAGE_NT_HEADERS64>())
    };
    let found = (headers.FileHeader.TimeDateStamp, headers.OptionalHeader.SizeOfImage);
    if found == BUILD { Ok(()) } else { Err(found) }
}

#[cfg(test)]
pub(crate) unsafe fn supported(base: usize) -> bool {
    // SAFETY: forwarded to `identify`.
    unsafe { identify(base).is_ok() }
}

/// Raises or lowers the limit both worker pools share.
///
/// # Safety
/// `base` must be the supported executable, and its code must not have started.
pub(crate) unsafe fn set_workers(base: usize, count: u8) -> bool {
    let Some(at) = base.checked_add(WORKER_LIMIT) else {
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
pub(crate) unsafe fn replace(base: usize, import: Import, replacement: usize) -> bool {
    let name = match import {
        Import::GetFileAttributesW => c"GetFileAttributesW",
        Import::MapViewOfFile => c"MapViewOfFile",
        Import::UnmapViewOfFile => c"UnmapViewOfFile",
        Import::CloseHandle => c"CloseHandle",
        Import::CreateFileW => c"CreateFileW",
        Import::CreateFileMappingW => c"CreateFileMappingW",
        Import::ReadFile => c"ReadFile",
    };
    let Some(entry) = base.checked_add_signed(import as isize) else {
        return false;
    };
    let entry = entry as *mut usize;
    // SAFETY: kernel32 is always loaded; the entry lies in the import table of the supported build (caller).
    unsafe {
        let kernel = GetModuleHandleA(c"kernel32.dll".as_ptr().cast());
        let expected = GetProcAddress(kernel, name.as_ptr().cast()).map_or(0, |function| function as usize);
        ptr::read(entry) == expected && write(entry, replacement, PAGE_READWRITE)
    }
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

    /// Needs `BG3_COPY`: a copy of `bg3_dx11.exe`. It is mapped, never run.
    #[test]
    #[ignore = "needs a copy of the game executable"]
    fn patches_the_real_executable() {
        let path = env::var_os("BG3_COPY").unwrap();
        let path: Vec<u16> = path.encode_wide().chain([0]).collect();
        // SAFETY: maps the file without running anything in it; only its own memory is changed.
        unsafe {
            let base = LoadLibraryExW(path.as_ptr(), ptr::null_mut(), DONT_RESOLVE_DLL_REFERENCES) as usize;
            assert!(supported(base));
            crate::story::install(base).unwrap();
            crate::story::install(base).unwrap_err();
            let loops = crate::ticks::Loops {
                server: true,
                client: true,
            };
            crate::ticks::install(base, loops).unwrap();
            crate::ticks::install(base, loops).unwrap_err();
            for install in [
                crate::strings::install,
                |base| crate::streaming::install(base, true, true),
                crate::nvidia::install,
                crate::scripts::install_setup,
                crate::scripts::install_cleanup,
                crate::stats::install_search,
                crate::nodes::install,
                crate::letters::install,
                crate::removal::install,
                |base| crate::module::install(base, crate::module::Order::Overlap),
            ] {
                install(base).unwrap();
                install(base).unwrap_err();
            }
            assert!(set_workers(base, 12));
            assert_eq!(ptr::read((base + WORKER_LIMIT + 1) as *const u8), 12);
            assert!(!set_workers(base, 12), "only the original code is accepted");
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
                let entry = (base + import as usize) as *mut usize;
                // Not resolved, so the entry still points at the name in the file.
                let named = ptr::read(entry) + base + 2;
                assert_eq!(core::ffi::CStr::from_ptr(named as *const i8), name);
                assert!(!replace(base, import, 1), "an unknown entry stays as it is");
                let real = GetProcAddress(kernel, name.as_ptr().cast()).unwrap() as usize;
                assert!(write(entry, real, PAGE_READWRITE));
                assert!(replace(base, import, 1));
                assert_eq!(ptr::read(entry), 1);
            }
        }
    }
}
