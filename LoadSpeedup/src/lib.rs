//! Baldur's Gate 3 native mod: loading experiments. Each has a switch in `LoadSpeedup.ini`.

mod ahead;
mod clock;
mod files;
mod image;
mod letters;
mod lookup;
mod module;
mod nodes;
mod nvidia;
mod paks;
mod patch;
mod removal;
mod scripts;
mod state;
mod stats;
mod story;
mod streaming;
mod strings;
mod surfaces;
mod ticks;

use core::{ffi::c_void, ptr};
use std::{
    ffi::OsString,
    fmt,
    fs::{self, File},
    io::Write,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock, PoisonError},
};

use windows_sys::{
    Win32::{
        Foundation::{HMODULE, TRUE},
        System::{
            LibraryLoader::{DisableThreadLibraryCalls, GetModuleFileNameW, GetModuleHandleW},
            SystemServices::DLL_PROCESS_ATTACH,
        },
    },
    core::BOOL,
};

use module::Order;
use ticks::Loops;

static LOG: OnceLock<Mutex<File>> = OnceLock::new();

/// Writes one line to `LoadSpeedup.log`.
fn log(text: fmt::Arguments<'_>) {
    if let Some(file) = LOG.get() {
        let mut file = file.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = writeln!(file, "{text}");
    }
}

/// The experiments that are on.
#[derive(Debug, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
struct Config {
    /// Upper limit for each worker pool; the game uses 6 and has room for 16.
    workers: Option<u8>,
    /// Remember folders that do not exist, instead of asking Windows for every file in them.
    missing_folders: bool,
    /// Keep paks mapped, instead of mapping and unmapping every file in them.
    keep_paks: bool,
    /// Read what the last load read from paks while the main menu is up. Needs `keep_paks`.
    read_ahead: bool,
    /// Lift the limit of ticks per second while a loading step waits.
    uncap: Loops,
    /// Keep compiled stories.
    story_cache: bool,
    /// Remember which paks lack the folder of the last file.
    pak_lookup: bool,
    /// Check every remembered answer with the game.
    pak_lookup_check: bool,
    /// Load the graphics driver's settings once while DLSS starts, not seven times.
    dlss_settings: bool,
    /// Remember entries of the game's name table.
    strings: bool,
    /// Do not wait for virtual textures behind loading screens.
    skip_textures: bool,
    /// Show the main menu sooner once it is ready.
    short_menu_wait: bool,
    /// Clear only what is needed when a stats line is split.
    stats_clear: bool,
    /// Search the list of names in the stats faster.
    stats_search: bool,
    /// Do not go through all siblings of a node that has none inside.
    node_search: bool,
    /// Make ASCII letters in paths lower case without a search.
    letter_case: bool,
    /// Remember where surfaces are in the level's list.
    surface_search: bool,
    /// Search faster for objects that go away.
    removal_search: bool,
    /// Load localization, data banks, stats, templates and content at the same time.
    module_overlap: Order,
    /// Set the server's scripts up once per session, not twice.
    one_script_setup: bool,
    /// Collect script garbage at the normal rate while the tick limit is lifted.
    script_cleanup: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            workers: Some(12),
            missing_folders: true,
            keep_paks: true,
            read_ahead: true,
            uncap: Loops {
                server: true,
                client: true,
            },
            story_cache: true,
            pak_lookup: true,
            pak_lookup_check: false,
            dlss_settings: true,
            strings: true,
            skip_textures: true,
            short_menu_wait: true,
            stats_clear: true,
            stats_search: true,
            node_search: true,
            letter_case: true,
            surface_search: true,
            removal_search: false,
            module_overlap: Order::Overlap,
            one_script_setup: false,
            script_cleanup: true,
        }
    }
}

impl Config {
    /// Switches that are missing keep their default.
    fn parse(text: &str) -> Self {
        let mut config = Self::default();
        for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let value = value.trim();
            match name.trim() {
                "workers" => config.workers = value.parse().ok().filter(|count| (6..=16).contains(count)),
                "missing_folders" => config.missing_folders = value != "0",
                "keep_paks" => config.keep_paks = value != "0",
                "read_ahead" => config.read_ahead = value != "0",
                "pak_lookup" => {
                    config.pak_lookup = value != "0";
                    config.pak_lookup_check = value == "check";
                }
                "dlss_settings" => config.dlss_settings = value != "0",
                "strings" => config.strings = value != "0",
                "skip_textures" => config.skip_textures = value != "0",
                "short_menu_wait" => config.short_menu_wait = value != "0",
                "stats_clear" => config.stats_clear = value != "0",
                "stats_search" => config.stats_search = value != "0",
                "node_search" => config.node_search = value != "0",
                "letter_case" => config.letter_case = value != "0",
                "surface_search" => config.surface_search = value != "0",
                "removal_search" => config.removal_search = value == "1",
                "module_overlap" => {
                    config.module_overlap = match value {
                        "0" => Order::Normal,
                        "late" => Order::Late,
                        _ => Order::Overlap,
                    };
                }
                "one_script_setup" => config.one_script_setup = value != "0",
                "script_cleanup" => config.script_cleanup = value != "0",
                "story_cache" => config.story_cache = value != "0",
                "uncap" => {
                    config.uncap = Loops {
                        server: !matches!(value, "0" | "client"),
                        client: !matches!(value, "0" | "server"),
                    };
                }
                _ => {}
            }
        }
        config
    }
}

/// Called by Windows when a loader loads the mod.
///
/// # Safety
/// Only for the Windows loader.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(module: HMODULE, reason: u32, _: *mut c_void) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        // SAFETY: our own module handle; the game's code has not started.
        unsafe {
            DisableThreadLibraryCalls(module);
            if let Some(path) = module_path(module) {
                start(&path);
            }
        }
    }
    TRUE
}

/// # Safety
/// Must run before the game's code starts.
unsafe fn start(dll: &Path) {
    // SAFETY: null asks for the executable, which stays loaded.
    let base = unsafe { GetModuleHandleW(ptr::null()) } as usize;
    // SAFETY: a loaded executable starts with its headers.
    if !unsafe { image::supported(base) } {
        return;
    }
    if let Ok(file) = File::create(dll.with_extension("log")) {
        let _ = LOG.set(Mutex::new(file));
    }
    let config = Config::parse(&fs::read_to_string(dll.with_extension("ini")).unwrap_or_default());
    log(format_args!("{config:?}"));
    // SAFETY: the supported executable, before its code runs (caller).
    unsafe {
        state::install(base);
        if let Some(count) = config.workers {
            log(format_args!("workers: {}", image::set_workers(base, count)));
        }
        if config.missing_folders {
            log(format_args!("missing_folders: {}", files::install(base)));
        }
        if config.keep_paks {
            let kept = paks::install(base);
            log(format_args!("keep_paks: {kept}"));
            if config.read_ahead && kept {
                log(format_args!("read_ahead: {}", ahead::install(base)));
            }
        }
        if config.uncap != Loops::default() {
            log(format_args!("uncap: {:?}", ticks::install(base, config.uncap)));
        }
        if config.story_cache {
            log(format_args!("story_cache: {:?}", story::install(base)));
        }
        if config.pak_lookup {
            log(format_args!(
                "pak_lookup: {:?}",
                lookup::install(base, config.pak_lookup_check)
            ));
        }
        if config.dlss_settings {
            log(format_args!("dlss_settings: {:?}", nvidia::install(base)));
        }
        if config.strings {
            log(format_args!("strings: {:?}", strings::install(base)));
        }
        // `read_ahead` needs to know when the menu appears.
        if config.skip_textures || config.short_menu_wait || config.read_ahead {
            log(format_args!(
                "skip_textures, short_menu_wait: {:?}",
                streaming::install(base, config.skip_textures, config.short_menu_wait)
            ));
        }
        if config.stats_clear {
            log(format_args!("stats_clear: {:?}", stats::install(base)));
        }
        if config.stats_search {
            log(format_args!("stats_search: {:?}", stats::install_search(base)));
        }
        if config.node_search {
            log(format_args!("node_search: {:?}", nodes::install(base)));
        }
        if config.letter_case {
            log(format_args!("letter_case: {:?}", letters::install(base)));
        }
        if config.surface_search {
            log(format_args!("surface_search: {:?}", surfaces::install(base)));
        }
        if config.removal_search {
            log(format_args!("removal_search: {:?}", removal::install(base)));
        }
        if config.module_overlap != Order::Normal {
            log(format_args!(
                "module_overlap: {:?}",
                module::install(base, config.module_overlap)
            ));
        }
        if config.one_script_setup {
            log(format_args!("one_script_setup: {:?}", scripts::install_setup(base)));
        }
        if config.script_cleanup {
            log(format_args!("script_cleanup: {:?}", scripts::install_cleanup(base)));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_switches() {
        let shipped = include_str!("../LoadSpeedup.ini");
        assert_eq!(Config::parse(""), Config::default());
        assert_eq!(Config::parse(shipped), Config::default());
        let off = Config {
            workers: None,
            missing_folders: false,
            keep_paks: false,
            read_ahead: false,
            uncap: Loops::default(),
            story_cache: false,
            pak_lookup: false,
            pak_lookup_check: false,
            dlss_settings: false,
            strings: false,
            skip_textures: false,
            short_menu_wait: false,
            stats_clear: false,
            stats_search: false,
            node_search: false,
            letter_case: false,
            surface_search: false,
            removal_search: false,
            module_overlap: Order::Normal,
            one_script_setup: false,
            script_cleanup: false,
        };
        assert_eq!(Config::parse(&shipped.replace("=12", "=0").replace("=1", "= 0\r")), off);
    }
}
