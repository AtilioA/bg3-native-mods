//! Baldur's Gate 3 native mod: faster game startup and save loading.
//! Configured by `FasterStartupAndLoading.toml` next to the DLL.

/// Turns an address into a function of the game or of Windows, or into code that a test made. In `unsafe` code only.
macro_rules! function {
    ($address:expr => $signature:ty) => {{
        #[expect(clippy::disallowed_methods, reason = "every caller states the exact signature")]
        let function = std::mem::transmute::<*const (), $signature>($address as *const ());
        function
    }};
}

mod ahead;
mod clock;
mod config;
mod fade;
#[cfg(test)]
mod fake_game;
mod files;
mod folders;
mod game;
mod honour;
mod hot;
mod image;
mod index;
mod letters;
mod locate;
mod log;
mod lookup;
mod module;
mod nodes;
mod nvidia;
mod paks;
mod patch;
mod patterns;
mod removal;
mod save;
mod scripts;
mod state;
mod stats;
mod story;
mod streaming;
mod strings;
mod tables;
mod threads;
mod ticks;
mod tiles;

use core::{ffi::c_void, ptr};
use std::{
    ffi::OsString,
    fs,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::{
        Once,
        atomic::{AtomicPtr, Ordering},
    },
};

use windows_sys::{
    Win32::{
        Foundation::{HMODULE, TRUE},
        System::{
            LibraryLoader::{GetModuleFileNameW, GetModuleHandleW},
            SystemServices::DLL_PROCESS_ATTACH,
        },
    },
    core::BOOL,
};

use config::Config;
use game::Build;

/// The running game: its executable, which matches `build`, and the settings.
struct Game {
    base: usize,
    build: &'static Build,
    config: Config,
}

/// Changes that are installed together.
struct Group {
    name: &'static str,
    /// Why a debug build cannot replace the group in a running game, if it cannot.
    restart_only: Option<&'static str>,
    /// Another group that must be active.
    needs: Option<&'static str>,
    on: fn(&Config) -> bool,
    /// # Safety
    /// The game must be verified. At the start of the game, its code must not have started.
    install: unsafe fn(&Game) -> Result<(), patch::Error>,
}

impl Group {
    const fn new(
        name: &'static str,
        on: fn(&Config) -> bool,
        install: unsafe fn(&Game) -> Result<(), patch::Error>,
    ) -> Self {
        Self {
            name,
            restart_only: None,
            needs: None,
            on,
            install,
        }
    }

    const fn restart_only(mut self, reason: &'static str) -> Self {
        self.restart_only = Some(reason);
        self
    }

    const fn needs(mut self, name: &'static str) -> Self {
        self.needs = Some(name);
        self
    }
}

/// Every group, in the order of installation.
const GROUPS: &[Group] = &[
    Group::new("early_threads", |c| c.early_threads, threads::install).restart_only("early_threads: only matters before the game has its allocator"),
    Group::new("workers", |c| c.workers.is_some(), image::set_workers).restart_only("workers: the game reads the limit when it creates its worker pools at the start"),
    Group::new("missing_folders", |c| c.missing_folders, files::install).restart_only("missing_folders: keep_paks tells the running copy which files the game changes"),
    Group::new("keep_paks", |c| c.keep_paks, paks::install).restart_only("keep_paks: the game holds file handles and views that only the running copy knows"),
    Group::new("read_ahead", |c| c.read_ahead, ahead::install).needs("keep_paks").restart_only("read_ahead: needs the file handles that keep_paks of the running copy knows"),
    Group::new("uncap", |c| c.uncap.server || c.uncap.client, ticks::install),
    Group::new("story_cache", |c| c.story_cache, story::install),
    Group::new("pak_lookup", |c| c.pak_lookup, lookup::install).restart_only("pak_lookup: a change of the pak list during a reload would not be counted, which leaves pointers to closed paks"),
    Group::new("pak_folders", |c| c.pak_folders, folders::install).needs("pak_lookup").restart_only("pak_folders: needs the change counter of pak_lookup in the running copy"),
    Group::new("pak_lists", |c| c.pak_lists, folders::install_loops).needs("pak_folders").restart_only("pak_lists: a loop of the game may be going through a list that the running copy made"),
    Group::new("pak_index", |c| c.pak_index, index::install),
    Group::new("dlss_settings", |c| c.dlss_settings, nvidia::install).restart_only(nvidia::RESTART_ONLY),
    Group::new("strings", |c| c.strings, strings::install),
    Group::new("name_release", |c| c.name_release, strings::install_release).needs("strings"),
    // `read_ahead` needs to know when the menu appears.
    Group::new("skip_textures, short_menu_wait", |c| c.skip_textures || c.short_menu_wait || c.read_ahead, streaming::install),
    Group::new("fast_travel_fade_ms", |c| c.fast_travel_fade_ms.is_some(), fade::install),
    Group::new("fast_travel", |c| c.fast_travel || c.fast_travel_fade_ms.is_some(), streaming::install_travel),
    Group::new("worker_spin", |c| c.worker_spin, image::stop_spinning).restart_only("worker_spin: the game reads the number only when it creates its worker threads at the start"),
    Group::new("stats_clear", |c| c.stats_clear, stats::install),
    Group::new("stats_search", |c| c.stats_search, stats::install_search),
    Group::new("stats_table", |c| c.stats_table, stats::install_table),
    Group::new("node_search", |c| c.node_search, nodes::install),
    Group::new("asset_tables", |c| c.asset_tables, tables::install),
    Group::new("tile_waits", |c| c.tile_waits, tiles::install).restart_only("tile_waits: runs only while the game starts"),
    Group::new("passive_table", |c| c.passive_table, tables::install_passives).restart_only("passive_table: the table seems to be made once at the start; no later caller of its code is known"),
    Group::new("template_cleanup", |c| c.template_cleanup, removal::install),
    Group::new("letter_case", |c| c.letter_case, letters::install),
    Group::new("module_overlap", |c| c.module_overlap, module::install).restart_only("module_overlap: jobs in progress count themselves in the running copy"),
    Group::new("honour_module", |c| c.honour_module, honour::install).restart_only("honour_module: runs only when the game first loads its modules"),
    Group::new("script_cleanup", |c| c.script_cleanup, scripts::install),
    Group::new("late_cleanup", |c| c.late_cleanup, scripts::install_later),
];

/// Installs the mod. A debug build calls this again, in a new copy of the DLL, for each reload.
fn install(folder: &Path) -> Result<String, String> {
    log::line(format_args!("version {}", env!("CARGO_PKG_VERSION")));
    // SAFETY: null asks for the executable, which stays loaded.
    let base = unsafe { GetModuleHandleW(ptr::null()) } as usize;
    // SAFETY: a loaded executable starts with its headers. At the start its code does not run yet, and for a reload the
    // earlier changes are undone or left out.
    let build = unsafe { image::identify(base) }
        .ok_or("unknown game version. Look for an update of this mod, or report the line above.")?;
    log::line(format_args!("active for {}", build.name));
    let mut config =
        Config::parse(&fs::read_to_string(folder.join("FasterStartupAndLoading.toml")).unwrap_or_default());
    log::line(format_args!("{config:?}"));
    config.drop_missing(build);
    let game = Game { base, build, config };
    if !build.lacks(&["client"]) {
        // SAFETY: the executable matches `build`.
        unsafe { state::install(&game) };
    }
    let mut active = Vec::new();
    for group in GROUPS {
        if !(group.on)(&game.config)
            || group.needs.is_some_and(|name| !active.contains(&name))
            || !hot::enter(group.restart_only)
        {
            continue;
        }
        // SAFETY: the executable matches `build`. Its code has not started, or this is a reload, for which `hot` pauses it.
        let result = unsafe { (group.install)(&game) };
        log::line(format_args!("{}: {result:?}", group.name));
        match result {
            Ok(()) => active.push(group.name),
            Err(patch::Error::Busy) => return Err(format!("{}: {}", group.name, patch::Error::Busy)),
            // Another mod may own the place. The other groups do not need it.
            Err(_) => {}
        }
    }
    // Whatever writes later belongs to no group that stays.
    hot::enter(None);
    Ok(format!("{} groups", active.len()))
}

static MODULE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

/// Save the DLL handle without running the patches under the loader lock.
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

/// The mod loader calls this after `LoadLibraryExW`, during the executable's CRT startup.
///
/// # Safety
/// Must run before the game enters main and starts its UI.
#[unsafe(no_mangle)]
// untested: starts the mod in the game. The executable test installs every group.
pub unsafe extern "C" fn Init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        // SAFETY: DllMain saved this DLL's handle.
        if let Some(path) = unsafe { module_path(MODULE.load(Ordering::Acquire)) } {
            hot::start(&path);
        }
    });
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

#[cfg(test)]
mod tests {
    use super::*;
    use core::ffi::CStr;
    use std::{env, os::windows::ffi::OsStrExt};
    use windows_sys::Win32::System::LibraryLoader::{
        DONT_RESOLVE_DLL_REFERENCES, GetModuleHandleA, GetProcAddress, LoadLibraryExW,
    };

    #[test]
    fn restart_only_reasons_name_their_group() {
        for group in GROUPS {
            assert!(
                group
                    .restart_only
                    .is_none_or(|reason| reason.starts_with(&format!("{}: ", group.name)))
            );
            // A reload would leave out the first and then also the second.
            let needed = GROUPS.iter().find(|other| Some(other.name) == group.needs);
            assert!(
                group.needs.is_none()
                    || needed.is_some_and(|other| { other.restart_only.is_none() || group.restart_only.is_some() })
            );
        }
    }

    /// Needs `GAME_EXE`: a copy of `bg3_dx11.exe` or `bg3.exe`. It is mapped, never run.
    #[test]
    #[ignore = "needs a copy of the game executable"]
    fn patches_the_real_executable() {
        let path = env::var_os("GAME_EXE").unwrap();
        let path: Vec<u16> = path.encode_wide().chain([0]).collect();
        // SAFETY: maps the file without running anything in it; only its own memory is changed.
        unsafe {
            let base = LoadLibraryExW(path.as_ptr(), ptr::null_mut(), DONT_RESOLVE_DLL_REFERENCES) as usize;
            let build = image::identify(base).unwrap();
            for (name, rva) in locate::find(&locate::read(base).unwrap(), patterns::PATTERNS) {
                println!("target {name}: {rva:#x}");
            }
            // The patterns must find the same addresses that are listed.
            let locate = || {
                let mut located = Build::locate(base, &locate::read(base).unwrap(), build.timestamp, build.image_size);
                located.name = build.name;
                located.stats.split = build.stats.split;
                located.stats.memcmp = build.stats.memcmp;
                located.stats.split_imports = build.stats.split_imports;
                located
            };
            assert_eq!(locate(), *build);
            let mut config = Config {
                dlss_settings: true,
                ..Config::default()
            };
            config.drop_missing(build);
            let game = Game {
                base,
                build: Box::leak(Box::new(locate())),
                config,
            };
            let install = || {
                // The imports are not resolved, so the entries still point at the names in the file.
                files::install(&game).expect_err("an unknown entry stays as it is");
                let kernel = GetModuleHandleA(c"kernel32.dll".as_ptr().cast());
                for (rva, wanted) in build.imports.into_iter().zip(image::IMPORTS) {
                    let entry = (base + rva) as *mut usize;
                    let name = CStr::from_ptr((entry.read() + base + 2) as *const i8);
                    assert_eq!(name, wanted);
                    let real = GetProcAddress(kernel, wanted.as_ptr().cast()).unwrap() as usize;
                    patch::replace(&[(entry as usize, &entry.read().to_le_bytes(), &real.to_le_bytes())]).unwrap();
                }
                // As if another mod had the loop of the server: the client still gets its own.
                let config = Config {
                    uncap: ticks::Loops {
                        server: true,
                        client: false,
                    },
                    ..Config::default()
                };
                if !build.lacks(&["ticks"]) {
                    ticks::install(&Game { config, ..game }).unwrap();
                }
                for group in GROUPS {
                    if !(group.on)(&game.config) {
                        assert!(!build.missing.is_empty(), "{}", group.name);
                        eprintln!("off: {}", group.name);
                        continue;
                    }
                    (group.install)(&game).unwrap_or_else(|error| panic!("{}: {error}", group.name));
                    (group.install)(&game).expect_err(group.name);
                }
                let workers = (base + build.worker_limit + 1) as *const u8;
                assert_eq!(workers.read(), 12);
            };
            #[cfg(feature = "debug-tools")]
            hot::assert_reversible(base, build.image_size as usize, || {
                install();
                assert_eq!(locate(), *build, "a scan after the changes finds the same");
            });
            #[cfg(not(feature = "debug-tools"))]
            install();
        }
    }
}
