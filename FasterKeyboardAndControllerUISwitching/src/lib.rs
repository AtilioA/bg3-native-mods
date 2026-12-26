//! Baldur's Gate 3 native mod that makes switching between the keyboard and the gamepad UI faster.

pub mod cache;
pub mod config;
pub mod doc;
pub mod game;
mod hooks;
mod locate;
mod log;
pub mod patch;
mod patterns;
mod preparse;
pub mod scan;
pub mod xaml;

use core::{ffi::c_void, ptr};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, time::Instant};

use windows_sys::{
    Win32::{
        Foundation::{HMODULE, TRUE},
        System::{
            Diagnostics::Debug::IMAGE_NT_HEADERS64,
            LibraryLoader::{DisableThreadLibraryCalls, GetModuleFileNameW, GetModuleHandleW},
            SystemServices::{DLL_PROCESS_ATTACH, IMAGE_DOS_HEADER},
        },
    },
    core::BOOL,
};

/// Called by Windows when a loader loads the mod.
///
/// # Safety
/// Only for the Windows loader.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(module: HMODULE, reason: u32, _: *mut c_void) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        // SAFETY: our own module handle; the executable is loaded and its UI has not started.
        unsafe {
            DisableThreadLibraryCalls(module);
            if let Some(path) = module_path(module) {
                log::open(&path.with_file_name("FasterKeyboardAndControllerUISwitching.log"));
                hooks::set_config(config::Config::load(
                    &path.with_file_name("FasterKeyboardAndControllerUISwitching.toml"),
                ));
            }
            start();
        }
    }
    TRUE
}

/// # Safety
/// Must run before the game's UI starts.
unsafe fn start() {
    log::line(format_args!("version {}", env!("CARGO_PKG_VERSION")));
    // SAFETY: null asks for the executable, which stays loaded.
    let base = unsafe { GetModuleHandleW(ptr::null()) } as usize;
    // SAFETY: a loaded executable starts with its headers.
    let Some(build) = (unsafe { identify(base) }) else {
        return;
    };
    // SAFETY: the headers match this build and the UI has not started (caller).
    match unsafe { hooks::install(build, base) } {
        Ok(()) => log::line(format_args!("active for {}", build.name)),
        Err(error) => log::line(format_args!(
            "not active: {error}. Is another mod changing the same code?"
        )),
    }
}

/// The build at `base`: a known one, or one whose addresses can be found.
///
/// # Safety
/// `base` must be a mapped executable that stays loaded, and nothing may change its code meanwhile.
unsafe fn identify(base: usize) -> Option<&'static game::Build> {
    // SAFETY: mapped executables start with valid headers.
    let (timestamp, image_size) = unsafe {
        let base = base as *const c_void;
        let dos = ptr::read(base.cast::<IMAGE_DOS_HEADER>());
        let headers = base.byte_add(usize::try_from(dos.e_lfanew).ok()?);
        let headers = ptr::read_unaligned(headers.cast::<IMAGE_NT_HEADERS64>());
        (headers.FileHeader.TimeDateStamp, headers.OptionalHeader.SizeOfImage)
    };
    if let Some(build) = game::Build::find(timestamp, image_size) {
        return Some(build);
    }
    let started = Instant::now();
    // SAFETY: as for this function.
    let located = unsafe { locate::Code::of(base) }
        .ok_or_else(|| vec!["the code"])
        .and_then(|code| game::Build::locate(&code, timestamp, image_size));
    let took = started.elapsed().as_millis();
    match located {
        Ok(build) => {
            log::line(format_args!(
                "unlisted game build ({timestamp:#x}, {image_size:#x}), everything found in {took} ms"
            ));
            Some(Box::leak(Box::new(build)))
        }
        Err(missing) => {
            log::line(format_args!(
                "not active: unknown game version ({timestamp:#x}, {image_size:#x}), not found: {}. Look for an update of this mod, or report this line.",
                missing.join(", ")
            ));
            None
        }
    }
}

/// # Safety
/// `module` must be a loaded module.
unsafe fn module_path(module: HMODULE) -> Option<PathBuf> {
    let mut buffer = vec![0_u16; 0x8000];
    let capacity = u32::try_from(buffer.len()).ok()?;
    // SAFETY: the buffer has the capacity given.
    let length = unsafe { GetModuleFileNameW(module, buffer.as_mut_ptr(), capacity) };
    let path = buffer.get(..length as usize).filter(|path| !path.is_empty())?;
    Some(OsString::from_wide(path).into())
}
