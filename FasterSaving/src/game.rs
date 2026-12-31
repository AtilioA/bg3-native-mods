//! What differs between the two executables of game version 4.78.54.485.
//!
//! The compiler made the same code from the same source and put it in other places. All functions that the hooks replace,
//! call or patch were compared instruction by instruction, except for addresses. See AGENTS.md for the differences.

use core::{
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};

use windows_sys::Win32::System::{Diagnostics::Debug::IMAGE_NT_HEADERS64, SystemServices::IMAGE_DOS_HEADER};

/// A value for `bg3_dx11.exe`, and the one for `bg3.exe` (Vulkan).
#[derive(Clone, Copy)]
pub(crate) struct Each<T>(pub(crate) T, pub(crate) T);

/// `(TimeDateStamp, SizeOfImage)`
const BUILDS: Each<(u32, u32)> = Each((0x6afd_b17e, 0x065b_6000), (0x6aff_07e4, 0x0684_0000));

static VULKAN: AtomicBool = AtomicBool::new(false);

impl<T: Copy> Each<T> {
    /// The value for the executable that `select` found.
    pub(crate) fn get(self) -> T {
        if VULKAN.load(Ordering::Relaxed) { self.1 } else { self.0 }
    }
}

/// The addresses of a `call` and of the function it calls.
pub(crate) const fn call(dx11: usize, vulkan: usize, target: Each<usize>) -> Each<(usize, usize)> {
    Each((dx11, target.0), (vulkan, target.1))
}

/// Finds out which executable is mapped at `base`, and returns its name. Must run before any hook does.
///
/// # Safety
/// `base` must be the base address of a mapped 64-bit Windows PE image.
pub(crate) unsafe fn select(base: usize) -> Result<&'static str, String> {
    // SAFETY: inherited contract.
    let build = unsafe { build(base) };
    let vulkan = build == Some(BUILDS.1);
    if !vulkan && build != Some(BUILDS.0) {
        return Err(format!("unknown game version {build:x?}, the mod stays off."));
    }
    VULKAN.store(vulkan, Ordering::Relaxed);
    Ok(Each("bg3_dx11.exe", "bg3.exe").get())
}

/// Reads `(TimeDateStamp, SizeOfImage)` from a mapped 64-bit PE image.
///
/// # Safety
/// `base` must be the base address of a mapped 64-bit Windows PE image.
pub(crate) unsafe fn build(base: usize) -> Option<(u32, u32)> {
    // SAFETY: mapped PE images begin with DOS and NT headers inside the image.
    unsafe {
        let base = base as *const c_void;
        let dos = ptr::read(base.cast::<IMAGE_DOS_HEADER>());
        let headers = base.byte_add(usize::try_from(dos.e_lfanew).ok()?);
        let nt = ptr::read_unaligned(headers.cast::<IMAGE_NT_HEADERS64>());
        Some((nt.FileHeader.TimeDateStamp, nt.OptionalHeader.SizeOfImage))
    }
}
