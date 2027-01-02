//! Merges the virtual texture files of Baldur's Gate 3 mods in memory, so that they share a few of the game's 64 slots.

mod config;
mod files;
mod hot;
mod locate;
mod log;
#[allow(dead_code, reason = "a mod may need only one kind of patch")]
mod patch;
mod patterns;
mod slots;

use core::{ffi::c_void, ptr};
use patterns::{EXPECTED, PATTERNS, SUPPORTED_BUILD};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{
    Once,
    atomic::{AtomicPtr, Ordering},
};

use windows_sys::Win32::{
    Foundation::HMODULE,
    System::{
        Diagnostics::Debug::{IMAGE_NT_HEADERS64, IMAGE_SECTION_HEADER},
        LibraryLoader::{GetModuleFileNameW, GetModuleHandleW},
        SystemServices::{DLL_PROCESS_ATTACH, IMAGE_DOS_HEADER},
    },
};

/// The hooks need only calls, their targets and the object that reads files, all found by signature. If one is missing, the mod stays off.
const ALLOW_RELOCATION: bool = true;
/// The Vulkan executable of the same game version, also tested in the game. Its addresses come from the signatures.
const VULKAN_BUILD: (u32, u32) = (0x6aff_07e4, 0x0684_0000);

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

/// # Safety
/// The Windows loader must have mapped the host image and its PE headers.
unsafe fn headers(base: usize) -> Option<(IMAGE_NT_HEADERS64, *const IMAGE_SECTION_HEADER)> {
    if base == 0 {
        return None;
    }
    // SAFETY: the loader located and validated the header offsets when mapping the image.
    unsafe {
        let dos = (base as *const IMAGE_DOS_HEADER).read_unaligned();
        if dos.e_magic != 0x5a4d {
            return None;
        }
        let offset = usize::try_from(dos.e_lfanew).ok()?;
        let nt = (base.checked_add(offset)? as *const IMAGE_NT_HEADERS64).read_unaligned();
        let start = offset.checked_add(size_of::<IMAGE_NT_HEADERS64>())?;
        let size = usize::from(nt.FileHeader.NumberOfSections).checked_mul(size_of::<IMAGE_SECTION_HEADER>())?;
        if nt.Signature != 0x4550
            || nt.FileHeader.Machine != 0x8664
            || nt.OptionalHeader.Magic != 0x20b
            || usize::from(nt.FileHeader.SizeOfOptionalHeader) != size_of_val(&nt.OptionalHeader)
            || nt.OptionalHeader.SizeOfHeaders > nt.OptionalHeader.SizeOfImage
            || start.checked_add(size)? > nt.OptionalHeader.SizeOfHeaders as usize
        {
            return None;
        }
        Some((nt, base.checked_add(start)? as *const IMAGE_SECTION_HEADER))
    }
}

/// # Safety
/// The image must be mapped and its code stable until validation completes.
unsafe fn resolve(base: usize) -> Result<Game, String> {
    // SAFETY: caller provides a loader-mapped executable.
    let (nt, _) = unsafe { headers(base) }.ok_or("invalid x64 executable")?;
    let build = (nt.FileHeader.TimeDateStamp, nt.OptionalHeader.SizeOfImage);
    if SUPPORTED_BUILD == (0, 0) {
        return Err("no reference executable; configure tools/patterns.py --write".into());
    }
    let pinned = build == SUPPORTED_BUILD;
    let tested = pinned || build == VULKAN_BUILD;
    if !pinned && (!ALLOW_RELOCATION || PATTERNS.is_empty()) {
        return Err(format!("unsupported executable {build:x?}"));
    }
    if PATTERNS.is_empty() && EXPECTED.is_empty() {
        return Ok(Game {
            base,
            targets: BTreeMap::new(),
            tested,
        });
    }
    // SAFETY: the code snapshot precedes all game writes.
    let code = unsafe { locate::Code::of(base) }.ok_or("unreadable executable section")?;
    let targets = locate::find(&code, PATTERNS)?;
    for &(name, expected) in EXPECTED.iter().filter(|_| pinned) {
        let actual = targets.get(name).ok_or_else(|| format!("missing {name}"))?;
        if *actual != expected {
            return Err(format!("{name}: got {actual:#x}, expected {expected:#x}"));
        }
    }
    Ok(Game { base, targets, tested })
}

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

/// The verified game: turns target names into addresses. Hook groups cannot ask which build runs.
struct Game {
    base: usize,
    targets: BTreeMap<&'static str, usize>,
    /// A build that the mod was tested with in the game. Every group must work there.
    tested: bool,
}

impl Game {
    #[allow(dead_code, reason = "hook groups use it")]
    fn at(&self, name: &str) -> Result<usize, String> {
        let rva = self.targets.get(name).ok_or_else(|| format!("no target {name}"))?;
        Ok(self.base.wrapping_add(*rva))
    }
}

/// Hooks and patches that are installed together. Keep each group in its own module.
struct Group {
    /// Name for the log and for `off` in the configuration.
    name: &'static str,
    /// Why a debug build cannot replace the group in a running game, if it cannot.
    restart_only: Option<&'static str>,
    /// Finds all addresses before the first write. On an error, nothing may be changed.
    install: fn(&Game) -> Result<(), String>,
}

/// Every hook group, in the order of installation.
const GROUPS: &[Group] = &[Group {
    name: "slots",
    restart_only: Some("slots keeps the merged files that the game has open"),
    install: slots::install,
}];

/// Installs the groups that `wanted` lets through, and returns the names of those that work and the errors of the others.
/// In another build than the reference, a group whose code is missing stays off without stopping the others.
fn install_groups(game: &Game, wanted: impl Fn(&Group) -> bool) -> Result<(Vec<&'static str>, Vec<String>), String> {
    let (mut active, mut off) = (Vec::new(), Vec::new());
    for group in GROUPS.iter().filter(|group| wanted(group)) {
        match (group.install)(game).map_err(|error| format!("{}: {error}", group.name)) {
            Ok(()) => active.push(group.name),
            Err(error) if game.tested => return Err(error),
            Err(error) => off.push(error),
        }
    }
    if active.is_empty() && !off.is_empty() {
        return Err(off.join("; "));
    }
    Ok((active, off))
}

/// Installs the mod. A debug build calls this again, in a new copy of the DLL, for each reload.
fn install(folder: &Path) -> Result<String, String> {
    let mut report = String::new();
    let cfg = config::Config::read(&folder.join(concat!(env!("CARGO_CRATE_NAME"), ".ini")), &mut report);
    if !report.is_empty() {
        log::line(format_args!("config warnings:\n{report}"));
    }
    if !cfg.enabled {
        return Ok("nothing, disabled in the configuration".into());
    }
    slots::set_compact_merging(cfg.compact_merging);
    // SAFETY: null requests the host executable, which stays mapped for the DLL lifetime.
    let base = unsafe { GetModuleHandleW(ptr::null()) } as usize;
    // SAFETY: as above. A reload undoes or hides earlier edits before this scan.
    let game = unsafe { resolve(base) }?;
    let (active, off) = install_groups(&game, |group| {
        !cfg.off.iter().any(|name| name == group.name) && hot::enter(group.restart_only)
    })?;
    for error in off {
        log::line(format_args!("off, this game build has other code: {error}"));
    }
    let note = if game.tested {
        ""
    } else {
        ", experimental: not tested in this game build"
    };
    Ok(format!(
        "{} targets, groups: {}{note}",
        game.targets.len(),
        active.join(", ")
    ))
}

static MODULE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

/// Keeps the DLL handle for `Init`.
#[unsafe(no_mangle)]
// untested: Windows calls it, and it only keeps the module's address.
extern "system" fn DllMain(module: HMODULE, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        MODULE.store(module, Ordering::Release);
    }
    1
}

/// Native Mod Loader calls this once at startup, before the game's own code runs.
#[unsafe(no_mangle)]
// untested: starts the mod in the game. The executable test runs the installation.
extern "C" fn Init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        // SAFETY: `DllMain` saved this DLL's handle.
        if let Some(dll) = unsafe { module_path(MODULE.load(Ordering::Acquire)) } {
            hot::start(&dll);
        }
    });
}

#[cfg(test)]
pub(crate) mod alloc_stats {
    #![allow(
        clippy::arithmetic_side_effects,
        reason = "test-only allocator accounting uses allocation sizes"
    )]
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub(crate) struct Counting;

    static CURRENT: AtomicUsize = AtomicUsize::new(0);
    static PEAK: AtomicUsize = AtomicUsize::new(0);

    fn add(size: usize) {
        let now = CURRENT.fetch_add(size, Ordering::Relaxed) + size;
        let mut peak = PEAK.load(Ordering::Relaxed);
        while now > peak {
            match PEAK.compare_exchange_weak(peak, now, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break,
                Err(actual) => peak = actual,
            }
        }
    }

    fn sub(size: usize) {
        CURRENT.fetch_sub(size, Ordering::Relaxed);
    }

    pub(crate) fn start() -> usize {
        let live = CURRENT.load(Ordering::Relaxed);
        PEAK.store(live, Ordering::Relaxed);
        live
    }

    pub(crate) fn finish(live_at_start: usize) -> (usize, usize) {
        let peak = PEAK.load(Ordering::Relaxed);
        let live = CURRENT.load(Ordering::Relaxed);
        (peak.saturating_sub(live_at_start), live.saturating_sub(live_at_start))
    }

    // SAFETY: each method forwards to the system allocator unchanged and only adjusts counters.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            // SAFETY: the caller of GlobalAlloc::alloc provides a valid layout.
            let ptr = unsafe { System.alloc(layout) };
            if !ptr.is_null() {
                add(layout.size());
            }
            ptr
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            sub(layout.size());
            // SAFETY: ptr and layout come from the caller of GlobalAlloc::dealloc.
            unsafe { System.dealloc(ptr, layout) };
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            // SAFETY: ptr, layout and new_size come from the caller of GlobalAlloc::realloc.
            let new_ptr = unsafe { System.realloc(ptr, layout, new_size) };
            if !new_ptr.is_null() {
                if new_size >= layout.size() {
                    add(new_size - layout.size());
                } else {
                    sub(layout.size() - new_size);
                }
            }
            new_ptr
        }
    }
}

#[cfg(test)]
#[global_allocator]
static GLOBAL_ALLOCATOR: alloc_stats::Counting = alloc_stats::Counting;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::fs::File;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::FileExt;
    use windows_sys::Win32::System::LibraryLoader::{DONT_RESOLVE_DLL_REFERENCES, LoadLibraryExW};

    #[test]
    fn reads_current_process_pe_header() {
        // SAFETY: null returns the test executable base.
        let base = unsafe { GetModuleHandleW(ptr::null()) } as usize;
        // SAFETY: `base` is a mapped 64-bit PE image.
        let (nt, _) = unsafe { headers(base) }.expect("PE header");
        assert!(nt.OptionalHeader.SizeOfImage > 0);
        if SUPPORTED_BUILD == (0, 0) {
            // SAFETY: the current process image remains mapped.
            assert!(unsafe { resolve(base) }.is_err());
        }
    }

    /// Maps the real game executable privately without executing it, then installs every group in that copy.
    #[test]
    #[ignore = "needs GAME_EXE set to the target game executable"]
    fn verifies_real_executable() {
        let exe = std::env::var_os("GAME_EXE").expect("set GAME_EXE");
        let wide: Vec<u16> = exe.encode_wide().chain([0]).collect();
        // SAFETY: null-terminated UTF-16 path; `DONT_RESOLVE_DLL_REFERENCES` maps without running DllMain/imports.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), DONT_RESOLVE_DLL_REFERENCES) };
        assert!(!module.is_null(), "cannot map {}", PathBuf::from(&exe).display());
        // SAFETY: `module` is a mapped PE image.
        let game = unsafe { resolve(module as usize) }.expect("target validation");
        // game_builds.py reads these lines.
        for (name, rva) in &game.targets {
            println!("target {name}: {rva:#x}");
        }
        let install = || {
            let (_, off) = install_groups(&game, |_| true).unwrap();
            for error in off {
                println!("off: {error}");
            }
        };
        #[cfg(feature = "debug-tools")]
        if !GROUPS.is_empty() {
            // SAFETY: the private mapping remains loaded.
            let (nt, _) = unsafe { headers(module as usize) }.expect("PE header");
            // SAFETY: a private mapping that only `install` changes.
            unsafe { hot::assert_reversible(module as usize, nt.OptionalHeader.SizeOfImage as usize, install) };
        }
        #[cfg(not(feature = "debug-tools"))]
        install();
    }

    fn load_bench_mod(
        dir: &Path,
        sources: &mut Vec<mod_core::gts::Source>,
        page_paths: &mut HashMap<String, PathBuf>,
        available: &mut Vec<bool>,
    ) -> bool {
        let mut gts = None;
        let mut pages = HashMap::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(folder) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&folder) else {
                return false;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if path.extension().is_some_and(|ext| ext == "gts") && gts.is_none() {
                    gts = Some(path);
                } else if path.extension().is_some_and(|ext| ext == "gtp")
                    && let Some(name) = path.file_name().and_then(|name| name.to_str())
                {
                    pages.insert(name.to_owned(), path);
                }
            }
        }
        let Some(gts) = gts else {
            return false;
        };
        let Ok(bytes) = std::fs::read(&gts) else {
            return false;
        };
        let folder = format!("{}/", dir.file_name().and_then(|name| name.to_str()).unwrap_or("mod"));
        let Ok(source) = mod_core::gts::Source::read(&folder, |offset, size| {
            let start = usize::try_from(offset).ok()?;
            let end = start.checked_add(size)?;
            Some(bytes.get(start..end)?.to_vec())
        }) else {
            return false;
        };
        let usable = mod_core::gts::se2d::page_files(&source).iter().all(|(name, _)| {
            let base = name.rsplit('/').next().unwrap_or(name);
            if let Some(path) = pages.get(base) {
                page_paths.insert(name.clone(), path.clone());
                true
            } else {
                false
            }
        });
        sources.push(source);
        available.push(usable);
        true
    }

    #[test]
    #[ignore = "needs VTLF_REAL_MODS set to extracted real mod folders"]
    #[allow(clippy::too_many_lines, reason = "benchmark keeps 1D and 2D measurements comparable")]
    fn compares_1d_and_2d_on_real_mods() {
        let root = PathBuf::from(std::env::var_os("VTLF_REAL_MODS").expect("set VTLF_REAL_MODS"));
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                path.is_dir().then_some(path)
            })
            .collect();
        if let Some(extra) = std::env::var_os("VTLF_REAL_MODS_EXTRA")
            && let Ok(entries) = std::fs::read_dir(extra)
        {
            dirs.extend(entries.filter_map(|entry| {
                let path = entry.ok()?.path();
                path.is_dir().then_some(path)
            }));
        }
        dirs.sort();
        let mut sources = Vec::new();
        let mut page_paths = HashMap::new();
        let mut available = Vec::new();
        for dir in &dirs {
            load_bench_mod(dir, &mut sources, &mut page_paths, &mut available);
        }
        assert!(!sources.is_empty());

        let baseline_groups = mod_core::gts::groups(&sources);
        let live = alloc_stats::start();
        let started = std::time::Instant::now();
        let mut baseline_outputs = Vec::new();
        let mut baseline_gts_bytes = 0_usize;
        for group in &baseline_groups {
            if group.len() > 1 {
                let members: Vec<_> = group.iter().map(|&index| &sources[index]).collect();
                let merged = mod_core::gts::merge(&members).unwrap();
                baseline_gts_bytes += merged.len();
                baseline_outputs.push(merged);
            }
        }
        let baseline_ms = started.elapsed().as_secs_f64() * 1000.0;
        let (baseline_peak, baseline_live) = alloc_stats::finish(live);
        let baseline_slots = baseline_groups.len();

        let live = alloc_stats::start();
        let started = std::time::Instant::now();
        let bins = mod_core::gts::se2d::plan(&sources, &available);
        let mut outputs: Vec<Vec<u8>> = Vec::new();
        let mut generated_pages: Vec<(String, Vec<u8>)> = Vec::new();
        let mut merged_2d = vec![false; sources.len()];
        let mut slots = 0_usize;
        let mut gts_bytes = 0_usize;
        let mut page_bytes = 0_usize;
        let mut generated_tiles = 0_usize;
        let mut chunk_reads = 0_usize;
        let mut opened_files: HashMap<String, File> = HashMap::new();
        slots::with_merge_pool(slots::default_merge_threads(), |pool| {
            for (bin_index, bin) in bins.iter().enumerate() {
                if bin.members.len() < 2 {
                    continue;
                }
                let Ok(output) = pool.merge_bin_ranges(
                    &sources,
                    &bin.members,
                    bin.width,
                    bin.height,
                    u64::try_from(bin_index + 1).unwrap(),
                    |name, offset, buf| {
                        chunk_reads += 1;
                        if !opened_files.contains_key(name) {
                            let path = page_paths
                                .get(name)
                                .ok_or_else(|| format!("missing page file '{name}'"))?;
                            opened_files.insert(name.to_owned(), File::open(path).map_err(|error| error.to_string())?);
                        }
                        let file = opened_files.get(name).ok_or("missing opened page file")?;
                        let mut done = 0_usize;
                        while done < buf.len() {
                            let got = file
                                .seek_read(&mut buf[done..], offset + done as u64)
                                .map_err(|error| error.to_string())?;
                            if got == 0 {
                                return Err("unexpected eof".to_string());
                            }
                            done += got;
                        }
                        Ok(())
                    },
                ) else {
                    continue;
                };
                slots += 1;
                gts_bytes += output.gts.len();
                page_bytes += output.generated_page.as_ref().map_or(0, |(_, bytes)| bytes.len());
                generated_tiles += output.generated_tiles;
                for &(index, _, _) in &bin.members {
                    merged_2d[index] = true;
                }
                outputs.push(output.gts);
                if let Some(page) = output.generated_page {
                    generated_pages.push(page);
                }
            }
        });
        let mut leftover = Vec::new();
        for (source, was_merged) in sources.into_iter().zip(merged_2d) {
            if !was_merged {
                leftover.push(source);
            }
        }
        let leftover_groups = mod_core::gts::groups(&leftover);
        let leftover_slots = leftover_groups.len();
        slots += leftover_slots;
        for group in &leftover_groups {
            if group.len() > 1 {
                let members: Vec<_> = group.iter().map(|&index| &leftover[index]).collect();
                let merged = mod_core::gts::merge(&members).unwrap();
                gts_bytes += merged.len();
                outputs.push(merged);
            }
        }
        let two_d_ms = started.elapsed().as_secs_f64() * 1000.0;
        let (two_d_peak, two_d_live) = alloc_stats::finish(live);
        println!(
            "REAL_PROD files={} usable={} baseline_slots={} baseline_ms={baseline_ms:.2} baseline_peak_bytes={baseline_peak} baseline_live_bytes={baseline_live} baseline_gts_bytes={baseline_gts_bytes} 2d_slots={slots} leftover_1d_slots={leftover_slots} 2d_ms={two_d_ms:.2} 2d_peak_bytes={two_d_peak} 2d_live_bytes={two_d_live} 2d_gts_bytes={gts_bytes} 2d_page_bytes={page_bytes} generated_tiles={generated_tiles} chunk_reads={chunk_reads}",
            available.len(),
            available.iter().filter(|&&usable| usable).count(),
            baseline_slots,
        );
    }
}
