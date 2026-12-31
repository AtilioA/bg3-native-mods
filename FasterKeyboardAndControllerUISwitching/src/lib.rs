//! Baldur's Gate 3 native mod that makes switching between the keyboard and the gamepad UI faster.

/// Turns an address in the game into a function to call.
macro_rules! function {
    ($address:expr => $signature:ty) => {{
        #[expect(
            clippy::disallowed_methods,
            reason = "every caller states the exact type of a verified function"
        )]
        let function = core::mem::transmute::<usize, $signature>($address);
        function
    }};
}

pub mod config;
pub mod doc;
#[cfg(test)]
mod fake_game;
pub mod game;
mod hooks;
mod hot;
mod locate;
mod log;
pub mod patch;
mod patterns;
mod preparse;
pub mod scan;
pub mod xaml;

use core::{ffi::c_void, ptr};
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::{
        Once,
        atomic::{AtomicPtr, Ordering},
    },
    time::Instant,
};

use windows_sys::{
    Win32::{
        Foundation::{HMODULE, TRUE},
        System::{
            Diagnostics::Debug::IMAGE_NT_HEADERS64,
            LibraryLoader::{GetModuleFileNameW, GetModuleHandleW},
            SystemServices::{DLL_PROCESS_ATTACH, IMAGE_DOS_HEADER},
        },
    },
    core::BOOL,
};

static MODULE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

/// Save the DLL handle for the mod loader's Init call.
///
/// # Safety
/// Only for the Windows loader.
#[unsafe(no_mangle)]
// untested: Windows calls it, and it only keeps the module's address.
pub unsafe extern "system" fn DllMain(module: HMODULE, reason: u32, _: *mut c_void) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        MODULE.store(module, Ordering::Release);
    }
    TRUE
}

/// Install the hooks once, after the mod loader loads this DLL.
///
/// # Safety
/// Must run before the game's UI starts.
#[unsafe(no_mangle)]
// untested: starts the mod in the game. The executable test runs the installation.
pub unsafe extern "C" fn Init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let module = MODULE.load(Ordering::Acquire);
        // SAFETY: DllMain saved this DLL's handle.
        if let Some(path) = unsafe { module_path(module) } {
            hot::start(&path);
        }
    });
}

/// Installs the mod. A debug build calls this again, in a new copy of the DLL, for each reload.
fn install(folder: &Path) -> Result<String, String> {
    log::line(format_args!("version {}", env!("CARGO_PKG_VERSION")));
    hooks::set_config(config::Config::load(
        &folder.join(concat!(env!("CARGO_CRATE_NAME"), ".toml")),
    ));
    // SAFETY: null asks for the executable, which stays loaded.
    let base = unsafe { GetModuleHandleW(ptr::null()) } as usize;
    // SAFETY: a loaded executable starts with its headers, and a reload has undone the earlier edits.
    let build = unsafe { identify(base) }?;
    // All hooks are one group, because they share state and are installed together or not at all. It can be replaced in a
    // running game: the game keeps nothing of the mod after a hook returns, and old styles and documents just stay in memory.
    if hot::enter(None) {
        // SAFETY: the headers match this build. The UI has not started, or a reload keeps threads away from the calls.
        unsafe { hooks::install(build, base) }
            .map_err(|error| format!("{error}. Is another mod changing the same code?"))?;
    }
    Ok(build.name.into())
}

/// The build at `base`: a known one, or one whose addresses can be found.
///
/// # Safety
/// `base` must be a mapped executable that stays loaded, and nothing may change its code meanwhile.
unsafe fn identify(base: usize) -> Result<&'static game::Build, String> {
    // SAFETY: mapped executables start with valid headers.
    let (timestamp, image_size) = unsafe {
        let base = base as *const c_void;
        let dos = ptr::read(base.cast::<IMAGE_DOS_HEADER>());
        let offset = usize::try_from(dos.e_lfanew).map_err(|_| "the executable has no valid header")?;
        let headers = ptr::read_unaligned(base.byte_add(offset).cast::<IMAGE_NT_HEADERS64>());
        (headers.FileHeader.TimeDateStamp, headers.OptionalHeader.SizeOfImage)
    };
    if let Some(build) = game::Build::find(timestamp, image_size) {
        return Ok(build);
    }
    let started = Instant::now();
    // SAFETY: as for this function.
    let located = unsafe { locate::code_of(base) }
        .ok_or_else(|| vec!["the code"])
        .and_then(|code| game::Build::locate(&code, timestamp, image_size));
    let took = started.elapsed().as_millis();
    match located {
        Ok(build) => {
            log::line(format_args!(
                "unlisted game build ({timestamp:#x}, {image_size:#x}), everything found in {took} ms"
            ));
            Ok(Box::leak(Box::new(build)))
        }
        Err(missing) => Err(format!(
            "unknown game version ({timestamp:#x}, {image_size:#x}), not found: {}. Look for an update of this mod, or report this line.",
            missing.join(", ")
        )),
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
