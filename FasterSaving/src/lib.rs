//! Faster, smaller, vanilla-readable Baldur's Gate 3 save game DLL mod.

mod cache;
mod config;
#[cfg(test)]
mod fake_game;
mod freeze;
mod game;
mod hot;
mod log;
mod membership;
mod osiris;
mod patch;
mod repack;
mod save;
mod snapshot;
mod strided;
mod zstd;

use core::{ffi::c_void, ptr};
use std::{
    path::{Path, PathBuf},
    sync::{
        Once,
        atomic::{AtomicPtr, Ordering},
    },
    time::Duration,
};

use windows_sys::Win32::{
    Foundation::HMODULE,
    System::{
        LibraryLoader::{GetModuleFileNameW, GetModuleHandleW},
        SystemServices::DLL_PROCESS_ATTACH,
    },
};

/// How often an idle thread looks for a newer copy of the DLL. Players have none, so it sleeps until there is work.
const IDLE: Duration = if cfg!(feature = "debug-tools") {
    Duration::from_secs(1)
} else {
    Duration::MAX
};

/// The function at an address, with its full signature. The one place that turns an address into code.
macro_rules! function {
    ($address:expr => $signature:ty) => {{
        #[expect(
            clippy::disallowed_methods,
            reason = "every caller states the exact ABI of a verified function"
        )]
        let function = core::mem::transmute::<usize, $signature>($address);
        function
    }};
}
pub(crate) use function;

/// Full filesystem path of a loaded module (or the process executable when null).
///
/// # Safety
/// `module` must be a valid loaded module handle or null.
unsafe fn module_path(module: HMODULE) -> Option<PathBuf> {
    let mut buffer = vec![0_u16; 0x8000];
    // SAFETY: `buffer` is writable for `buffer.len()` UTF-16 code units.
    let len = unsafe { GetModuleFileNameW(module, buffer.as_mut_ptr(), u32::try_from(buffer.len()).ok()?) } as usize;
    (len > 0 && len < buffer.len()).then(|| PathBuf::from(String::from_utf16_lossy(buffer.get(..len).unwrap_or(&[]))))
}

/// Installs the mod. A debug build calls this again, in a new copy of the DLL, for each reload.
fn install(folder: &Path) -> Result<String, String> {
    // SAFETY: null requests the host executable's module handle.
    let base = unsafe { GetModuleHandleW(ptr::null()) } as usize;
    // SAFETY: `base` is the mapped host executable.
    let exe = unsafe { game::select(base) }?;

    let ini_path = folder.join(concat!(env!("CARGO_PKG_NAME"), ".ini"));
    let mut report = String::new();
    let text = std::fs::read_to_string(ini_path).unwrap_or_default();
    let cfg = config::Config::parse(&text, &mut report);
    if !report.is_empty() {
        log::line(format_args!("config warnings:\n{report}"));
    }

    // A reload can replace every group: hooks keep their state inside one call, and a reload fails while a thread is
    // in a hooked call.
    if cfg.enabled && hot::enter(None) {
        let mut plan = patch::Plan::default();
        add_hooks(&mut plan, base, osiris::module(), cfg);
        // SAFETY: the loader calls `Init` before the game can save, and a reload pauses all other threads.
        unsafe { plan.commit() }.map_err(|err| err.to_string())?;
    }
    Ok(format!("{exe} (enabled={})", cfg.enabled))
}

fn add_hooks(plan: &mut patch::Plan, base: usize, osiris: Option<usize>, cfg: config::Config) {
    if let Some(osiris) = osiris {
        osiris::install(plan, base, osiris);
    }
    save::install(plan, base, cfg);
    snapshot::install(plan, base);
    freeze::install(plan, base, osiris, cfg.instant_fade);
}

static MODULE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

/// Save the DLL handle for the mod loader's Init call.
#[unsafe(no_mangle)]
// untested: Windows calls it, and the mod starts in `Init`.
extern "system" fn DllMain(module: HMODULE, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        MODULE.store(module, Ordering::Release);
    }
    1
}

/// Initialize once after the mod loader loads this DLL.
#[unsafe(no_mangle)]
// untested: starts the mod in the game. The executable test runs the installation.
pub extern "C" fn Init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        // SAFETY: `DllMain` stored this DLL's handle.
        if let Some(dll) = unsafe { module_path(MODULE.load(Ordering::Acquire)) } {
            hot::start(&dll);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Each;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{DONT_RESOLVE_DLL_REFERENCES, LoadLibraryExW};

    #[test]
    fn reads_current_process_pe_header() {
        // SAFETY: null returns the test executable base.
        let base = unsafe { GetModuleHandleW(ptr::null()) } as usize;
        // SAFETY: `base` is a mapped 64-bit PE image.
        let (_timestamp, size) = unsafe { game::build(base) }.expect("PE header");
        assert!(size > 0);
    }

    /// Maps the real executable privately without executing it and verifies its PE header and patch sites.
    #[test]
    #[ignore = "needs GAME_EXE set to bg3_dx11.exe or bg3.exe"]
    fn verifies_real_executable() {
        let exe = std::env::var_os("GAME_EXE").expect("set GAME_EXE");
        let wide: Vec<u16> = exe.encode_wide().chain([0]).collect();
        // SAFETY: null-terminated UTF-16 path; `DONT_RESOLVE_DLL_REFERENCES` maps without running DllMain/imports.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), DONT_RESOLVE_DLL_REFERENCES) };
        assert!(!module.is_null(), "cannot map {}", PathBuf::from(&exe).display());
        let base = module as usize;
        // SAFETY: `base` is a mapped 64-bit PE image.
        unsafe { game::select(base) }.unwrap();

        for rva in save::INNER_LZ4_SITES.get() {
            // SAFETY: `base + rva` is inside the mapped `.text` section of `bg3_dx11.exe`.
            let actual = unsafe { core::slice::from_raw_parts((base + rva) as *const u8, save::INNER_LZ4_STOCK.len()) };
            assert_eq!(actual, save::INNER_LZ4_STOCK, "mismatch at {rva:#x}");
        }

        for (site, target) in save::GROW_SITES.map(Each::get).into_iter().chain([
            (save::LSPK_COMPRESS_CALL.get(), save::COMPRESS_BUFFER_FN.get()),
            (save::PACKAGE_MD5_CALL.get(), save::PACKAGE_MD5_FN.get()),
            (save::VALUES_LZ4F_CALL.get(), save::LZ4F_UPDATE_FN.get()),
            save::NAME_SITE.get(),
            save::REQUEST_SITE.get(),
            save::JOB_SITE.get(),
            save::ADD_FILE_SITE.get(),
            save::TRANSFER_SITE.get(),
            freeze::SNAPSHOT_SITE.get(),
            freeze::SAVE_UPDATE_SITE.get(),
            freeze::STATE1_EMIT_SITE.get(),
            snapshot::LSMF_PACK_SITE.get(),
            freeze::STORY_SITE.get(),
            Each((0x382_1152, 0x412_51a0), (0x382_1082, 0x415_b7b0)).get(), // construct the empty binary view
            Each((0x382_11a2, 0x411_c870), (0x382_10d2, 0x415_2d10)).get(), // open the original path
            Each((0x382_1261, 0x05f_0650), (0x382_1191, 0x05f_1670)).get(), // destroy only owning descriptors
            Each((0x2b2_858d, 0x308_0d80), (0x2b2_849d, 0x308_0be0)).get(),
            snapshot::STEP2_SITE.get(),
            snapshot::PREPASS_SITE.get(),
        ]) {
            let at = base + site;
            // SAFETY: the pinned image contains these five-byte call sites.
            let bytes = unsafe { ptr::read_unaligned(at as *const [u8; 5]) };
            assert_eq!(
                mod_core::address::call_target(at, bytes),
                Some(base + target),
                "call at {site:#x}"
            );
        }

        verify_snapshot_sites(base);

        let dll = PathBuf::from(&exe).with_file_name("Osiris.dll");
        let wide: Vec<u16> = dll.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: map only into this test process without DllMain or resolving imports.
        let osi = unsafe { LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), DONT_RESOLVE_DLL_REFERENCES) } as usize;
        assert_ne!(osi, 0);
        // SAFETY: this is the mapped Osiris image.
        assert_eq!(unsafe { game::build(osi) }, Some(osiris::BUILD));
        for (rva, expected) in [
            (
                0x33d10,
                &[
                    0x48, 0x8b, 0x47, 0x10, 0x48, 0x8b, 0xcf, 0x88, 0x18, 0x48, 0xff, 0x47, 0x10,
                ][..],
            ),
            (0x44aaf, &[0xe8, 0x6c, 0xe3, 0xfe, 0xff][..]),
        ] {
            // SAFETY: pinned smart-buffer header and Save's internal Finalize call.
            let actual = unsafe { core::slice::from_raw_parts((osi + rva) as *const u8, expected.len()) };
            assert_eq!(actual, expected, "Osiris bytes mismatch at {rva:#x}");
        }

        installs_every_hook(base, osi);
    }

    /// Installs the whole mod in both private images. A debug build then undoes it and compares every byte.
    fn installs_every_hook(base: usize, osi: usize) {
        let install = || {
            // The mapping leaves imports unresolved, so supply the one that the mod checks.
            let slot = base.wrapping_add(freeze::OSIRIS_SAVE_IAT.get());
            // SAFETY: the slot lies in the private image.
            let unresolved: [u8; 8] = unsafe { patch::stock(slot) };
            let mut plan = patch::Plan::default();
            // SAFETY: nothing executes either image.
            unsafe {
                plan.bytes(&[patch::BytePatch {
                    at: slot,
                    expected: &unresolved,
                    replacement: &osi.wrapping_add(freeze::OSI_SAVE_FN).to_le_bytes(),
                }])
                .unwrap();
                plan.commit().unwrap();
            }
            let cfg = config::Config {
                repack: true,
                ..config::Config::default()
            };
            let mut plan = patch::Plan::default();
            add_hooks(&mut plan, base, Some(osi), cfg);
            assert_eq!(plan.skipped, 0);
            assert!(freeze::ready());
            // SAFETY: nothing executes either image.
            unsafe { plan.commit() }.unwrap();
        };
        #[cfg(feature = "debug-tools")]
        // SAFETY: only `install` changes the private image.
        unsafe {
            let size = |image| usize::try_from(game::build(image).unwrap().1).unwrap();
            let osiris = core::slice::from_raw_parts(osi as *const u8, size(osi)).to_vec();
            hot::assert_reversible(base, size(base), install);
            assert!(core::slice::from_raw_parts(osi as *const u8, size(osi)) == osiris);
        }
        #[cfg(not(feature = "debug-tools"))]
        install();
    }

    fn verify_snapshot_sites(base: usize) {
        for (rva, expected) in [
            (snapshot::ECS_SLAB_SITE.get(), snapshot::ECS_SLAB_STOCK.as_slice()),
            (
                snapshot::VISITOR_VAL_CHUNK_SITE.get(),
                snapshot::VISITOR_VAL_CHUNK_STOCK.as_slice(),
            ),
            (
                snapshot::ITEM_PARENT_SITE.get(),
                snapshot::ITEM_PARENT_STOCK.get().as_slice(),
            ),
            (
                snapshot::LEVEL_PAIR_SITE.get(),
                snapshot::LEVEL_PAIR_STOCK.get().as_slice(),
            ),
            (
                Each(0x382_1114, 0x382_1044).get(),
                Each(
                    &[0x48, 0x8d, 5, 0xad, 0x5c, 5, 2, 0x48, 0x89, 0x45, 0xb0][..],
                    &[0x48, 0x8d, 5, 0x0d, 0xa9, 6, 2, 0x48, 0x89, 0x45, 0xb0],
                )
                .get(),
            ),
            (
                Each(0x412_51fc, 0x415_b80c).get(),
                &[
                    0x48, 0x8b, 0x41, 8, 0x48, 0x89, 0x41, 0x38, 0x48, 0x89, 0x69, 0x40, 0x48, 0x89, 0x69, 0x48, 0x48,
                    0x89, 0x69, 0x50,
                ][..],
            ),
            (
                Each(0x05f_065a, 0x05f_167a).get(),
                &[
                    0x80, 0x79, 0x18, 1, 0x48, 0x8b, 0xf9, 0x75, 0x14, 0x48, 0x8b, 0x59, 0x20,
                ][..],
            ),
            (
                freeze::STORY_WRITE_SITE.get(),
                freeze::STORY_WRITE_STOCK.get().as_slice(),
            ),
            (freeze::STORY_VIEW_SITE.get(), freeze::STORY_VIEW_STOCK.as_slice()),
            (freeze::FADE_IN_SITE.get(), freeze::FADE_IN_STOCK.as_slice()),
            (freeze::FADE_OUT_SITE.get(), freeze::FADE_OUT_STOCK.as_slice()),
            (
                freeze::OSIRIS_SAVE_IAT_SITE.get(),
                freeze::OSIRIS_SAVE_IAT_STOCK.get().as_slice(),
            ),
            (
                freeze::OSIRIS_SAVE_IAT_SITE2.get(),
                freeze::OSIRIS_SAVE_IAT_STOCK2.get().as_slice(),
            ),
            (
                freeze::CHAR_PREPASS_SKIP_SITE.get(),
                freeze::CHAR_PREPASS_STOCK.get().as_slice(),
            ),
            (
                freeze::ITEM_PREPASS_SKIP_SITE.get(),
                freeze::ITEM_PREPASS_STOCK.get().as_slice(),
            ),
        ] {
            // SAFETY: pinned `bg3_dx11.exe` code bytes inside `.text`.
            let actual = unsafe { core::slice::from_raw_parts(base.wrapping_add(rva) as *const u8, expected.len()) };
            assert_eq!(actual, expected, "snapshot bytes mismatch at {rva:#x}");
        }
    }
}
